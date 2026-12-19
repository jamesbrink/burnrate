//! Lightweight, dependency-free web server serving a mobile-friendly Burnrate view.
//!
//! Built on `tokio::net` only (no HTTP framework) so it stays tiny and can later be
//! embedded in the desktop app as an optional component: `start_server` takes any
//! Tokio runtime and a [`WebDataSource`], and returns a handle that stops the server
//! when dropped.
//!
//! Safety properties:
//! - Reads cached snapshots only. `POST /api/refresh` never force-polls billable AWS.
//! - Sanitised DTOs: no credential paths, config dirs, endpoint overrides or e-mails.
//! - Bounded headers, bounded concurrency, per-request I/O timeouts, `Connection: close`.
//! - Status and insights responses are cached so any number of phones is cheap.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex, RwLock, Semaphore, watch},
};

use crate::{
    agent_api::{
        self, AgentRequest, AwsBudgetResponse, RefreshParams, StatusParams, StatusResponse,
    },
    ipc,
    models::{DashboardState, ProviderCategory, SnapshotStatus, TraySummary, UsageSnapshot},
    state::AppState,
    ui::{provider_icons, theme},
};

const INDEX_HTML: &str = include_str!("../assets/web/index.html");
const LOGO_PNG: &[u8] = include_bytes!("../icons/128x128.png");
const MANIFEST: &str = r##"{"name":"Burnrate","short_name":"Burnrate","start_url":"/","display":"standalone","background_color":"#101216","theme_color":"#101216","icons":[{"src":"/icons/burnrate.png","sizes":"128x128","type":"image/png"}]}"##;
const CSP: &str = "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'";

const DEFAULT_PORT: u16 = 8765;
const STATUS_TTL: Duration = Duration::from_secs(5);
const INSIGHTS_TTL: Duration = Duration::from_secs(60);
const REFRESH_COOLDOWN: Duration = Duration::from_secs(15);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HEADER_BYTES: usize = 8192;
const MAX_BODY_BYTES: usize = 1024;
const MAX_CONNECTIONS: usize = 64;

const INSIGHTS_LOADING: &[u8] = br#"{"available":false,"loading":true}"#;
const INSIGHTS_FAILED: &[u8] =
    br#"{"available":false,"loading":false,"message":"Local insights are unavailable right now."}"#;

#[derive(Debug, Clone)]
pub(crate) struct WebServerConfig {
    pub bind: SocketAddr,
    pub allow_refresh: bool,
}

impl Default for WebServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
            allow_refresh: true,
        }
    }
}

/// Called with the new dashboard after a request changed shared state, so an
/// embedding app can update its own UI and tray.
pub(crate) type SyncCallback = Arc<dyn Fn(DashboardState) + Send + Sync>;

/// Where the server gets its data.
#[derive(Clone)]
pub(crate) enum WebDataSource {
    /// Ask the running Burnrate app over local IPC (falls back to SQLite).
    Ipc,
    /// Read straight from an in-process `AppState`, for embedding in the desktop app.
    Direct {
        state: Arc<AppState>,
        on_sync: Option<SyncCallback>,
    },
}

async fn fetch(source: &WebDataSource, request: AgentRequest) -> Result<Value> {
    match source {
        WebDataSource::Ipc => ipc::dispatch_request(request).await,
        WebDataSource::Direct { state, on_sync } => {
            let outcome = agent_api::execute_with_effects(state, request, "web").await?;
            if let Some(dashboard) = outcome.sync_dashboard
                && let Some(on_sync) = on_sync
            {
                on_sync(dashboard);
            }
            Ok(outcome.value)
        }
    }
}

/// Stops the server when dropped.
pub(crate) struct WebServerHandle {
    addr: SocketAddr,
    shared: Arc<Shared>,
    shutdown_tx: watch::Sender<bool>,
    abort_handle: tokio::task::AbortHandle,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl WebServerHandle {
    pub(crate) fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Toggle the Refresh button live, without rebinding the socket.
    pub(crate) fn set_allow_refresh(&self, allow: bool) {
        self.shared.allow_refresh.store(allow, Ordering::Relaxed);
        // The cached status carries the flag; if the lock is busy it expires within seconds.
        if let Ok(mut cache) = self.shared.status.try_write() {
            *cache = None;
        }
    }

    /// Stop accepting and wait briefly until the listening socket is closed, so
    /// the same address can be bound again straight away.
    pub(crate) fn stop(mut self, runtime: &tokio::runtime::Runtime) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
            runtime.block_on(async {
                let _ = tokio::time::timeout(Duration::from_millis(500), task).await;
            });
        }
    }
}

impl Drop for WebServerHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.abort_handle.abort();
    }
}

type Cached = RwLock<Option<(Instant, Arc<Vec<u8>>)>>;

struct Shared {
    allow_refresh: AtomicBool,
    source: WebDataSource,
    status: Cached,
    status_lock: Mutex<()>,
    insights: Cached,
    insights_inflight: AtomicBool,
    last_refresh: Mutex<Option<Instant>>,
}

pub(crate) fn start_server(
    runtime: &tokio::runtime::Runtime,
    config: WebServerConfig,
    source: WebDataSource,
) -> Result<WebServerHandle> {
    let std_listener = std::net::TcpListener::bind(config.bind)
        .with_context(|| format!("failed to bind {}", config.bind))?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let _guard = runtime.enter();
    let listener = TcpListener::from_std(std_listener)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let shared = Arc::new(Shared {
        allow_refresh: AtomicBool::new(config.allow_refresh),
        source,
        status: RwLock::new(None),
        status_lock: Mutex::new(()),
        insights: RwLock::new(None),
        insights_inflight: AtomicBool::new(false),
        last_refresh: Mutex::new(None),
    });
    let task = runtime.spawn(accept_loop(listener, Arc::clone(&shared), shutdown_rx));
    Ok(WebServerHandle {
        addr,
        shared,
        shutdown_tx,
        abort_handle: task.abort_handle(),
        task: Some(task),
    })
}

async fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut shutdown: watch::Receiver<bool>,
) {
    let limit = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok(permit) = limit.clone().acquire_owned().await else {
            return;
        };
        tokio::select! {
            _ = shutdown.changed() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let shared = Arc::clone(&shared);
                    tokio::spawn(async move {
                        handle_connection(shared, stream).await;
                        drop(permit);
                    });
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP plumbing

#[derive(Debug, PartialEq, Eq)]
struct Request {
    method: String,
    path: String,
    action_header: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct HttpError(u16);

fn parse_request(head: &[u8]) -> std::result::Result<Request, HttpError> {
    let text = std::str::from_utf8(head).map_err(|_| HttpError(400))?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().unwrap_or_default().split_whitespace();
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HttpError(400));
    };
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(HttpError(400));
    }
    let path = target.split(['?', '#']).next().unwrap_or("/").to_string();
    let mut action_header = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "x-burnrate-action" => action_header = value == "1",
            "content-length" if value.parse::<usize>().is_ok_and(|n| n <= MAX_BODY_BYTES) => {}
            "content-length" => return Err(HttpError(413)),
            _ => {}
        }
    }
    Ok(Request {
        method: method.to_string(),
        path,
        action_header,
    })
}

async fn read_request(stream: &mut TcpStream) -> std::result::Result<Request, HttpError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return parse_request(&buf[..end]);
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(HttpError(431));
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return Err(HttpError(400)),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

enum Body {
    Static(&'static [u8]),
    Shared(Arc<Vec<u8>>),
    Owned(Vec<u8>),
}

impl Body {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Static(b) => b,
            Self::Shared(b) => b,
            Self::Owned(b) => b,
        }
    }
}

struct Response {
    status: u16,
    content_type: &'static str,
    cache: &'static str,
    retry_after: Option<u64>,
    body: Body,
}

impl Response {
    fn new(status: u16, content_type: &'static str, cache: &'static str, body: Body) -> Self {
        Self {
            status,
            content_type,
            cache,
            retry_after: None,
            body,
        }
    }

    fn json(status: u16, body: Body) -> Self {
        Self::new(status, "application/json", "no-store", body)
    }

    fn error(status: u16, message: &str) -> Self {
        Self::json(
            status,
            Body::Owned(json!({ "error": message }).to_string().into_bytes()),
        )
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        _ => "Error",
    }
}

async fn write_response(stream: &mut TcpStream, response: Response) -> std::io::Result<()> {
    let body = response.body.bytes();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: {CSP}\r\n",
        response.status,
        reason(response.status),
        response.content_type,
        body.len(),
        response.cache,
    );
    if let Some(secs) = response.retry_after {
        head.push_str(&format!("Retry-After: {secs}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

async fn handle_connection(shared: Arc<Shared>, mut stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let request = match tokio::time::timeout(IO_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(HttpError(status))) => {
            let response = Response::error(status, reason(status));
            let _ = tokio::time::timeout(IO_TIMEOUT, write_response(&mut stream, response)).await;
            return;
        }
        Err(_) => return,
    };
    let response = route(&shared, request).await;
    let _ = tokio::time::timeout(IO_TIMEOUT, write_response(&mut stream, response)).await;
    let _ = stream.shutdown().await;
}

// ---------------------------------------------------------------------------
// Routing

const IMMUTABLE: &str = "public, max-age=86400, immutable";

async fn route(shared: &Arc<Shared>, request: Request) -> Response {
    let path = request.path.as_str();
    let is_post = request.method == "POST";
    let is_get = request.method == "GET";
    match path {
        "/api/refresh" => {
            if !is_post {
                return Response::error(405, "use POST");
            }
            return refresh(shared, &request).await;
        }
        _ if !is_get => return Response::error(405, "method not allowed"),
        _ => {}
    }
    match path {
        "/" | "/index.html" => Response::new(
            200,
            "text/html; charset=utf-8",
            "no-cache",
            Body::Static(INDEX_HTML.as_bytes()),
        ),
        "/manifest.webmanifest" => Response::new(
            200,
            "application/manifest+json",
            "no-cache",
            Body::Static(MANIFEST.as_bytes()),
        ),
        "/icons/burnrate.png" => Response::new(200, "image/png", IMMUTABLE, Body::Static(LOGO_PNG)),
        "/api/health" => Response::json(
            200,
            Body::Owned(
                json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") })
                    .to_string()
                    .into_bytes(),
            ),
        ),
        "/api/status" => match status_bytes(shared).await {
            Ok(body) => Response::json(200, Body::Shared(body)),
            Err(err) => {
                eprintln!("Burnrate web: status unavailable: {err:#}");
                Response::error(502, "Burnrate is unavailable")
            }
        },
        "/api/insights" => Response::json(200, Body::Shared(insights_bytes(shared).await)),
        _ => match path
            .strip_prefix("/icons/provider/")
            .and_then(|name| name.strip_suffix(".png"))
            .and_then(|slug| agent_api::parse_provider_kind(slug).ok())
        {
            Some(kind) => Response::new(
                200,
                "image/png",
                IMMUTABLE,
                Body::Static(provider_icons::png_bytes(kind)),
            ),
            None => Response::error(404, "not found"),
        },
    }
}

async fn refresh(shared: &Arc<Shared>, request: &Request) -> Response {
    if !shared.allow_refresh.load(Ordering::Relaxed) {
        return Response::error(403, "refresh is disabled");
    }
    if !request.action_header {
        return Response::error(403, "missing X-Burnrate-Action header");
    }
    {
        let mut last = shared.last_refresh.lock().await;
        if let Some(at) = *last
            && at.elapsed() < REFRESH_COOLDOWN
        {
            let mut response = Response::error(429, "refreshed recently");
            response.retry_after = Some((REFRESH_COOLDOWN - at.elapsed()).as_secs() + 1);
            return response;
        }
        *last = Some(Instant::now());
    }
    // Free providers only: billable AWS Cost Explorer is never force-polled here.
    let result = fetch(
        &shared.source,
        AgentRequest::Refresh(RefreshParams {
            account_id: None,
            force_billable: false,
        }),
    )
    .await;
    *shared.status.write().await = None;
    match result {
        Ok(value) => {
            let refreshed = value
                .get("snapshots")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Response::json(
                200,
                Body::Owned(
                    json!({ "ok": true, "refreshed": refreshed })
                        .to_string()
                        .into_bytes(),
                ),
            )
        }
        Err(err) => {
            eprintln!("Burnrate web: refresh failed: {err:#}");
            Response::error(502, "refresh failed")
        }
    }
}

// ---------------------------------------------------------------------------
// Data

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebStatusResponse {
    version: &'static str,
    source: String,
    generated_at: chrono::DateTime<chrono::Utc>,
    theme: String,
    allow_refresh: bool,
    tray_summary: TraySummary,
    aws_api_usage: AwsBudgetResponse,
    accounts: Vec<WebAccountItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebAccountItem {
    id: String,
    provider: &'static str,
    provider_name: &'static str,
    category: &'static str,
    icon_full_color: bool,
    accent_dark: String,
    accent_light: String,
    label: String,
    enabled: bool,
    monthly_budget_usd: Option<f64>,
    snapshot: Option<UsageSnapshot>,
}

fn hex(color: egui::Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

fn web_status(
    status: StatusResponse,
    theme_name: String,
    allow_refresh: bool,
) -> WebStatusResponse {
    let accounts = status
        .accounts
        .into_iter()
        .map(|item| {
            let kind = item.account.provider;
            let mut snapshot = item.snapshot;
            if let Some(snapshot) = snapshot.as_mut() {
                snapshot.email = None;
                // Healthy messages are provider detail (for example AWS ARNs and
                // account ids). The page only shows messages for problem states.
                if snapshot.status == SnapshotStatus::Healthy {
                    snapshot.message = None;
                }
            }
            WebAccountItem {
                id: item.account.id,
                provider: kind.as_str(),
                provider_name: kind.display_name(),
                category: match kind.category() {
                    ProviderCategory::QuotaHarness => "quota",
                    ProviderCategory::CloudAndApi => "cloud",
                    ProviderCategory::LocalHarness => "local",
                },
                icon_full_color: provider_icons::is_full_color(kind),
                accent_dark: hex(theme::provider_accent_for_theme(kind, true)),
                accent_light: hex(theme::provider_accent_for_theme(kind, false)),
                label: item.account.label,
                enabled: item.account.enabled,
                monthly_budget_usd: item
                    .account
                    .monthly_budget_usd
                    .or(item.account.aws_monthly_budget_usd),
                snapshot,
            }
        })
        .collect();
    WebStatusResponse {
        version: env!("CARGO_PKG_VERSION"),
        source: status.source,
        generated_at: status.generated_at,
        theme: theme_name,
        allow_refresh,
        tray_summary: status.tray_summary,
        aws_api_usage: status.aws_api_usage,
        accounts,
    }
}

async fn status_bytes(shared: &Arc<Shared>) -> Result<Arc<Vec<u8>>> {
    if let Some((at, body)) = shared.status.read().await.as_ref()
        && at.elapsed() < STATUS_TTL
    {
        return Ok(Arc::clone(body));
    }
    // One request rebuilds the cache; the rest wait and reuse the result.
    let _guard = shared.status_lock.lock().await;
    if let Some((at, body)) = shared.status.read().await.as_ref()
        && at.elapsed() < STATUS_TTL
    {
        return Ok(Arc::clone(body));
    }
    let value = fetch(
        &shared.source,
        AgentRequest::Status(StatusParams {
            cached: true,
            provider: None,
        }),
    )
    .await?;
    let status: StatusResponse = serde_json::from_value(value)?;
    let theme_name = match fetch(&shared.source, AgentRequest::SettingsGet).await {
        Ok(settings) => settings
            .get("theme")
            .and_then(Value::as_str)
            .unwrap_or("system")
            .to_string(),
        Err(_) => "system".to_string(),
    };
    let body = Arc::new(serde_json::to_vec(&web_status(
        status,
        theme_name,
        shared.allow_refresh.load(Ordering::Relaxed),
    ))?);
    *shared.status.write().await = Some((Instant::now(), Arc::clone(&body)));
    Ok(body)
}

/// Insights can take a while, so a request never waits for them: it gets the last
/// good report (refreshing in the background once stale) or a "loading" marker.
async fn insights_bytes(shared: &Arc<Shared>) -> Arc<Vec<u8>> {
    let cached = shared.insights.read().await.clone();
    match cached {
        Some((at, body)) => {
            if at.elapsed() >= INSIGHTS_TTL {
                spawn_insights_refresh(shared);
            }
            body
        }
        None => {
            spawn_insights_refresh(shared);
            Arc::new(INSIGHTS_LOADING.to_vec())
        }
    }
}

fn spawn_insights_refresh(shared: &Arc<Shared>) {
    if shared.insights_inflight.swap(true, Ordering::AcqRel) {
        return;
    }
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let result = fetch(&shared.source, AgentRequest::Insights)
            .await
            .and_then(|value| Ok(serde_json::to_vec(&value)?));
        match result {
            Ok(bytes) => {
                *shared.insights.write().await = Some((Instant::now(), Arc::new(bytes)));
            }
            Err(err) => {
                eprintln!("Burnrate web: insights unavailable: {err:#}");
                let mut slot = shared.insights.write().await;
                if slot.is_none() {
                    *slot = Some((Instant::now(), Arc::new(INSIGHTS_FAILED.to_vec())));
                }
            }
        }
        shared.insights_inflight.store(false, Ordering::Release);
    });
}

/// A URL a person can open. A wildcard listen address is replaced by the address
/// this machine uses to reach the network (the Tailscale address when it is up).
pub(crate) fn display_url(addr: SocketAddr) -> String {
    let ip = if addr.ip().is_unspecified() {
        preferred_local_ip().unwrap_or_else(|| [127, 0, 0, 1].into())
    } else {
        addr.ip()
    };
    match ip {
        IpAddr::V6(v6) => format!("http://[{v6}]:{}", addr.port()),
        IpAddr::V4(v4) => format!("http://{v4}:{}", addr.port()),
    }
}

fn preferred_local_ip() -> Option<IpAddr> {
    // Connecting a UDP socket sends nothing; it only picks the outgoing interface.
    // 100.100.100.100 is Tailscale's resolver, so the Tailscale address wins when up.
    ["100.100.100.100:80", "8.8.8.8:80"]
        .iter()
        .find_map(|probe| {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect(probe).ok()?;
            let ip = socket.local_addr().ok()?.ip();
            (!ip.is_unspecified()).then_some(ip)
        })
}

// ---------------------------------------------------------------------------
// CLI

fn print_help() {
    println!(
        "burnrate serve [--bind <ip>] [--port <port>] [--no-refresh]\n\n\
         Serve a lightweight mobile-friendly Burnrate view over HTTP.\n\
         Data comes from the running Burnrate app (or local SQLite when it is not running).\n\n\
         OPTIONS:\n  \
         --bind <ip>     Address to listen on (default 127.0.0.1; use 0.0.0.0 for all interfaces)\n  \
         --port <port>   Port to listen on (default {DEFAULT_PORT})\n  \
         --no-refresh    Read-only: disable the Refresh button\n\n\
         There is no login. Only expose it on a network you trust, such as Tailscale."
    );
}

pub(crate) fn run_cli(args: &[String]) -> i32 {
    let mut ip: IpAddr = [127, 0, 0, 1].into();
    let mut port = DEFAULT_PORT;
    let mut allow_refresh = true;
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).map(String::as_str);
        match args[i].as_str() {
            "--help" | "-h" => {
                print_help();
                return 0;
            }
            "--no-refresh" => allow_refresh = false,
            "--bind" => match value(i).map(str::parse) {
                Some(Ok(parsed)) => {
                    ip = parsed;
                    i += 1;
                }
                _ => {
                    eprintln!("error: --bind needs an IP address");
                    return 2;
                }
            },
            "--port" => match value(i).map(str::parse) {
                Some(Ok(parsed)) => {
                    port = parsed;
                    i += 1;
                }
                _ => {
                    eprintln!("error: --port needs a number from 0 to 65535");
                    return 2;
                }
            },
            other => {
                eprintln!("error: unknown flag `{other}` for `burnrate serve`");
                return 2;
            }
        }
        i += 1;
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("error: failed to build Tokio runtime: {err}");
            return 1;
        }
    };
    let config = WebServerConfig {
        bind: SocketAddr::new(ip, port),
        allow_refresh,
    };
    let handle = match start_server(&runtime, config, WebDataSource::Ipc) {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("error: {err:#}");
            return 1;
        }
    };
    println!(
        "Burnrate web view listening on {}",
        display_url(handle.addr())
    );
    if ip.is_unspecified() {
        println!("Reachable on every network interface (for example your Tailscale address).");
    }
    println!("Press Ctrl+C to stop.");
    // Ctrl+C / SIGTERM end the process; the server holds no state worth flushing.
    runtime.block_on(std::future::pending::<()>());
    0
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;
    use crate::storage::ConfigStore;

    fn parse(text: &str) -> std::result::Result<Request, HttpError> {
        parse_request(text.as_bytes())
    }

    #[test]
    fn parses_requests_and_strips_query() {
        let request =
            parse("GET /api/status?x=1#frag HTTP/1.1\r\nHost: a\r\nX-Burnrate-Action: 1").unwrap();
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/api/status");
        assert!(request.action_header);
        assert!(!parse("GET / HTTP/1.1\r\nHost: a").unwrap().action_header);
    }

    #[test]
    fn rejects_malformed_requests() {
        assert_eq!(parse("GET /\r\n"), Err(HttpError(400)));
        assert_eq!(parse("GET x HTTP/1.1"), Err(HttpError(400)));
        assert_eq!(parse("GET / SPDY/3"), Err(HttpError(400)));
        assert_eq!(parse("GET / HTTP/1.1 extra"), Err(HttpError(400)));
        assert_eq!(
            parse("POST / HTTP/1.1\r\nContent-Length: 999999"),
            Err(HttpError(413))
        );
    }

    #[test]
    fn status_dto_omits_paths_secrets_and_emails() {
        let status: StatusResponse = serde_json::from_value(json!({
            "source": "test", "cachedOnly": true, "generatedAt": "2026-12-19T00:00:00Z",
            "traySummary": {"label": "ok", "status": "healthy", "criticalCount": 0,
                "warningCount": 0, "updatedAt": "2026-12-19T00:00:00Z"},
            "awsApiUsage": {"monthKey": "2026-12", "requestsUsed": 0, "monthlyCap": 60,
                "estimatedCostUsd": 0.0, "capReached": false},
            "accounts": [{
                "account": {"id": "a", "provider": "claude-code", "label": "Claude",
                    "enabled": true, "autoDetected": true,
                    "credentialPath": "/Users/me/.claude", "configDir": "/Users/me/cfg",
                    "endpointOverride": "https://internal.example", "email": "me@example.com",
                    "secretStorage": "keyring", "hasSecret": true,
                    "createdAt": "2026-12-19T00:00:00Z", "updatedAt": "2026-12-19T00:00:00Z"},
                "snapshot": {"accountId": "a", "provider": "claude-code", "label": "Claude",
                    "status": "healthy", "email": "me@example.com", "quota": null,
                    "message": "arn:aws:iam::042506291754:user/me", "fetchedAt": "2026-12-19T00:00:00Z"}
            }]
        }))
        .unwrap();
        let body = serde_json::to_string(&web_status(status, "dark".into(), true)).unwrap();
        for leaked in [
            "credentialPath",
            "configDir",
            "endpointOverride",
            "plaintextSecret",
            "/Users/me",
            "internal.example",
            "me@example.com",
            "042506291754",
        ] {
            assert!(!body.contains(leaked), "leaked {leaked}: {body}");
        }
        assert!(body.contains("\"provider\":\"claude-code\""));
        assert!(body.contains("\"category\":\"quota\""));
        assert!(body.contains("\"accentDark\":\"#"));
    }

    fn http(addr: SocketAddr, request: &str) -> (u16, String, Vec<u8>) {
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head, raw[split + 4..].to_vec())
    }

    #[test]
    fn serves_routes_over_loopback() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();
        let state = AppState::from_store_for_tests(Arc::new(store)).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let handle = start_server(
            &runtime,
            WebServerConfig {
                bind: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_refresh: true,
            },
            WebDataSource::Direct {
                state,
                on_sync: None,
            },
        )
        .unwrap();
        let addr = handle.addr();

        let (status, head, body) = http(addr, "GET / HTTP/1.1\r\nHost: t\r\n\r\n");
        assert_eq!(status, 200);
        assert!(head.contains("text/html"));
        assert!(head.contains("X-Frame-Options: DENY"));
        assert!(String::from_utf8_lossy(&body).contains("Burnrate"));

        let (status, _, body) = http(addr, "GET /api/health HTTP/1.1\r\n\r\n");
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&body).contains("\"ok\":true"));

        let (status, _, body) = http(addr, "GET /api/status HTTP/1.1\r\n\r\n");
        assert_eq!(status, 200);
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert!(value["accounts"].is_array());
        assert_eq!(value["allowRefresh"], true);

        for path in ["/icons/burnrate.png", "/icons/provider/claude-code.png"] {
            let (status, head, body) = http(addr, &format!("GET {path} HTTP/1.1\r\n\r\n"));
            assert_eq!(status, 200, "{path}");
            assert!(head.contains("image/png"));
            assert!(body.starts_with(b"\x89PNG"));
        }

        assert_eq!(http(addr, "GET /nope HTTP/1.1\r\n\r\n").0, 404);
        assert_eq!(
            http(addr, "GET /icons/provider/x.png HTTP/1.1\r\n\r\n").0,
            404
        );
        assert_eq!(http(addr, "DELETE / HTTP/1.1\r\n\r\n").0, 405);
        assert_eq!(http(addr, "GET /api/refresh HTTP/1.1\r\n\r\n").0, 405);
        assert_eq!(http(addr, "POST /api/refresh HTTP/1.1\r\n\r\n").0, 403);
        assert_eq!(http(addr, "garbage\r\n\r\n").0, 400);

        let post = "POST /api/refresh HTTP/1.1\r\nX-Burnrate-Action: 1\r\n\r\n";
        assert_eq!(http(addr, post).0, 200);
        let (status, head, _) = http(addr, post);
        assert_eq!(status, 429);
        assert!(head.contains("Retry-After:"));

        let (status, _, body) = http(addr, "GET /api/insights HTTP/1.1\r\n\r\n");
        assert_eq!(status, 200);
        assert!(serde_json::from_slice::<Value>(&body).is_ok());
    }

    #[test]
    fn read_only_mode_disables_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();
        let state = AppState::from_store_for_tests(Arc::new(store)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let handle = start_server(
            &runtime,
            WebServerConfig {
                bind: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_refresh: false,
            },
            WebDataSource::Direct {
                state,
                on_sync: None,
            },
        )
        .unwrap();
        let post = "POST /api/refresh HTTP/1.1\r\nX-Burnrate-Action: 1\r\n\r\n";
        assert_eq!(http(handle.addr(), post).0, 403);
    }

    #[test]
    fn refresh_toggle_applies_live_and_stop_releases_the_port() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();
        let state = AppState::from_store_for_tests(Arc::new(store)).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let config = WebServerConfig {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            allow_refresh: false,
        };
        let source = WebDataSource::Direct {
            state,
            on_sync: None,
        };
        let handle = start_server(&runtime, config.clone(), source.clone()).unwrap();
        let addr = handle.addr();
        let post = "POST /api/refresh HTTP/1.1\r\nX-Burnrate-Action: 1\r\n\r\n";
        assert_eq!(http(addr, post).0, 403);
        handle.set_allow_refresh(true);
        assert_eq!(http(addr, post).0, 200);
        let (_, _, body) = http(addr, "GET /api/status HTTP/1.1\r\n\r\n");
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["allowRefresh"], true);

        handle.stop(&runtime);
        let again = start_server(
            &runtime,
            WebServerConfig {
                bind: addr,
                ..config
            },
            source,
        )
        .expect("the port is free right after stop()");
        assert_eq!(
            http(again.addr(), "GET /api/health HTTP/1.1\r\n\r\n").0,
            200
        );
    }

    #[test]
    fn display_url_formats_explicit_addresses() {
        assert_eq!(
            display_url(SocketAddr::from(([127, 0, 0, 1], 8765))),
            "http://127.0.0.1:8765"
        );
        assert_eq!(
            display_url("[::1]:9000".parse().unwrap()),
            "http://[::1]:9000"
        );
        assert!(display_url(SocketAddr::from(([0, 0, 0, 0], 8765))).ends_with(":8765"));
    }
}
