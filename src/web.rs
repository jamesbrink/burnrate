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
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    models::{
        DashboardState, LocalDailyUsage, LocalModelUsage, LocalUsageReport, ProviderCategory,
        TraySummary, UsageSnapshot,
    },
    state::AppState,
    ui::{provider_icons, theme},
};

const INDEX_HTML: &str = include_str!("../assets/web/index.html");
const LOGO_PNG: &[u8] = include_bytes!("../icons/128x128.png");
const MANIFEST: &str = r##"{"name":"Burnrate","short_name":"Burnrate","start_url":"/","display":"standalone","background_color":"#101216","theme_color":"#101216","icons":[{"src":"/icons/burnrate.png","sizes":"128x128","type":"image/png"}]}"##;

/// The page has one inline script. Allow exactly that script by hash instead of
/// `'unsafe-inline'`, so injected markup cannot run script.
fn csp() -> &'static str {
    static CSP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSP.get_or_init(|| {
        let script = INDEX_HTML
            .split_once("<script>")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .map_or("", |(body, _)| body);
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script));
        format!(
            "default-src 'none'; script-src 'sha256-{hash}'; style-src 'self' 'unsafe-inline'; img-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; object-src 'none'; frame-ancestors 'none'"
        )
    })
}

const DEFAULT_PORT: u16 = 8765;
const STATUS_TTL: Duration = Duration::from_secs(5);
const INSIGHTS_TTL: Duration = Duration::from_secs(60);
const REFRESH_COOLDOWN: Duration = Duration::from_secs(15);
/// A refresh polls every free provider, so it gets longer than an ordinary route.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const ROUTE_TIMEOUT: Duration = Duration::from_secs(20);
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
        if self.shared.allow_refresh.swap(allow, Ordering::AcqRel) != allow {
            // Cached status carries the flag; a new generation retires it at once.
            self.shared.allow_gen.fetch_add(1, Ordering::AcqRel);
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
type StatusCache = RwLock<Option<(Instant, u64, Arc<Vec<u8>>)>>;

struct Shared {
    allow_refresh: AtomicBool,
    allow_gen: AtomicU64,
    loopback_only: bool,
    source: WebDataSource,
    status: StatusCache,
    status_lock: Mutex<()>,
    insights: Cached,
    insights_inflight: AtomicBool,
    last_refresh: Mutex<Option<Instant>>,
    refresh_busy: AtomicBool,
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
        allow_gen: AtomicU64::new(0),
        loopback_only: config.bind.ip().is_loopback(),
        source,
        status: RwLock::new(None),
        status_lock: Mutex::new(()),
        insights: RwLock::new(None),
        insights_inflight: AtomicBool::new(false),
        last_refresh: Mutex::new(None),
        refresh_busy: AtomicBool::new(false),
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
            biased;
            _ = shutdown.changed() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let shared = Arc::clone(&shared);
                    let mut connection_shutdown = shutdown.clone();
                    tokio::spawn(async move {
                        tokio::select! {
                            _ = handle_connection(shared, stream) => {}
                            _ = connection_shutdown.changed() => {}
                        }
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
    host: Option<String>,
    origin: Option<String>,
    sec_fetch_site: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct HttpError(u16);

fn parse_request(head: &[u8]) -> std::result::Result<Request, HttpError> {
    let text = std::str::from_utf8(head).map_err(|_| HttpError(400))?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(HttpError(400));
    };
    if method.is_empty() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") || !target.starts_with('/')
    {
        return Err(HttpError(400));
    }
    let path = target.split(['?', '#']).next().unwrap_or("/").to_string();
    let mut request = Request {
        method: method.to_string(),
        path,
        action_header: false,
        host: None,
        origin: None,
        sec_fetch_site: None,
    };
    let mut saw_length = false;
    let mut saw_action = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(HttpError(400));
        };
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(HttpError(400));
        }
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "x-burnrate-action" => {
                if saw_action {
                    return Err(HttpError(400));
                }
                saw_action = true;
                request.action_header = value == "1";
            }
            "host" if request.host.is_some() => return Err(HttpError(400)),
            "origin" if request.origin.is_some() => return Err(HttpError(400)),
            "sec-fetch-site" if request.sec_fetch_site.is_some() => return Err(HttpError(400)),
            "host" => request.host = Some(value.to_ascii_lowercase()),
            "origin" => request.origin = Some(value.to_ascii_lowercase()),
            "sec-fetch-site" => request.sec_fetch_site = Some(value.to_ascii_lowercase()),
            "transfer-encoding" => return Err(HttpError(400)),
            "content-length" => {
                if saw_length || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(HttpError(400));
                }
                saw_length = true;
                if !value.parse::<usize>().is_ok_and(|n| n <= MAX_BODY_BYTES) {
                    return Err(HttpError(413));
                }
            }
            _ => {}
        }
    }
    Ok(request)
}

/// Is this `Host` one of ours? Browsers always send the name typed into the address
/// bar, so refusing foreign names stops DNS-rebinding pages from reading the API.
fn host_allowed(host: &str, loopback_only: bool) -> bool {
    let (name, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((inner, after)) = rest.split_once(']') else {
            return false;
        };
        let port = match after {
            "" => None,
            _ => match after.strip_prefix(':') {
                Some(port) => Some(port),
                None => return false,
            },
        };
        if inner.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        (inner, port)
    } else {
        match host.split_once(':') {
            Some((_, port)) if port.contains(':') => return false,
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        }
    };
    if let Some(port) = port
        && (port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err())
    {
        return false;
    }
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() {
        return false;
    }
    if let Ok(ip) = name.parse::<IpAddr>() {
        return !loopback_only || ip.is_loopback();
    }
    if loopback_only {
        return name == "localhost";
    }
    name == "localhost"
        || !name.contains('.')
        || [".localhost", ".ts.net", ".local", ".lan", ".home.arpa"]
            .iter()
            .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
}

/// State-changing requests must come from this page itself.
fn same_origin(request: &Request) -> bool {
    if request
        .sec_fetch_site
        .as_deref()
        .is_some_and(|site| site != "same-origin" && site != "none")
    {
        return false;
    }
    match (&request.origin, &request.host) {
        (None, _) => true,
        (Some(origin), Some(host)) => {
            let Some((scheme, origin_host)) = origin.split_once("://") else {
                return false;
            };
            let default_port = match scheme {
                "http" => ":80",
                "https" => ":443",
                _ => return false,
            };
            let bare = |value: &str| {
                value
                    .strip_suffix(default_port)
                    .unwrap_or(value)
                    .to_string()
            };
            bare(origin_host) == bare(host)
        }
        (Some(_), None) => false,
    }
}

async fn read_request(stream: &mut TcpStream) -> std::result::Result<Request, HttpError> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return parse_request(&buf[..end]);
        }
        if buf.len() >= MAX_HEADER_BYTES {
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
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

async fn write_response(stream: &mut TcpStream, response: Response) -> std::io::Result<()> {
    let body = response.body.bytes();
    let csp = csp();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: {csp}\r\n",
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
    let response = if host_allowed(request.host.as_deref().unwrap_or(""), shared.loopback_only) {
        let timeout = if request.method == "POST" && request.path == "/api/refresh" {
            REFRESH_TIMEOUT
        } else {
            ROUTE_TIMEOUT
        };
        match tokio::time::timeout(timeout, route(&shared, request)).await {
            Ok(response) => response,
            Err(_) => Response::error(504, "Burnrate took too long to answer"),
        }
    } else {
        Response::error(403, "host not allowed")
    };
    let _ = tokio::time::timeout(IO_TIMEOUT, write_response(&mut stream, response)).await;
    let _ = tokio::time::timeout(IO_TIMEOUT, stream.shutdown()).await;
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

/// How much of the refresh cooldown is left, if any.
fn cooldown_remaining(last: Option<Instant>, now: Instant) -> Option<Duration> {
    let elapsed = now.saturating_duration_since(last?);
    (elapsed < REFRESH_COOLDOWN).then(|| REFRESH_COOLDOWN - elapsed)
}

async fn refresh(shared: &Arc<Shared>, request: &Request) -> Response {
    if !shared.allow_refresh.load(Ordering::Relaxed) {
        return Response::error(403, "refresh is disabled");
    }
    if !request.action_header || !same_origin(request) {
        return Response::error(403, "request not allowed");
    }
    if shared.refresh_busy.swap(true, Ordering::AcqRel) {
        return Response::error(429, "a refresh is already running");
    }
    let _busy = RefreshBusyGuard(Arc::clone(shared));
    if let Some(left) = cooldown_remaining(*shared.last_refresh.lock().await, Instant::now()) {
        let mut response = Response::error(429, "refreshed recently");
        response.retry_after = Some(left.as_secs_f64().ceil().max(1.0) as u64);
        return response;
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
    match result {
        Ok(value) => {
            // Retire any cached status, including one a concurrent request is still building.
            shared.allow_gen.fetch_add(1, Ordering::AcqRel);
            // Only a refresh that worked starts the cooldown, so a failed one can be retried at once.
            *shared.last_refresh.lock().await = Some(Instant::now());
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
            shared.allow_gen.fetch_add(1, Ordering::AcqRel);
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
                // Provider messages carry detail such as AWS ARNs and account ids, local
                // paths and raw upstream errors. The page shows status-based notices instead.
                snapshot.message = None;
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
    let generation = shared.allow_gen.load(Ordering::Acquire);
    if let Some((at, cached_gen, body)) = shared.status.read().await.as_ref()
        && at.elapsed() < STATUS_TTL
        && *cached_gen == generation
    {
        return Ok(Arc::clone(body));
    }
    // One request rebuilds the cache; the rest wait and reuse the result.
    let _guard = shared.status_lock.lock().await;
    let generation = shared.allow_gen.load(Ordering::Acquire);
    if let Some((at, cached_gen, body)) = shared.status.read().await.as_ref()
        && at.elapsed() < STATUS_TTL
        && *cached_gen == generation
    {
        return Ok(Arc::clone(body));
    }
    let allow_refresh = shared.allow_refresh.load(Ordering::Acquire);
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
        allow_refresh,
    ))?);
    *shared.status.write().await = Some((Instant::now(), generation, Arc::clone(&body)));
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
        let _inflight = InflightGuard(Arc::clone(&shared));
        let result = fetch(&shared.source, AgentRequest::Insights(None))
            .await
            .and_then(|value| {
                let report: LocalUsageReport = serde_json::from_value(value)?;
                Ok(serde_json::to_vec(&web_insights(report))?)
            });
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
    });
}

/// Clears the refresh-in-progress flag when the request ends for any reason.
struct RefreshBusyGuard(Arc<Shared>);

impl Drop for RefreshBusyGuard {
    fn drop(&mut self) {
        self.0.refresh_busy.store(false, Ordering::Release);
    }
}

/// Clears the single-flight flag even if the task is aborted or panics.
struct InflightGuard(Arc<Shared>);

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.insights_inflight.store(false, Ordering::Release);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebInsights {
    available: bool,
    loading: bool,
    message: Option<&'static str>,
    total_today_cost_usd: f64,
    total_week_cost_usd: f64,
    total_month_cost_usd: f64,
    total_projected_month_cost_usd: Option<f64>,
    total_today_sessions: i64,
    total_month_input_tokens: i64,
    total_month_output_tokens: i64,
    total_month_cache_read_tokens: i64,
    total_month_cache_creation_tokens: i64,
    combined_daily: Vec<LocalDailyUsage>,
    hosts: Vec<WebInsightsHost>,
    providers: Vec<WebInsightsProvider>,
    top_projects: Vec<WebInsightsProject>,
}

/// Sanitized host summary for the phone page: never includes `ssh_target`, raw
/// SSH stderr, or remote filesystem paths.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebInsightsHost {
    host: String,
    is_local: bool,
    today_cost_usd: f64,
    month_cost_usd: f64,
    month_sessions: i64,
    has_sync_error: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebInsightsProvider {
    display_name: String,
    month_cost_usd: f64,
    model_distribution: Vec<LocalModelUsage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebInsightsProject {
    project: String,
    sessions: i64,
    cost_usd: f64,
    worktree_count: usize,
}

/// Only what the phone page draws. Error text and full project paths stay home.
fn web_insights(report: LocalUsageReport) -> WebInsights {
    let message = (!report.available).then(|| {
        if report
            .message
            .as_deref()
            .is_some_and(|m| m.contains("disabled"))
        {
            "Local insights are disabled in Settings."
        } else if report
            .message
            .as_deref()
            .is_some_and(crate::insights::is_newer_scriber_schema)
        {
            "Update Burnrate to read the newer Scriber index."
        } else {
            "Local insights are not available right now."
        }
    });
    WebInsights {
        available: report.available,
        loading: false,
        message,
        total_today_cost_usd: report.total_today_cost_usd,
        total_week_cost_usd: report.total_week_cost_usd,
        total_month_cost_usd: report.total_month_cost_usd,
        total_projected_month_cost_usd: report.total_projected_month_cost_usd,
        total_today_sessions: report.total_today_sessions,
        total_month_input_tokens: report.total_month_input_tokens,
        total_month_output_tokens: report.total_month_output_tokens,
        total_month_cache_read_tokens: report.total_month_cache_read_tokens,
        total_month_cache_creation_tokens: report.total_month_cache_creation_tokens,
        combined_daily: {
            let skip = report.combined_daily.len().saturating_sub(14);
            report.combined_daily.into_iter().skip(skip).collect()
        },
        hosts: report
            .hosts
            .into_iter()
            .map(|h| WebInsightsHost {
                host: h.host,
                is_local: h.is_local,
                today_cost_usd: h.today_cost_usd,
                month_cost_usd: h.month_cost_usd,
                month_sessions: h.month_sessions,
                has_sync_error: h.sync_error.is_some(),
            })
            .collect(),
        providers: report
            .providers
            .into_iter()
            .map(|p| WebInsightsProvider {
                display_name: p.display_name,
                month_cost_usd: p.month_cost_usd,
                model_distribution: p.model_distribution,
            })
            .collect(),
        top_projects: report
            .top_projects
            .into_iter()
            .map(|p| WebInsightsProject {
                project: p
                    .project
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                sessions: p.sessions,
                cost_usd: p.cost_usd,
                worktree_count: p.worktree_count,
            })
            .collect(),
    }
}

/// A URL a person can open. A wildcard listen address is replaced by the address
/// this machine uses to reach the network (the Tailscale address when it is up).
pub(crate) fn display_url(addr: SocketAddr) -> String {
    display_url_and_tailscale_ip(addr).0
}

/// The raw-IP display URL plus, when it points at a Tailscale address, that IP
/// (so callers can look up a friendlier MagicDNS name without recomputing it).
pub(crate) fn display_url_and_tailscale_ip(addr: SocketAddr) -> (String, Option<IpAddr>) {
    let ip = display_target_ip(addr);
    let url = match ip {
        IpAddr::V6(v6) => format!("http://[{v6}]:{}", addr.port()),
        IpAddr::V4(v4) => format!("http://{v4}:{}", addr.port()),
    };
    (url, is_tailscale_ip(ip).then_some(ip))
}

fn display_target_ip(addr: SocketAddr) -> IpAddr {
    if addr.ip().is_unspecified() {
        preferred_local_ip().unwrap_or_else(|| [127, 0, 0, 1].into())
    } else {
        addr.ip()
    }
}

/// Whether `ip` is a Tailscale address (CGNAT `100.64.0.0/10` or `fd7a:115c:a1e0::/48`).
fn is_tailscale_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..=127).contains(&b)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Normalises a reverse-DNS name and keeps it only if our own `Host` allowlist
/// would accept it, so the app never advertises a URL it would answer with 403.
fn sanitize_tailscale_hostname(raw: &str) -> Option<String> {
    let name = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if name.is_empty()
        || name.len() > 253
        || name.starts_with(['.', '-'])
        || name.ends_with(['.', '-'])
        || name.contains("..")
        || name == "localhost"
        || name.ends_with(".localhost")
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        || name.parse::<IpAddr>().is_ok()
        || !host_allowed(&name, false)
    {
        return None;
    }
    Some(name)
}

#[cfg(unix)]
fn reverse_lookup_hostname(ip: IpAddr) -> Option<String> {
    use std::ffi::CStr;

    let mut host = [0 as libc::c_char; 1025];
    let rc = match ip {
        IpAddr::V4(v4) => {
            // SAFETY: zeroed `sockaddr_in` is a valid initial value; fields are set below.
            let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            sa.sin_family = libc::AF_INET as libc::sa_family_t;
            sa.sin_addr = libc::in_addr {
                s_addr: u32::from_ne_bytes(v4.octets()),
            };
            #[cfg(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            ))]
            {
                sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
            }
            // SAFETY: `sa` and `host` are valid for the sizes passed.
            unsafe {
                libc::getnameinfo(
                    (&raw const sa).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                    host.as_mut_ptr(),
                    host.len() as _,
                    std::ptr::null_mut(),
                    0,
                    libc::NI_NAMEREQD,
                )
            }
        }
        IpAddr::V6(v6) => {
            // SAFETY: zeroed `sockaddr_in6` is a valid initial value; fields are set below.
            let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sa.sin6_addr = libc::in6_addr {
                s6_addr: v6.octets(),
            };
            #[cfg(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            ))]
            {
                sa.sin6_len = std::mem::size_of::<libc::sockaddr_in6>() as u8;
            }
            // SAFETY: `sa` and `host` are valid for the sizes passed.
            unsafe {
                libc::getnameinfo(
                    (&raw const sa).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                    host.as_mut_ptr(),
                    host.len() as _,
                    std::ptr::null_mut(),
                    0,
                    libc::NI_NAMEREQD,
                )
            }
        }
    };
    if rc != 0 {
        return None;
    }
    // SAFETY: on success `getnameinfo` wrote a NUL-terminated string into `host`.
    let name = unsafe { CStr::from_ptr(host.as_ptr()) }.to_str().ok()?;
    sanitize_tailscale_hostname(name)
}

#[cfg(not(unix))]
fn reverse_lookup_hostname(_ip: IpAddr) -> Option<String> {
    None
}

/// A friendlier URL using the Tailscale MagicDNS hostname for `ip`. Does reverse
/// DNS, so call it off the UI thread. Returns `None` (with no DNS traffic) unless
/// `ip` is a Tailscale address.
pub(crate) fn resolve_tailscale_url(ip: IpAddr, port: u16) -> Option<String> {
    if !is_tailscale_ip(ip) {
        return None;
    }
    reverse_lookup_hostname(ip).map(|host| format!("http://{host}:{port}"))
}

#[cfg(test)]
fn resolve_display_url(addr: SocketAddr) -> Option<String> {
    resolve_tailscale_url(display_target_ip(addr), addr.port())
}

/// Looks up the Tailscale hostname on a detached thread so a slow resolver can
/// never occupy Tokio's small blocking pool or delay runtime shutdown. At most
/// two lookups run at once; extra requests are dropped (the raw IP URL still works).
pub(crate) fn spawn_tailscale_url_lookup(
    ip: IpAddr,
    port: u16,
    on_done: impl FnOnce(String) + Send + 'static,
) {
    use std::sync::atomic::AtomicUsize;

    static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        }
    }

    if IN_FLIGHT.fetch_add(1, Ordering::SeqCst) >= 2 {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("burnrate-web-rdns".to_string())
        .spawn(move || {
            let _slot = Slot;
            if let Some(url) = resolve_tailscale_url(ip, port) {
                on_done(url);
            }
        });
    if spawned.is_err() {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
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
    let (fallback_url, tailscale_ip) = display_url_and_tailscale_ip(handle.addr());
    let shown = match tailscale_ip {
        Some(ip) => {
            let (tx, rx) = std::sync::mpsc::channel();
            spawn_tailscale_url_lookup(ip, handle.addr().port(), move |url| {
                let _ = tx.send(url);
            });
            rx.recv_timeout(Duration::from_millis(1500))
                .unwrap_or(fallback_url)
        }
        None => fallback_url,
    };
    println!("Burnrate web view listening on {shown}");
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

    #[test]
    fn recognises_tailscale_addresses() {
        for yes in [
            "100.64.0.1",
            "100.80.133.72",
            "100.127.255.254",
            "fd7a:115c:a1e0::1",
        ] {
            assert!(is_tailscale_ip(yes.parse().unwrap()), "{yes}");
        }
        for no in [
            "100.63.255.255",
            "100.128.0.1",
            "127.0.0.1",
            "192.168.1.1",
            "::1",
            "fe80::1",
        ] {
            assert!(!is_tailscale_ip(no.parse().unwrap()), "{no}");
        }
    }

    #[test]
    fn sanitizes_reverse_dns_names() {
        assert_eq!(
            sanitize_tailscale_hostname("Halcyon.tail3acca.ts.net.").as_deref(),
            Some("halcyon.tail3acca.ts.net")
        );
        assert_eq!(
            sanitize_tailscale_hostname("halcyon").as_deref(),
            Some("halcyon")
        );
        for bad in [
            "100.80.133.72",
            "evil.example.com",
            ".ts.net",
            "",
            "a..ts.net",
            "bad_name.ts.net",
        ] {
            assert_eq!(sanitize_tailscale_hostname(bad), None, "{bad}");
        }
    }

    #[test]
    fn no_dns_lookup_for_non_tailscale_addresses() {
        assert_eq!(resolve_display_url("127.0.0.1:8765".parse().unwrap()), None);
        assert_eq!(
            resolve_display_url("192.168.1.5:8765".parse().unwrap()),
            None
        );
    }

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
                    "status": "warning", "email": "me@example.com", "quota": null,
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
        // Requests without a Host header get a loopback one, like a browser would send.
        let request = if request.to_ascii_lowercase().contains("\r\nhost:") {
            request.to_string()
        } else {
            request.replacen("\r\n", "\r\nHost: 127.0.0.1\r\n", 1)
        };
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head, raw[split + 4..].to_vec())
    }

    /// The insights route runs a real scriber sync, so keep it away from the
    /// developer's own `~/.scriber` index (and any sync already holding its lock).
    #[test]
    fn serves_routes_over_loopback() {
        let scriber = tempfile::tempdir().unwrap();
        crate::insights::test_support::with_scriber_env(
            Some(scriber.path()),
            Some(scriber.path()),
            serves_routes_over_loopback_body,
        );
    }

    fn serves_routes_over_loopback_body() {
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

        let (status, head, body) = http(addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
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
    fn cooldown_only_applies_after_a_completed_refresh() {
        let now = Instant::now();
        assert_eq!(cooldown_remaining(None, now), None);
        assert_eq!(cooldown_remaining(Some(now), now), Some(REFRESH_COOLDOWN));
        assert!(cooldown_remaining(Some(now), now + Duration::from_secs(5)).is_some());
        assert_eq!(cooldown_remaining(Some(now), now + REFRESH_COOLDOWN), None);
        assert_eq!(
            cooldown_remaining(Some(now + Duration::from_secs(1)), now),
            Some(REFRESH_COOLDOWN)
        );
    }

    #[test]
    fn refresh_gets_longer_than_ordinary_routes() {
        assert!(REFRESH_TIMEOUT > ROUTE_TIMEOUT);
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

    #[test]
    fn host_header_allowlist_blocks_rebinding() {
        assert!(host_allowed("127.0.0.1:8765", true));
        assert!(host_allowed("localhost:8765", true));
        assert!(host_allowed("[::1]:8765", true));
        assert!(!host_allowed("100.80.133.72:8765", true));
        assert!(!host_allowed("evil.example", true));
        assert!(!host_allowed("", true));
        assert!(host_allowed("100.80.133.72:8765", false));
        assert!(host_allowed("halcyon.tail3acca.ts.net:8765", false));
        assert!(host_allowed("halcyon:8765", false));
        assert!(host_allowed("mac.local", false));
        assert!(!host_allowed("evil.example", false));
        assert!(!host_allowed("evil.example:8765", false));
        assert!(!host_allowed("::1", false));
    }

    fn test_server(
        bind: [u8; 4],
        allow_refresh: bool,
    ) -> (tempfile::TempDir, tokio::runtime::Runtime, WebServerHandle) {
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
                bind: SocketAddr::from((bind, 0)),
                allow_refresh,
            },
            WebDataSource::Direct {
                state,
                on_sync: None,
            },
        )
        .unwrap();
        (dir, runtime, handle)
    }

    #[test]
    fn rejects_foreign_hosts_and_serves_tailscale_names() {
        let (_dir, _runtime, handle) = test_server([127, 0, 0, 1], true);
        let addr = handle.addr();
        let get = |host: &str| {
            http(
                addr,
                &format!("GET /api/health HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            )
            .0
        };
        assert_eq!(get("127.0.0.1"), 200);
        assert_eq!(get("evil.example"), 403);
        assert_eq!(get("halcyon.tail3acca.ts.net"), 403);

        let (_dir, _runtime, open) = test_server([0, 0, 0, 0], true);
        let addr = open.addr();
        let port = addr.port();
        let get = |host: &str| {
            http(
                SocketAddr::from(([127, 0, 0, 1], port)),
                &format!("GET /api/health HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            )
            .0
        };
        assert_eq!(get(&format!("halcyon.tail3acca.ts.net:{port}")), 200);
        assert_eq!(get(&format!("100.80.133.72:{port}")), 200);
        assert_eq!(get("evil.example"), 403);
    }

    #[test]
    fn refresh_rejects_cross_origin_requests() {
        let (_dir, _runtime, handle) = test_server([127, 0, 0, 1], true);
        let addr = handle.addr();
        let host = format!("127.0.0.1:{}", addr.port());
        let post = |extra: &str| {
            http(
                addr,
                &format!("POST /api/refresh HTTP/1.1\r\nHost: {host}\r\nX-Burnrate-Action: 1\r\n{extra}\r\n"),
            )
            .0
        };
        assert_eq!(post("Origin: http://evil.example\r\n"), 403);
        assert_eq!(post("Origin: null\r\n"), 403);
        assert_eq!(post("Sec-Fetch-Site: cross-site\r\n"), 403);
        assert_eq!(post("Sec-Fetch-Site: same-site\r\n"), 403);
        assert_eq!(
            post(&format!(
                "Origin: http://{host}\r\nSec-Fetch-Site: same-origin\r\n"
            )),
            200
        );
    }

    #[test]
    fn page_csp_pins_the_inline_script_by_hash() {
        let (_dir, _runtime, handle) = test_server([127, 0, 0, 1], true);
        let (_, head, _) = http(handle.addr(), "GET / HTTP/1.1\r\n\r\n");
        assert!(head.contains("script-src 'sha256-"), "{head}");
        assert!(!head.contains("script-src 'self'"));
        assert!(head.contains("base-uri 'none'") && head.contains("object-src 'none'"));
        assert_eq!(INDEX_HTML.matches("<script>").count(), 1);
    }

    #[test]
    fn insights_dto_hides_paths_and_error_text() {
        let report: LocalUsageReport = serde_json::from_value(json!({
            "available": false,
            "message": "local insights unavailable: failed to open /Users/me/.scriber/index.db",
            "providers": [],
            "totalTodayCostUsd": 1.5, "totalWeekCostUsd": 2.5, "totalMonthCostUsd": 3.5,
            "totalProjectedMonthCostUsd": null, "totalTodaySessions": 2,
            "totalMonthInputTokens": 10, "totalMonthOutputTokens": 20,
            "topProjects": [{"project": "/Users/me/src/secret-app/", "sessions": 3, "costUsd": 9.0}],
            "combinedDaily": [],
            "hosts": [{
                "host": "hal9000",
                "isLocal": false,
                "todayCostUsd": 1.0,
                "todaySessions": 1,
                "weekCostUsd": 2.0,
                "monthCostUsd": 3.0,
                "monthSessions": 4,
                "monthInputTokens": 10,
                "monthOutputTokens": 20,
                "sshTarget": "admin@10.0.0.5",
                "syncError": "ssh: /Users/me/.ssh/id_ed25519 permission denied"
            }],
            "generatedAt": "2026-12-19T00:00:00Z"
        }))
        .unwrap();
        let body = serde_json::to_string(&web_insights(report)).unwrap();
        assert!(
            !body.contains("/Users/me")
                && !body.contains("index.db")
                && !body.contains("admin@10.0.0.5")
                && !body.contains("id_ed25519"),
            "{body}"
        );
        assert!(body.contains("\"project\":\"secret-app\""), "{body}");
        assert!(body.contains("\"hasSyncError\":true"), "{body}");
        assert!(body.contains("not available right now"));
    }

    #[test]
    fn parser_rejects_ambiguous_framing() {
        let bad = [
            "GET / HTTP/1.1\r\nTransfer-Encoding: chunked",
            "POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1",
            "POST / HTTP/1.1\r\nContent-Length: +1",
            "GET / HTTP/1.1\r\nHost : a",
            "GET / HTTP/1.1\r\nnot a header",
            "GET / HTTP/2.0",
            "GET  / HTTP/1.1",
        ];
        for text in bad {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn host_allowed_rejects_malformed_and_bare_suffix_hosts() {
        for bad in [
            "[::1]evil.example",
            "[::1]:notaport",
            "[127.0.0.1]:8765",
            "127.0.0.1:notaport",
            "localhost:99999",
            "localhost:",
            "localhost..",
        ] {
            assert!(!host_allowed(bad, true), "{bad}");
        }
        for bad in [".ts.net", ".local", "x..ts.net.evil.example"] {
            assert!(!host_allowed(bad, false), "{bad}");
        }
        assert!(host_allowed("localhost.", true));
        assert!(host_allowed("mac.local.:8765", false));
    }

    #[test]
    fn same_origin_checks_scheme_and_default_ports() {
        let req = |origin: &str, host: &str| Request {
            method: "POST".into(),
            path: "/api/refresh".into(),
            action_header: true,
            host: Some(host.into()),
            origin: Some(origin.into()),
            sec_fetch_site: None,
        };
        assert!(same_origin(&req("http://127.0.0.1:8765", "127.0.0.1:8765")));
        assert!(same_origin(&req("http://mac.local", "mac.local:80")));
        assert!(!same_origin(&req("ftp://127.0.0.1:8765", "127.0.0.1:8765")));
        assert!(!same_origin(&req("http://evil.example", "127.0.0.1:8765")));
        assert!(!same_origin(&req("http://127.0.0.1:1", "127.0.0.1:8765")));
    }

    #[test]
    fn parser_rejects_duplicate_security_headers() {
        for dup in [
            "GET / HTTP/1.1\r\nHost: a\r\nHost: b",
            "GET / HTTP/1.1\r\nOrigin: a\r\nOrigin: b",
            "GET / HTTP/1.1\r\nSec-Fetch-Site: a\r\nSec-Fetch-Site: b",
            "POST / HTTP/1.1\r\nX-Burnrate-Action: 1\r\nX-Burnrate-Action: 1",
        ] {
            assert_eq!(parse(dup), Err(HttpError(400)), "{dup}");
        }
    }
}
