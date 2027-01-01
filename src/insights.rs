//! scriber 0.25-backed local and multi-host usage insights across all 24 agent harnesses.
//!
//! Covers all 11 Burnrate local-backed harnesses — Claude Code, Codex,
//! Antigravity, GitHub Copilot (CLI + VS Code), Gemini CLI, Pi, OMP, OpenCode,
//! Cline, Roo Code, and OpenClaw — plus the 12 additional local harnesses
//! supported by `scriber 0.25` (Cursor, Goose, Zed, Kilo Code, Factory Droid,
//! Kiro, Mistral Vibe, Crush, OpenHands, Qwen Code, Continue, and Aider) via
//! `~/.scriber/index.db` (`SCRIBER_DIR` override; legacy `~/.claudex` migrates
//! automatically), plus multi-host SSH/rsync remote sync configured via
//! `~/.scriber/remotes.json`.
//!
//! Local history cannot be attributed to one of several accounts of the same
//! provider, so metrics are always provider-level (and host-level across
//! configured remotes).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use scriber::api::{Filter, Provider, Scriber, ScriberConfig};
use scriber::filter::ResolvedFilter;
use scriber::index::{
    CostSummary, HostCostRow, HostStatusRow, ModelUsageRow, ProjectSummaryRow, SummaryData,
    TimelineRow, ToolRow,
};
use scriber::stats::canonical_tool_name;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::models::{
    LocalDailyUsage, LocalHostUsage, LocalModelUsage, LocalProjectCost, LocalToolUsage,
    LocalUsageReport, ProviderKind, ProviderLocalUsage,
};

const TIMELINE_DAYS: usize = 14;
const TOP_LIMIT: usize = 5;
const TOOL_QUERY_LIMIT: usize = 256;

/// Hidden CLI subcommand that runs one scriber pass and prints JSON on stdout.
pub(crate) const WORKER_COMMAND: &str = "__internal-insights-worker";
/// Set on the worker so it can never spawn another worker.
const IN_PROCESS_ENV: &str = "BURNRATE_INSIGHTS_IN_PROCESS";
/// A first sync of a very large local history can legitimately take a while.
const FULL_INSIGHTS_WORKER_TIMEOUT: Duration = Duration::from_secs(180);
/// Read-only index report queries (web/IPC/MCP/host filters) never sync
/// transcripts; an open-time schema or pricing migration may still briefly
/// lock once after a Scriber upgrade.
const READ_REPORT_WORKER_TIMEOUT: Duration = Duration::from_secs(15);
/// Per-card refreshes only read the already-built index, so they must stay short:
/// the mobile web view and IPC callers wait on them.
const PROVIDER_WORKER_TIMEOUT: Duration = Duration::from_secs(12);
/// Remote SSH/rsync mirrors can transfer large transcript trees on initial sync.
const REMOTE_SYNC_WORKER_TIMEOUT: Duration = Duration::from_secs(900);
const NO_PROVIDER_MATCH: &str = "__scriber_no_provider_match__";

/// Per-host outcome returned by the dedicated remote-sync worker.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteHostSyncOutcome {
    pub host: String,
    pub ssh_target: String,
    pub updated_sessions: usize,
    pub error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Summary returned by the dedicated remote-sync worker.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteSyncSummary {
    pub config_error: Option<String>,
    pub outcomes: Vec<RemoteHostSyncOutcome>,
}

/// Lightweight read-only summary of `~/.scriber/remotes.json` for Settings UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ConfiguredRemotesSummary {
    pub local_host: Option<String>,
    /// `(host_label, auto_sync)` pairs in deterministic sorted order.
    pub remotes: Vec<(String, bool)>,
    pub error: Option<String>,
}

/// Resolve the Scriber state directory without creating directories or migrating
/// legacy state (safe for read-only UI inspection).
pub(crate) fn scriber_dir_readonly() -> Option<PathBuf> {
    ["SCRIBER_DIR", "CLAUDEX_DIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let home = dirs::home_dir()?;
            let dir = home.join(".scriber");
            Some(if dir.exists() {
                dir
            } else {
                home.join(".claudex")
            })
        })
}

/// Read only the optional `local_host` header from `remotes.json`, matching
/// Scriber 0.25's `configured_local_host_from_remotes_file()` so an invalid
/// individual remote entry never overrides `local_host`.
fn configured_local_host_readonly(state_dir: Option<&Path>) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RemotesHeaderOnly {
        #[serde(default)]
        local_host: Option<String>,
        #[serde(default)]
        remotes: Option<serde_json::Value>,
    }
    let path = if state_dir.is_none()
        && let Some(env_path) = std::env::var_os("SCRIBER_REMOTES_CONFIG")
        && !env_path.is_empty()
    {
        PathBuf::from(env_path)
    } else {
        let dir = match state_dir {
            Some(dir) => dir.to_path_buf(),
            None => scriber_dir_readonly()?,
        };
        dir.join("remotes.json")
    };
    let text = std::fs::read_to_string(path).ok()?;
    let parsed: RemotesHeaderOnly = serde_json::from_str(&text).ok()?;
    let _ = parsed.remotes;
    let raw = parsed.local_host?;
    let norm = scriber::normalize_host_name(&raw).ok()?;
    (norm != "all").then_some(norm)
}

/// Resolve the display label for the local host without creating directories or
/// migrating legacy state. Matches Scriber 0.25's precedence (`SCRIBER_HOST` >
/// `remotes.json` `local_host` > OS short hostname).
pub(crate) fn local_host_readonly() -> String {
    if let Some(val) = std::env::var_os("SCRIBER_HOST")
        && let Some(s) = val.to_str()
        && let Ok(norm) = scriber::normalize_host_name(s)
        && norm != "all"
    {
        return norm;
    }
    if let Some(host) = configured_local_host_readonly(None) {
        return host;
    }
    #[cfg(unix)]
    {
        let mut buf = [0 as libc::c_char; 256];
        // SAFETY: `buf` is valid writable storage of length `buf.len()`.
        if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } == 0 {
            buf[buf.len() - 1] = 0;
            // SAFETY: NUL-terminated above.
            if let Ok(raw) = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_str() {
                let short = raw.split('.').next().unwrap_or(raw);
                if let Ok(norm) = scriber::normalize_host_name(short) {
                    return norm;
                }
            }
        }
    }
    if let Ok(raw) = std::env::var("HOSTNAME").or_else(|_| std::env::var("HOST")) {
        let short = raw.split('.').next().unwrap_or(&raw);
        if let Ok(norm) = scriber::normalize_host_name(short) {
            return norm;
        }
    }
    "local".to_string()
}

fn load_remotes_config_readonly(
    state_dir: Option<&Path>,
) -> Result<Option<scriber::remote::RemotesConfig>> {
    if state_dir.is_none()
        && let Some(path) = std::env::var_os("SCRIBER_REMOTES_CONFIG")
        && !path.is_empty()
    {
        return Ok(Some(scriber::remote::RemotesConfig::load(Path::new(
            &path,
        ))?));
    }
    let dir = match state_dir {
        Some(dir) => Some(dir.to_path_buf()),
        None => scriber_dir_readonly(),
    };
    let Some(path) = dir.map(|d| d.join("remotes.json")) else {
        return Ok(None);
    };
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(scriber::remote::RemotesConfig::load(&path)?))
}

/// Inspect configured remote hosts from `remotes.json` without creating files
/// or running SSH.
pub(crate) fn inspect_configured_remotes() -> ConfiguredRemotesSummary {
    match load_remotes_config_readonly(None) {
        Ok(Some(cfg)) => ConfiguredRemotesSummary {
            local_host: cfg.local_host,
            remotes: cfg
                .remotes
                .into_iter()
                .map(|(name, entry)| (name, entry.auto_sync))
                .collect(),
            error: None,
        },
        Ok(None) => ConfiguredRemotesSummary::default(),
        Err(err) => ConfiguredRemotesSummary {
            error: Some(format!("{err:#}")),
            ..ConfiguredRemotesSummary::default()
        },
    }
}

/// Every Burnrate provider backed by local session transcripts in `scriber 0.25`.
pub(crate) const ALL_LOCAL_INSIGHT_PROVIDERS: &[ProviderKind] = &[
    ProviderKind::ClaudeCode,
    ProviderKind::Codex,
    ProviderKind::Antigravity,
    ProviderKind::Copilot,
    ProviderKind::GeminiCli,
    ProviderKind::Pi,
    ProviderKind::Omp,
    ProviderKind::OpenCode,
    ProviderKind::Cline,
    ProviderKind::RooCode,
    ProviderKind::OpenClaw,
];

/// Additional local harnesses indexed by `scriber 0.25` that do not yet
/// have a standalone Burnrate account card, surfaced automatically in Local
/// Insights whenever transcripts exist on disk or on synced remote hosts.
const EXTRA_SCRIBER_HARNESSES: &[(Provider, &str, &str)] = &[
    (Provider::Cursor, "cursor", "Cursor"),
    (Provider::Goose, "goose", "Goose"),
    (Provider::Zed, "zed", "Zed"),
    (Provider::Kilo, "kilo", "Kilo Code"),
    (Provider::Droid, "droid", "Factory Droid"),
    (Provider::Kiro, "kiro", "Kiro"),
    (Provider::Vibe, "vibe", "Mistral Vibe"),
    (Provider::Crush, "crush", "Crush"),
    (Provider::OpenHands, "openhands", "OpenHands"),
    (Provider::Qwen, "qwen", "Qwen Code"),
    (Provider::Continue, "continue", "Continue"),
    (Provider::Aider, "aider", "Aider"),
];

/// The scriber providers backing a Burnrate provider, or `None` for cloud/API-only
/// providers with no local scriber transcript source.
pub(crate) fn scriber_kinds(provider: ProviderKind) -> Option<Vec<Provider>> {
    match provider {
        ProviderKind::ClaudeCode => Some(vec![Provider::Claude]),
        ProviderKind::Codex => Some(vec![Provider::Codex]),
        ProviderKind::Antigravity => Some(vec![Provider::Antigravity]),
        ProviderKind::Copilot => Some(vec![Provider::Copilot, Provider::CopilotVscode]),
        ProviderKind::GeminiCli => Some(vec![Provider::Gemini]),
        ProviderKind::Pi => Some(vec![Provider::Pi]),
        ProviderKind::Omp => Some(vec![Provider::Omp]),
        ProviderKind::OpenCode => Some(vec![Provider::OpenCode]),
        ProviderKind::Cline => Some(vec![Provider::Cline]),
        ProviderKind::RooCode => Some(vec![Provider::Roo]),
        ProviderKind::OpenClaw => Some(vec![Provider::OpenClaw]),
        ProviderKind::OpenRouter
        | ProviderKind::Runpod
        | ProviderKind::Aws
        | ProviderKind::Nous
        | ProviderKind::DeepSeek
        | ProviderKind::AnthropicApi
        | ProviderKind::OpenAiApi => None,
    }
}

/// Build the local-usage report across `providers` (deduplicated, order preserved)
/// plus all additional active harnesses indexed by `scriber 0.25`.
/// Runs local sync only (never SSH remotes) in a short-lived worker subprocess.
pub(crate) async fn collect_local_usage(providers: Vec<ProviderKind>) -> LocalUsageReport {
    sync_local_usage(providers, false).await
}

/// Sync local harnesses (`ensure_fresh`, or `sync_now` when `force_sync` is true)
/// and return an updated `LocalUsageReport`. Never triggers remote SSH sync.
pub(crate) async fn sync_local_usage(
    providers: Vec<ProviderKind>,
    force_sync: bool,
) -> LocalUsageReport {
    // Scriber parses transcripts with many threads and large transient
    // allocations. Running that in a short-lived child keeps the long-lived
    // tray process small: the allocator arenas die with the child.
    if providers.as_slice() == ALL_LOCAL_INSIGHT_PROVIDERS {
        let args: &[&str] = if force_sync { &["--force-sync"] } else { &[] };
        match run_worker::<LocalUsageReport>(args, FULL_INSIGHTS_WORKER_TIMEOUT, false).await {
            Worker::Done(report) => return report,
            Worker::Failed(message) => return unavailable(message),
            Worker::BinaryChanged => {
                // Never fall back to running Scriber inside the tray process after
                // an auto-update swapped the binary on disk.
                return unavailable("Restart Burnrate to resume background history sync.".into());
            }
            Worker::Skipped => {}
        }
    }
    let sync_mode = if force_sync {
        SyncMode::ForceLocal
    } else {
        SyncMode::EnsureFresh
    };
    match tokio::task::spawn_blocking(move || {
        collect_blocking(None, Vec::new(), &providers, &[], sync_mode)
    })
    .await
    {
        Ok(report) => report,
        Err(error) => unavailable(format!("local insights task failed: {error}")),
    }
}

/// Sync stale local harnesses only if no other process holds the index lock.
/// Used by headless CLI/MCP/serve callers when the GUI is not running.
pub(crate) async fn ensure_local_usage_fresh() {
    match run_worker::<LocalUsageReport>(&["--ensure-fresh"], FULL_INSIGHTS_WORKER_TIMEOUT, false)
        .await
    {
        Worker::Done(_) | Worker::Failed(_) | Worker::BinaryChanged => return,
        Worker::Skipped => {}
    }
    let _ = tokio::task::spawn_blocking(|| {
        let _ = collect_blocking(
            None,
            Vec::new(),
            ALL_LOCAL_INSIGHT_PROVIDERS,
            &[],
            SyncMode::EnsureFreshIfUnlocked {
                allow_reparse: true,
            },
        );
    })
    .await;
}

/// Read the current `LocalUsageReport` directly from the existing Scriber index
/// without running any local or remote sync (used by web, IPC, MCP, and host filters).
pub(crate) async fn read_local_usage_report(hosts: Vec<String>) -> LocalUsageReport {
    let mut args = vec!["--read-only".to_string()];
    for host in &hosts {
        args.push("--host".to_string());
        args.push(host.clone());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match run_worker::<LocalUsageReport>(&arg_refs, READ_REPORT_WORKER_TIMEOUT, false).await {
        Worker::Done(report) => return report,
        Worker::Failed(message) => return unavailable(message),
        Worker::BinaryChanged | Worker::Skipped => {}
    }
    match tokio::task::spawn_blocking(move || {
        collect_blocking(
            None,
            Vec::new(),
            ALL_LOCAL_INSIGHT_PROVIDERS,
            &hosts,
            SyncMode::ReadOnly,
        )
    })
    .await
    {
        Ok(report) => report,
        Err(error) => unavailable(format!("local insights read task failed: {error}")),
    }
}

/// Sync configured SSH remotes in a dedicated single-flight subprocess isolated
/// in its own process group so timeouts cleanly terminate any child `ssh`/`rsync`.
pub(crate) async fn sync_remote_hosts(hosts: Vec<String>) -> Result<RemoteSyncSummary> {
    let mut args = vec!["--sync-remotes".to_string()];
    for host in &hosts {
        args.push("--host".to_string());
        args.push(host.clone());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match run_worker::<RemoteSyncSummary>(&arg_refs, REMOTE_SYNC_WORKER_TIMEOUT, true).await {
        Worker::Done(summary) => return Ok(summary),
        Worker::Failed(message) => return Err(anyhow::anyhow!(message)),
        Worker::BinaryChanged => {
            return Ok(RemoteSyncSummary::default());
        }
        Worker::Skipped => {}
    }
    tokio::task::spawn_blocking(move || sync_remotes_blocking(None, &hosts))
        .await
        .map_err(|error| anyhow::anyhow!("remote sync task failed: {error}"))?
}

enum Worker<T> {
    Done(T),
    Failed(String),
    /// Binary on disk was replaced by an auto-update; skip background sync until relaunch.
    BinaryChanged,
    /// Workers are disabled (tests, or we are the worker) or could not start.
    Skipped,
}

#[cfg(unix)]
static ACTIVE_REMOTE_SYNC_PGID: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Terminate any active isolated remote-sync process group (called before an
/// abrupt `process::exit` during an auto-update relaunch).
#[cfg(feature = "updater")]
pub(crate) fn kill_active_remote_sync() {
    #[cfg(unix)]
    {
        let pgid = ACTIVE_REMOTE_SYNC_PGID.swap(0, std::sync::atomic::Ordering::AcqRel);
        if pgid > 0 {
            // SAFETY: `pgid` was created with `process_group(0)` by this process.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(unix)]
struct ProcessGroupKillGuard {
    pgid: libc::pid_t,
    armed: bool,
}

#[cfg(unix)]
impl ProcessGroupKillGuard {
    fn new(pid: Option<u32>) -> Option<Self> {
        let pgid = libc::pid_t::try_from(pid?).ok()?;
        if pgid > 0 {
            ACTIVE_REMOTE_SYNC_PGID.store(pgid, std::sync::atomic::Ordering::Release);
            Some(Self { pgid, armed: true })
        } else {
            None
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
        let _ = ACTIVE_REMOTE_SYNC_PGID.compare_exchange(
            self.pgid,
            0,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupKillGuard {
    fn drop(&mut self) {
        let _ = ACTIVE_REMOTE_SYNC_PGID.compare_exchange(
            self.pgid,
            0,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Relaxed,
        );
        if self.armed {
            // SAFETY: `self.pgid` is a positive process group created via `process_group(0)`.
            unsafe {
                libc::killpg(self.pgid, libc::SIGKILL);
            }
        }
    }
}

async fn run_worker<T: DeserializeOwned>(
    args: &[&str],
    timeout: Duration,
    isolate_process_group: bool,
) -> Worker<T> {
    if cfg!(test) || std::env::var_os(IN_PROCESS_ENV).is_some() {
        return Worker::Skipped;
    }
    let Ok(exe) = std::env::current_exe() else {
        return Worker::Skipped;
    };
    // An update may have replaced the binary on disk while this process keeps
    // running; the new version's worker protocol is not ours to assume.
    if let Some(Some(launched)) = LAUNCH_BINARY.get()
        && binary_identity().as_ref() != Some(launched)
    {
        return Worker::BinaryChanged;
    }
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg(WORKER_COMMAND)
        .args(args)
        .env(IN_PROCESS_ENV, "1")
        .env("PATH", crate::providers::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::providers::strip_credential_env(&mut cmd);
    #[cfg(unix)]
    if isolate_process_group {
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = isolate_process_group;

    let Ok(child) = cmd.spawn() else {
        return Worker::Skipped;
    };
    #[cfg(unix)]
    let mut pg_guard = if isolate_process_group {
        ProcessGroupKillGuard::new(child.id())
    } else {
        None
    };

    let outcome = tokio::time::timeout(timeout, child.wait_with_output()).await;
    #[cfg(unix)]
    if matches!(outcome, Ok(Ok(_)))
        && let Some(guard) = pg_guard.as_mut()
    {
        guard.disarm();
    }
    match outcome {
        Err(_) => Worker::Failed("local insights worker timed out".to_string()),
        Ok(Err(error)) => Worker::Failed(format!("local insights worker failed: {error}")),
        Ok(Ok(output)) if !output.status.success() => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = stderr
                .trim()
                .lines()
                .last()
                .map_or_else(|| output.status.to_string(), str::to_string);
            if let Some(friendly) = friendly_index_error(&stderr) {
                Worker::Failed(friendly)
            } else if reason.starts_with(NEWER_SCHEMA_ERROR_PREFIX) {
                Worker::Failed(reason)
            } else {
                Worker::Failed(format!("local insights worker failed: {reason}"))
            }
        }
        Ok(Ok(output)) => match serde_json::from_slice(&output.stdout) {
            Ok(value) => Worker::Done(value),
            Err(error) => Worker::Failed(format!("local insights worker output invalid: {error}")),
        },
    }
}

static LAUNCH_BINARY: std::sync::OnceLock<Option<(u64, u64)>> = std::sync::OnceLock::new();

#[cfg(unix)]
fn binary_identity() -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn binary_identity() -> Option<(u64, u64)> {
    None
}

/// Remember which file this process was launched from so workers are never
/// spawned from a different binary that an update swapped into the same path.
pub(crate) fn remember_launch_binary() {
    LAUNCH_BINARY.get_or_init(binary_identity);
}

#[derive(Debug, Default, PartialEq, Eq)]
struct WorkerArgs {
    provider: Option<String>,
    copilot_premium: bool,
    allow_reparse: bool,
    read_only: bool,
    ensure_fresh: bool,
    force_sync: bool,
    sync_remotes: bool,
    hosts: Vec<String>,
}

fn parse_worker_args(args: &[String]) -> std::result::Result<WorkerArgs, String> {
    let mut parsed = WorkerArgs::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--provider" => {
                parsed.provider = Some(
                    iter.next()
                        .cloned()
                        .ok_or_else(|| "`--provider` needs a value".to_string())?,
                );
            }
            "--host" => {
                parsed.hosts.push(
                    iter.next()
                        .cloned()
                        .ok_or_else(|| "`--host` needs a value".to_string())?,
                );
            }
            "--copilot-premium" => parsed.copilot_premium = true,
            "--allow-reparse" => parsed.allow_reparse = true,
            "--read-only" => parsed.read_only = true,
            "--ensure-fresh" => parsed.ensure_fresh = true,
            "--force-sync" => parsed.force_sync = true,
            "--sync-remotes" => parsed.sync_remotes = true,
            other => return Err(format!("unknown worker argument `{other}`")),
        }
    }
    let modes = usize::from(parsed.copilot_premium)
        + usize::from(parsed.provider.is_some())
        + usize::from(parsed.read_only)
        + usize::from(parsed.ensure_fresh)
        + usize::from(parsed.force_sync)
        + usize::from(parsed.sync_remotes);
    if modes > 1 {
        return Err("mutually exclusive worker flags combined".to_string());
    }
    if (parsed.copilot_premium || parsed.provider.is_some()) && !parsed.hosts.is_empty() {
        return Err("`--host` cannot be combined with `--provider` or `--copilot-premium`".into());
    }
    if parsed.allow_reparse && !parsed.copilot_premium && parsed.provider.is_none() {
        return Err(
            "`--allow-reparse` can only be combined with `--provider` or `--copilot-premium`"
                .into(),
        );
    }
    Ok(parsed)
}

/// Entry point of the hidden `__internal-insights-worker` subcommand. Runs
/// synchronously (no Tokio runtime) and prints one JSON document.
pub(crate) fn run_worker_main(args: &[String]) -> i32 {
    let WorkerArgs {
        provider,
        copilot_premium,
        allow_reparse,
        read_only,
        ensure_fresh,
        force_sync,
        sync_remotes,
        hosts,
    } = match parse_worker_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let json = if copilot_premium {
        premium_requests_blocking(None, allow_reparse).and_then(|n| Ok(serde_json::to_string(&n)?))
    } else if sync_remotes {
        sync_remotes_blocking(None, &hosts).and_then(|s| Ok(serde_json::to_string(&s)?))
    } else if let Some(raw) = provider {
        crate::agent_api::parse_provider_kind(&raw)
            .and_then(|kind| collect_single_provider_blocking(kind, allow_reparse))
            .and_then(|usage| Ok(serde_json::to_string(&usage)?))
    } else {
        let mode = if read_only {
            SyncMode::ReadOnly
        } else if ensure_fresh {
            SyncMode::EnsureFreshIfUnlocked {
                allow_reparse: true,
            }
        } else if force_sync {
            SyncMode::ForceLocal
        } else {
            SyncMode::EnsureFresh
        };
        let report = collect_blocking(None, Vec::new(), ALL_LOCAL_INSIGHT_PROVIDERS, &hosts, mode);
        serde_json::to_string(&report).map_err(Into::into)
    };
    match json {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(error) => {
            eprintln!("{error:#}");
            1
        }
    }
}

/// Collect a single provider's local usage snapshot (used by local-harness
/// accounts like Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, OpenClaw).
///
/// Pass `allow_reparse = true` when Local Insights is disabled so a pending
/// one-time Scriber revision re-parse still runs with the extended 180 s budget
/// instead of leaving the account card permanently frozen.
pub(crate) async fn collect_single_provider_usage(
    provider: ProviderKind,
    allow_reparse: bool,
) -> Result<Option<ProviderLocalUsage>> {
    let Some(kinds) = scriber_kinds(provider) else {
        return Ok(None);
    };
    let mut args = vec!["--provider", provider.as_str()];
    let timeout = if allow_reparse {
        args.push("--allow-reparse");
        if index_reparse_pending(None, &kinds) {
            FULL_INSIGHTS_WORKER_TIMEOUT
        } else {
            PROVIDER_WORKER_TIMEOUT
        }
    } else {
        PROVIDER_WORKER_TIMEOUT
    };
    match run_worker::<Option<ProviderLocalUsage>>(&args, timeout, false).await {
        Worker::Done(usage) => return Ok(usage),
        Worker::Failed(message) => return Err(anyhow::anyhow!(message)),
        Worker::BinaryChanged | Worker::Skipped => {}
    }
    tokio::task::spawn_blocking(move || collect_single_provider_blocking(provider, allow_reparse))
        .await
        .map_err(|error| anyhow::anyhow!("local provider scan task failed: {error}"))?
}

fn collect_single_provider_blocking(
    provider: ProviderKind,
    allow_reparse: bool,
) -> Result<Option<ProviderLocalUsage>> {
    collect_single_provider_at(None, provider, allow_reparse)
}

fn collect_single_provider_at(
    state_dir: Option<PathBuf>,
    provider: ProviderKind,
    allow_reparse: bool,
) -> Result<Option<ProviderLocalUsage>> {
    let Some(kinds) = scriber_kinds(provider) else {
        return Ok(None);
    };
    // A per-card refresh must never queue behind a long full sync that holds the
    // index lock: read the index as it is instead.
    let queries = Queries::open(
        state_dir,
        &kinds,
        SyncMode::EnsureFreshIfUnlocked { allow_reparse },
    )?;
    harness_usage(
        &queries,
        Some(provider),
        provider.as_str(),
        provider.display_name(),
        &kinds,
        &[],
        Local::now(),
        // Local-harness account cards only need costs, sessions and top model.
        Detail::Basic,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    /// Never sync; read the committed WAL snapshot directly.
    ReadOnly,
    /// Sync only if the index lock is not held by another process.
    /// When `allow_reparse` is false, skips syncing while a one-time Scriber
    /// revision re-parse is pending (deferring it to the 180 s full insights
    /// worker). When `allow_reparse` is true (e.g. Local Insights disabled),
    /// completes the re-parse so the card never freezes.
    EnsureFreshIfUnlocked { allow_reparse: bool },
    /// Sync stale local providers (`ensure_fresh`).
    EnsureFresh,
    /// Unconditionally run an incremental local sync (`sync_now`).
    ForceLocal,
}

fn sync_remotes_blocking(
    state_dir: Option<PathBuf>,
    hosts: &[String],
) -> Result<RemoteSyncSummary> {
    let cfg = match load_remotes_config_readonly(state_dir.as_deref()) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return Ok(RemoteSyncSummary::default()),
        Err(err) => {
            return Ok(RemoteSyncSummary {
                config_error: Some(format!("remotes.json error: {err:#}")),
                outcomes: Vec::new(),
            });
        }
    };

    let targets = if hosts.is_empty() {
        cfg.auto_sync_targets()
    } else {
        let mut resolved = Vec::new();
        for raw in hosts {
            match cfg.resolve_target(raw) {
                Ok(target) => resolved.push(target),
                Err(err) => {
                    return Ok(RemoteSyncSummary {
                        config_error: Some(format!("remote `{raw}`: {err:#}")),
                        outcomes: Vec::new(),
                    });
                }
            }
        }
        resolved
    };

    if targets.is_empty() {
        return Ok(RemoteSyncSummary::default());
    }

    let mut client = Scriber::with_config(ScriberConfig {
        state_dir,
        ..ScriberConfig::default()
    })
    .map_err(map_index_open_error)?;
    let raw_outcomes =
        scriber::remote::sync_remote_targets_best_effort(client.index_mut(), &targets);
    let outcomes = raw_outcomes
        .into_iter()
        .map(|o| {
            let (updated_sessions, warnings) = match o.report {
                Some(report) => (report.updated_sessions, report.warnings),
                None => (0, Vec::new()),
            };
            RemoteHostSyncOutcome {
                host: o.host,
                ssh_target: o.ssh_target,
                updated_sessions,
                error: o.error,
                warnings,
            }
        })
        .collect();
    Ok(RemoteSyncSummary {
        config_error: None,
        outcomes,
    })
}

/// Scriber queries against one already-synchronized index.
///
/// `Scriber`'s own query methods re-check every provider's staleness before
/// each call (~100 times per report). Sync once, then query the index
/// directly with the same provider scoping `Scriber` applies.
struct Queries {
    client: Scriber,
    scope: Vec<String>,
}

const NEWER_SCHEMA_ERROR_PREFIX: &str = "Update Burnrate to read the newer Scriber index";

/// True when `msg` represents a Scriber index whose schema version is newer
/// than this Burnrate build (either already rewritten or raw from Scriber).
pub(crate) fn is_newer_scriber_schema(msg: &str) -> bool {
    msg.trim_start().starts_with(NEWER_SCHEMA_ERROR_PREFIX) || friendly_index_error(msg).is_some()
}

/// Rewrite Scriber's CLI-oriented schema-version error (`index database schema
/// v<N> is newer than this scriber binary (v<M>); upgrade scriber ...`) into
/// an actionable Burnrate message so users are told to update Burnrate rather
/// than "upgrade scriber".
pub(crate) fn friendly_index_error(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let idx = lower.find("index database schema v")?;
    if !lower[idx..].contains("is newer than this scriber binary") {
        return None;
    }
    let after_schema = &raw[idx + "index database schema v".len()..];
    let found_ver: String = after_schema
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let supported_ver = lower[idx..]
        .find("(v")
        .map(|pos| {
            raw[idx + pos + 2..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());
    if !found_ver.is_empty()
        && let Some(supported) = supported_ver
    {
        Some(format!(
            "{NEWER_SCHEMA_ERROR_PREFIX} (schema v{found_ver}; this build supports up to v{supported})."
        ))
    } else {
        Some(format!("{NEWER_SCHEMA_ERROR_PREFIX} database."))
    }
}

pub(crate) fn map_index_open_error(error: anyhow::Error) -> anyhow::Error {
    let rendered = format!("{error:#}");
    match friendly_index_error(&rendered) {
        Some(friendly) => anyhow::anyhow!(friendly),
        None => error,
    }
}

impl Queries {
    fn open(state_dir: Option<PathBuf>, scope: &[Provider], mode: SyncMode) -> Result<Self> {
        let skip_sync = match mode {
            SyncMode::EnsureFreshIfUnlocked { allow_reparse } => {
                index_lock_busy(state_dir.as_deref())
                    || (!allow_reparse && index_reparse_pending(state_dir.as_deref(), scope))
            }
            _ => false,
        };
        let mut client = Scriber::with_config(ScriberConfig {
            state_dir,
            providers: scope.to_vec(),
            ..ScriberConfig::default()
        })
        .map_err(map_index_open_error)?;
        match mode {
            SyncMode::ReadOnly => {}
            SyncMode::EnsureFreshIfUnlocked { .. } => {
                if !skip_sync {
                    client.ensure_fresh()?;
                }
            }
            SyncMode::EnsureFresh => {
                client.ensure_fresh()?;
            }
            SyncMode::ForceLocal => {
                let _ = client.sync_now()?;
            }
        }
        Ok(Self {
            client,
            scope: scope_ids(scope)?,
        })
    }

    fn local_host(&self) -> &str {
        self.client.local_host()
    }

    fn resolve(&self, filter: &Filter) -> Result<ResolvedFilter> {
        let mut resolved = filter.resolve()?;
        if self.scope.is_empty() {
            return Ok(resolved);
        }
        if resolved.providers.is_empty() {
            resolved.providers = self.scope.clone();
            return Ok(resolved);
        }
        resolved.providers.retain(|id| self.scope.contains(id));
        if resolved.providers.is_empty() {
            resolved.providers.push(NO_PROVIDER_MATCH.to_string());
        }
        Ok(resolved)
    }

    fn sessions(
        &self,
        filter: Filter,
        limit: usize,
    ) -> Result<Vec<scriber::index::IndexedSession>> {
        self.client
            .index()
            .query_sessions(None, None, &self.resolve(&filter)?, limit)
    }

    fn cost_summary(&self, filter: Filter) -> Result<CostSummary> {
        self.client
            .index()
            .query_cost_summary(None, &self.resolve(&filter)?)
    }

    fn costs_by_host(&self, filter: Filter) -> Result<Vec<HostCostRow>> {
        self.client
            .index()
            .query_cost_by_host(None, &self.resolve(&filter)?)
    }

    fn host_status(&self, filter: Filter) -> Result<Vec<HostStatusRow>> {
        self.client.index().host_status(&self.resolve(&filter)?)
    }

    fn timeline(&self, filter: Filter, limit: usize) -> Result<Vec<TimelineRow>> {
        self.client
            .index()
            .query_timeline(&self.resolve(&filter)?, false, limit)
    }

    fn models(&self, filter: Filter) -> Result<Vec<ModelUsageRow>> {
        self.client
            .index()
            .query_model_usage(None, &self.resolve(&filter)?)
    }

    fn projects(&self, filter: Filter, limit: usize) -> Result<Vec<ProjectSummaryRow>> {
        self.client
            .index()
            .query_projects(None, &self.resolve(&filter)?, limit)
    }

    fn summary(&self, filter: Filter) -> Result<SummaryData> {
        self.client.index().query_summary(&self.resolve(&filter)?)
    }

    fn tools(&self, filter: Filter, limit: usize) -> Result<Vec<ToolRow>> {
        self.client
            .index()
            .query_tools_aggregate(None, &self.resolve(&filter)?, limit)
    }
}

/// Is another process holding scriber's index lock (a sync in progress)?
/// Only answers `true` for an index that already has data, so a cold start still
/// initializes normally.
fn index_lock_busy(state_dir: Option<&std::path::Path>) -> bool {
    let dir = match state_dir {
        Some(dir) => dir.to_path_buf(),
        None => match scriber::scriber_dir() {
            Ok(dir) => dir,
            Err(_) => return false,
        },
    };
    let has_data = std::fs::metadata(dir.join("index.db")).is_ok_and(|meta| meta.len() > 0);
    if !has_data {
        return false;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("index.db.lock"))
    else {
        return false;
    };
    // Dropping `file` releases the probe lock straight away when it was free.
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

/// Scriber's `PROVIDER_TELEMETRY_REVISION` (forces a one-time full re-parse
/// of every already-indexed non-Claude provider). Short-lived card workers (12 s
/// budget) skip syncing while that re-parse is pending and leave it to the 180 s
/// full insights worker so large providers don't time out and roll back.
const SCRIBER_PROVIDER_TELEMETRY_REVISION: i64 = 2;

/// Scriber 0.25's `PROVIDER_COST_REVISION` (forces a one-time full re-parse of
/// already-indexed OpenCode, Kilo Code, and Continue sessions to re-derive cost
/// from token pricing when native `cost` is zero or missing).
const SCRIBER_PROVIDER_COST_REVISION: i64 = 3;

fn index_reparse_pending(state_dir: Option<&std::path::Path>, scope: &[Provider]) -> bool {
    if scope.is_empty() {
        return false;
    }
    let dir = match state_dir {
        Some(dir) => dir.to_path_buf(),
        None => match scriber_dir_readonly() {
            Some(dir) => dir,
            None => return false,
        },
    };
    let db_path = dir.join("index.db");
    if !std::fs::metadata(&db_path).is_ok_and(|meta| meta.len() > 0) {
        return false;
    }
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    let meta_get = |key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .ok()
    };
    for &kind in scope {
        if kind == Provider::Claude {
            continue;
        }
        let id = kind.id();
        // Only treat already-synced providers as needing a heavy upgrade re-parse;
        // cold/first-time installs still sync normally.
        if meta_get(&format!("last_sync:{id}")).is_none() {
            continue;
        }
        let telemetry_rev = meta_get(&format!("provider_telemetry_revision:{id}"))
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        if telemetry_rev < SCRIBER_PROVIDER_TELEMETRY_REVISION {
            return true;
        }
        if matches!(
            kind,
            Provider::OpenCode | Provider::Kilo | Provider::Continue
        ) {
            let cost_rev = meta_get(&format!("provider_cost_revision:{id}"))
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            if cost_rev < SCRIBER_PROVIDER_COST_REVISION {
                return true;
            }
        }
    }
    false
}

/// The provider ids to restrict queries to.
///
/// When `kinds` is empty (full multi-host reports), return an empty scope so
/// indexed sessions from synced remote hosts are still returned even when that
/// harness is not installed locally on disk.
fn scope_ids(kinds: &[Provider]) -> Result<Vec<String>> {
    if kinds.is_empty() {
        return Ok(Vec::new());
    }
    let sources = scriber::config::source_config()?;
    let mut providers = scriber::providers::all_configured(&sources)?;
    providers.retain(|provider| kinds.iter().any(|kind| kind.id() == provider.id()));
    let mut ids: Vec<String> = providers
        .iter()
        .map(|provider| provider.id().to_string())
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Full,
    /// Skip project, tool and summary breakdowns nobody reads.
    Basic,
}

fn unavailable(message: String) -> LocalUsageReport {
    LocalUsageReport {
        available: false,
        message: Some(message),
        providers: Vec::new(),
        total_today_cost_usd: 0.0,
        total_week_cost_usd: 0.0,
        total_month_cost_usd: 0.0,
        total_projected_month_cost_usd: None,
        total_today_sessions: 0,
        total_month_input_tokens: 0,
        total_month_output_tokens: 0,
        total_month_cache_read_tokens: 0,
        total_month_cache_creation_tokens: 0,
        median_turn_duration_ms: None,
        total_files_modified: 0,
        total_prs: 0,
        top_tools: Vec::new(),
        top_projects: Vec::new(),
        combined_daily: Vec::new(),
        local_host: None,
        hosts: Vec::new(),
        generated_at: Utc::now(),
    }
}

fn collect_blocking(
    state_dir: Option<PathBuf>,
    scope: Vec<Provider>,
    providers: &[ProviderKind],
    hosts: &[String],
    mode: SyncMode,
) -> LocalUsageReport {
    match try_collect(state_dir, scope, providers, hosts, mode) {
        Ok(report) => report,
        Err(error) => {
            let rendered = format!("{error:#}");
            if rendered.starts_with(NEWER_SCHEMA_ERROR_PREFIX) {
                unavailable(rendered)
            } else {
                unavailable(format!("local insights unavailable: {rendered}"))
            }
        }
    }
}

fn try_collect(
    state_dir: Option<PathBuf>,
    scope: Vec<Provider>,
    providers: &[ProviderKind],
    host_filter: &[String],
    mode: SyncMode,
) -> Result<LocalUsageReport> {
    let include_extra = scope.is_empty();
    let queries = Queries::open(state_dir, &scope, mode)?;
    let now = Local::now();

    let mut rows = Vec::new();
    let mut seen: Vec<ProviderKind> = Vec::new();
    let mut active_kinds: Vec<Provider> = Vec::new();

    for &provider in providers {
        if seen.contains(&provider) {
            continue;
        }
        seen.push(provider);
        let Some(kinds) = scriber_kinds(provider) else {
            continue;
        };
        if let Some(usage) = harness_usage(
            &queries,
            Some(provider),
            provider.as_str(),
            provider.display_name(),
            &kinds,
            host_filter,
            now,
            Detail::Full,
        )? {
            active_kinds.extend(kinds);
            rows.push(usage);
        }
    }

    if include_extra {
        for &(kind, source_id, display_name) in EXTRA_SCRIBER_HARNESSES {
            if let Some(usage) = harness_usage(
                &queries,
                None,
                source_id,
                display_name,
                &[kind],
                host_filter,
                now,
                Detail::Full,
            )? {
                active_kinds.push(kind);
                rows.push(usage);
            }
        }
    }

    let total_today_cost_usd: f64 = rows.iter().map(|r| r.today_cost_usd).sum();
    let total_week_cost_usd: f64 = rows.iter().map(|r| r.week_cost_usd).sum();
    let total_month_cost_usd: f64 = rows.iter().map(|r| r.month_cost_usd).sum();
    let total_today_sessions: i64 = rows.iter().map(|r| r.today_sessions).sum();
    let total_month_input_tokens: i64 = rows.iter().map(|r| r.month_input_tokens).sum();
    let total_month_output_tokens: i64 = rows.iter().map(|r| r.month_output_tokens).sum();
    let total_month_cache_read_tokens: i64 = rows.iter().map(|r| r.month_cache_read_tokens).sum();
    let total_month_cache_creation_tokens: i64 =
        rows.iter().map(|r| r.month_cache_creation_tokens).sum();
    let total_projected_month_cost_usd =
        projected_month_cost(total_month_cost_usd, now.date_naive());
    let combined_daily = merge_daily_series(&rows, now.date_naive());

    let (median_turn_duration_ms, total_files_modified, total_prs, top_tools, top_projects) =
        if active_kinds.is_empty() {
            (None, 0, 0, Vec::new(), Vec::new())
        } else {
            let overall_month_filter = Filter {
                providers: active_kinds.clone(),
                hosts: host_filter.to_vec(),
                since: Some(start_of_month(now)),
                ..Filter::default()
            };
            let summary = queries.summary(overall_month_filter.clone()).ok();
            let top_tools = queries
                .tools(overall_month_filter.clone(), TOOL_QUERY_LIMIT)
                .map(canonical_tool_breakdown)
                .unwrap_or_default();
            let top_projects = queries
                .projects(overall_month_filter, TOP_LIMIT)
                .map(project_breakdown)
                .unwrap_or_default();
            match summary {
                Some(s) => (
                    s.median_turn_duration_ms,
                    s.files_modified_count,
                    s.pr_count,
                    top_tools,
                    top_projects,
                ),
                None => (None, 0, 0, top_tools, top_projects),
            }
        };

    let hosts = collect_host_breakdown(&queries, &active_kinds, host_filter, now);
    let local_host = Some(queries.local_host().to_string());

    let message = rows
        .is_empty()
        .then(|| "No local session history found yet.".to_string());
    Ok(LocalUsageReport {
        available: true,
        message,
        providers: rows,
        total_today_cost_usd,
        total_week_cost_usd,
        total_month_cost_usd,
        total_projected_month_cost_usd,
        total_today_sessions,
        total_month_input_tokens,
        total_month_output_tokens,
        total_month_cache_read_tokens,
        total_month_cache_creation_tokens,
        median_turn_duration_ms,
        total_files_modified,
        total_prs,
        top_tools,
        top_projects,
        combined_daily,
        local_host,
        hosts,
        generated_at: Utc::now(),
    })
}

fn collect_host_breakdown(
    queries: &Queries,
    active_kinds: &[Provider],
    host_filter: &[String],
    now: DateTime<Local>,
) -> Vec<LocalHostUsage> {
    let make_filter = |since: Option<String>| Filter {
        providers: active_kinds.to_vec(),
        hosts: host_filter.to_vec(),
        since,
        ..Filter::default()
    };
    let month_rows = queries
        .costs_by_host(make_filter(Some(start_of_month(now))))
        .unwrap_or_default();
    let week_rows = queries
        .costs_by_host(make_filter(Some("7d".to_string())))
        .unwrap_or_default();
    let today_rows = queries
        .costs_by_host(make_filter(Some(start_of_day(now))))
        .unwrap_or_default();
    let status_rows = queries.host_status(make_filter(None)).unwrap_or_default();

    let week_map: HashMap<String, f64> = week_rows
        .into_iter()
        .map(|r| (r.host, r.cost_usd))
        .collect();
    let today_map: HashMap<String, (f64, i64)> = today_rows
        .into_iter()
        .map(|r| (r.host, (r.cost_usd, r.session_count)))
        .collect();
    let mut status_map: HashMap<String, HostStatusRow> = status_rows
        .into_iter()
        .map(|r| (r.host.clone(), r))
        .collect();

    let mut out = Vec::new();
    for row in month_rows {
        let (today_cost_usd, today_sessions) =
            today_map.get(&row.host).copied().unwrap_or((0.0, 0));
        let week_cost_usd = week_map.get(&row.host).copied().unwrap_or(0.0);
        let status = status_map.remove(&row.host);
        let last_sync_at = status
            .as_ref()
            .and_then(|s| s.last_sync)
            .and_then(|ts| DateTime::from_timestamp(ts, 0));
        let ssh_target = status.and_then(|s| s.ssh_target);
        out.push(LocalHostUsage {
            host: row.host,
            is_local: row.is_local,
            today_cost_usd,
            today_sessions,
            week_cost_usd,
            month_cost_usd: row.cost_usd,
            month_sessions: row.session_count,
            month_input_tokens: row.input_tokens,
            month_output_tokens: row.output_tokens,
            month_cache_read_tokens: row.cache_read_tokens,
            month_cache_creation_tokens: row.cache_creation_tokens,
            providers: row.providers,
            last_sync_at,
            ssh_target,
            sync_error: None,
            warnings: Vec::new(),
        });
    }

    // Include hosts present in the index that have 0 MTD sessions (e.g. historical
    // remote hosts synced earlier) so users still see them in host status.
    for (host, status) in status_map {
        let (today_cost_usd, today_sessions) = today_map.get(&host).copied().unwrap_or((0.0, 0));
        let week_cost_usd = week_map.get(&host).copied().unwrap_or(0.0);
        let last_sync_at = status
            .last_sync
            .and_then(|ts| DateTime::from_timestamp(ts, 0));
        out.push(LocalHostUsage {
            host,
            is_local: status.is_local,
            today_cost_usd,
            today_sessions,
            week_cost_usd,
            month_cost_usd: 0.0,
            month_sessions: 0,
            month_input_tokens: 0,
            month_output_tokens: 0,
            month_cache_read_tokens: 0,
            month_cache_creation_tokens: 0,
            providers: status.providers,
            last_sync_at,
            ssh_target: status.ssh_target,
            sync_error: None,
            warnings: Vec::new(),
        });
    }

    out.sort_by(|a, b| {
        b.month_cost_usd
            .total_cmp(&a.month_cost_usd)
            .then_with(|| b.month_sessions.cmp(&a.month_sessions))
            .then_with(|| b.is_local.cmp(&a.is_local))
            .then_with(|| a.host.cmp(&b.host))
    });
    out
}

fn merge_daily_series(rows: &[ProviderLocalUsage], today: NaiveDate) -> Vec<LocalDailyUsage> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut by_date: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for offset in (0..TIMELINE_DAYS as i64).rev() {
        if let Some(date) = today.checked_sub_days(chrono::Days::new(offset as u64)) {
            by_date.insert(date.format("%Y-%m-%d").to_string(), (0.0, 0));
        }
    }
    for provider in rows {
        for day in &provider.daily {
            let entry = by_date.entry(day.date.clone()).or_insert((0.0, 0));
            entry.0 += day.cost_usd;
            entry.1 += day.sessions;
        }
    }
    by_date
        .into_iter()
        .map(|(date, (cost_usd, sessions))| LocalDailyUsage {
            date,
            cost_usd,
            sessions,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn harness_usage(
    client: &Queries,
    provider: Option<ProviderKind>,
    source_id: &str,
    display_name: &str,
    kinds: &[Provider],
    hosts: &[String],
    now: DateTime<Local>,
    detail: Detail,
) -> Result<Option<ProviderLocalUsage>> {
    let since = |value: String| Filter {
        providers: kinds.to_vec(),
        hosts: hosts.to_vec(),
        since: Some(value),
        ..Filter::default()
    };

    let month_filter = since(start_of_month(now));
    let month = client.cost_summary(month_filter.clone())?;
    let week = client.cost_summary(since("7d".to_string()))?;
    let timeline = client.timeline(since(format!("{TIMELINE_DAYS}d")), TIMELINE_DAYS)?;
    let has_timeline_activity = timeline
        .iter()
        .any(|row| row.session_count > 0 || row.cost_usd > 0.0);
    if month.session_count == 0
        && month.cost_usd <= 0.0
        && week.session_count == 0
        && !has_timeline_activity
    {
        return Ok(None);
    }

    let today = client.cost_summary(since(start_of_day(now)))?;
    let (top_model, model_distribution) = model_breakdown(client.models(month_filter.clone())?);
    let (summary, top_projects, top_tools) = if detail == Detail::Full {
        (
            client.summary(month_filter.clone()).ok(),
            project_breakdown(client.projects(month_filter.clone(), TOP_LIMIT)?),
            client
                .tools(month_filter, TOOL_QUERY_LIMIT)
                .map(canonical_tool_breakdown)
                .unwrap_or_default(),
        )
    } else {
        (None, Vec::new(), Vec::new())
    };

    Ok(Some(ProviderLocalUsage {
        provider,
        source_id: source_id.to_string(),
        display_name: display_name.to_string(),
        today_cost_usd: today.cost_usd,
        today_sessions: today.session_count,
        week_cost_usd: week.cost_usd,
        month_cost_usd: month.cost_usd,
        projected_month_cost_usd: projected_month_cost(month.cost_usd, now.date_naive()),
        month_input_tokens: month.input_tokens,
        month_output_tokens: month.output_tokens,
        month_cache_read_tokens: month.cache_read_tokens,
        month_cache_creation_tokens: month.cache_creation_tokens,
        median_turn_duration_ms: summary.as_ref().and_then(|s| s.median_turn_duration_ms),
        files_modified_count: summary.as_ref().map_or(0, |s| s.files_modified_count),
        pr_count: summary.as_ref().map_or(0, |s| s.pr_count),
        top_tools,
        top_model,
        model_distribution,
        top_projects,
        daily: daily_series(timeline, now.date_naive()),
    }))
}

fn project_breakdown(rows: Vec<ProjectSummaryRow>) -> Vec<LocalProjectCost> {
    rows.into_iter()
        .map(|row| {
            let label = if row.label.trim().is_empty() {
                row.project
            } else {
                row.label
            };
            LocalProjectCost {
                project: label,
                sessions: row.session_count,
                cost_usd: row.cost_usd,
                worktree_count: row.worktree_count,
                providers: row.providers,
                hosts: row.hosts,
            }
        })
        .collect()
}

fn canonical_tool_breakdown(rows: Vec<ToolRow>) -> Vec<LocalToolUsage> {
    let mut totals: BTreeMap<&'static str, i64> = BTreeMap::new();
    for row in rows {
        if row.count <= 0 {
            continue;
        }
        let canonical = canonical_tool_name(&row.tool_name);
        *totals.entry(canonical).or_insert(0) += row.count;
    }
    let mut list: Vec<LocalToolUsage> = totals
        .into_iter()
        .map(|(tool, count)| LocalToolUsage {
            tool: tool.to_string(),
            count,
        })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tool.cmp(&b.tool)));
    list.truncate(TOP_LIMIT);
    list
}

fn daily_series(rows: Vec<TimelineRow>, today: NaiveDate) -> Vec<LocalDailyUsage> {
    let mut by_date: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for offset in (0..TIMELINE_DAYS as i64).rev() {
        if let Some(date) = today.checked_sub_days(chrono::Days::new(offset as u64)) {
            by_date.insert(date.format("%Y-%m-%d").to_string(), (0.0, 0));
        }
    }
    for row in rows {
        let entry = by_date.entry(row.bucket).or_insert((0.0, 0));
        entry.0 += row.cost_usd;
        entry.1 += row.session_count;
    }
    by_date
        .into_iter()
        .map(|(date, (cost_usd, sessions))| LocalDailyUsage {
            date,
            cost_usd,
            sessions,
        })
        .collect()
}

fn model_breakdown(rows: Vec<ModelUsageRow>) -> (Option<String>, Vec<LocalModelUsage>) {
    let mut distribution: Vec<LocalModelUsage> = rows
        .into_iter()
        .filter(|row| row.session_count > 0 || row.cost_usd > 0.0)
        .map(|row| LocalModelUsage {
            model: row.model,
            sessions: row.session_count,
            cost_usd: row.cost_usd,
        })
        .collect();
    distribution.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then(b.sessions.cmp(&a.sessions))
    });
    distribution.truncate(TOP_LIMIT);
    let top_model = distribution.first().map(|row| row.model.clone());
    (top_model, distribution)
}

pub(crate) fn projected_month_cost(month_cost: f64, today: NaiveDate) -> Option<f64> {
    if month_cost <= 0.0 {
        return None;
    }
    let day = f64::from(today.day());
    let days = f64::from(days_in_month(today.year(), today.month()));
    Some(month_cost * days / day)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next_month_start = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next_month_start
        .and_then(|date| date.pred_opt())
        .map(|date| date.day())
        .expect("every month has a last day")
}

fn start_of_day(now: DateTime<Local>) -> String {
    local_midnight(now.date_naive()).to_rfc3339()
}

fn start_of_month(now: DateTime<Local>) -> String {
    let first = now.date_naive().with_day(1).expect("day 1 exists");
    local_midnight(first).to_rfc3339()
}

fn start_of_month_utc_dt(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive()
        .with_day(1)
        .expect("day 1 exists")
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists")
        .and_utc()
}

fn local_midnight(date: NaiveDate) -> DateTime<Utc> {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight exists");
    naive
        .and_local_timezone(Local)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| naive.and_utc())
}

pub(crate) async fn copilot_premium_requests_mtd(allow_reparse: bool) -> Result<u64> {
    let mut args = vec!["--copilot-premium"];
    let timeout = if allow_reparse {
        args.push("--allow-reparse");
        if index_reparse_pending(None, &[Provider::Copilot]) {
            FULL_INSIGHTS_WORKER_TIMEOUT
        } else {
            PROVIDER_WORKER_TIMEOUT
        }
    } else {
        PROVIDER_WORKER_TIMEOUT
    };
    match run_worker::<u64>(&args, timeout, false).await {
        Worker::Done(count) => return Ok(count),
        Worker::Failed(message) => return Err(anyhow::anyhow!(message)),
        Worker::BinaryChanged | Worker::Skipped => {}
    }
    match tokio::task::spawn_blocking(move || premium_requests_blocking(None, allow_reparse)).await
    {
        Ok(result) => result,
        Err(error) => Err(anyhow::anyhow!("premium request scan task failed: {error}")),
    }
}

fn premium_requests_blocking(state_dir: Option<PathBuf>, allow_reparse: bool) -> Result<u64> {
    let queries = Queries::open(
        state_dir,
        &[Provider::Copilot],
        SyncMode::EnsureFreshIfUnlocked { allow_reparse },
    )?;
    let month_start = start_of_month_utc_dt(Utc::now());
    let month_start_ms = month_start.timestamp_millis();
    let filter = Filter {
        providers: vec![Provider::Copilot],
        // Copilot premium request allowances reset on the 1st of each month at 00:00 UTC.
        since: Some(month_start.to_rfc3339()),
        ..Filter::default()
    };
    let sessions = queries.sessions(filter, 100_000)?;
    Ok(sum_premium_requests_since(&sessions, month_start_ms))
}

pub(crate) fn sum_premium_requests(sessions: &[scriber::index::IndexedSession]) -> u64 {
    sessions
        .iter()
        .filter_map(|session| session.extras.as_deref())
        .filter_map(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .filter_map(|extras| extras.get("premium_requests").and_then(|v| v.as_u64()))
        .sum()
}

/// Sum Copilot premium requests for sessions started on or after `month_start_ms`
/// (approximate session-level attribution so a session started on the last day of
/// the previous month and resumed on the 1st does not shift its entire count into
/// the new month and trigger false quota alerts).
fn sum_premium_requests_since(
    sessions: &[scriber::index::IndexedSession],
    month_start_ms: i64,
) -> u64 {
    let in_month: Vec<scriber::index::IndexedSession> = sessions
        .iter()
        .filter(|s| {
            s.first_timestamp_ms
                .or(s.last_timestamp_ms)
                .is_none_or(|ts| ts >= month_start_ms)
        })
        .cloned()
        .collect();
    sum_premium_requests(&in_month)
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;

    use chrono::{DateTime, Utc};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) fn with_scriber_env<R>(
        state_dir: Option<&Path>,
        copilot_dir: Option<&Path>,
        body: impl FnOnce() -> R,
    ) -> R {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        let apply = |key: &str, value: Option<&Path>| match value {
            Some(dir) => unsafe { std::env::set_var(key, dir) },
            None => unsafe { std::env::remove_var(key) },
        };
        apply("SCRIBER_DIR", state_dir);
        apply("SCRIBER_COPILOT_DIR", copilot_dir);
        unsafe {
            std::env::remove_var("CLAUDEX_DIR");
            std::env::remove_var("CLAUDEX_COPILOT_DIR");
        }
        struct ResetOnDrop;
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                unsafe {
                    std::env::remove_var("SCRIBER_DIR");
                    std::env::remove_var("SCRIBER_COPILOT_DIR");
                    std::env::remove_var("CLAUDEX_DIR");
                    std::env::remove_var("CLAUDEX_COPILOT_DIR");
                }
            }
        }
        let _reset = ResetOnDrop;
        body()
    }

    pub(crate) fn write_copilot_fixture(
        base: &Path,
        session_id: &str,
        at: DateTime<Utc>,
        premium_requests: u64,
    ) {
        let dir = base.join("session-state").join(session_id);
        fs::create_dir_all(&dir).unwrap();
        let ts = at.to_rfc3339();
        let later = (at + chrono::Duration::minutes(5)).to_rfc3339();
        let events = format!(
            concat!(
                "{{\"type\":\"session.start\",\"timestamp\":\"{ts}\",\"data\":{{\"sessionId\":\"{id}\",",
                "\"selectedModel\":\"gpt-5\",\"context\":{{\"cwd\":\"/work/demo\"}}}}}}\n",
                "{{\"type\":\"user.message\",\"timestamp\":\"{ts}\",\"data\":{{\"content\":\"hi\"}}}}\n",
                "{{\"type\":\"session.shutdown\",\"timestamp\":\"{later}\",\"data\":{{",
                "\"totalPremiumRequests\":{premium},",
                "\"modelMetrics\":{{\"gpt-5\":{{\"usage\":{{\"inputTokens\":120,\"outputTokens\":40,",
                "\"cacheReadTokens\":600,\"cacheWriteTokens\":80}},\"requests\":{{\"count\":2}}}}}}}}}}\n",
            ),
            ts = ts,
            later = later,
            id = session_id,
            premium = premium_requests,
        );
        fs::write(dir.join("events.jsonl"), events).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::test_support::{with_scriber_env, write_copilot_fixture};
    use super::*;

    #[test]
    fn worker_arguments_are_validated() {
        let args = |a: &[&str]| a.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(parse_worker_args(&[]), Ok(WorkerArgs::default()));
        assert_eq!(
            parse_worker_args(&args(&["--provider", "pi"])),
            Ok(WorkerArgs {
                provider: Some("pi".into()),
                ..WorkerArgs::default()
            })
        );
        assert_eq!(
            parse_worker_args(&args(&["--read-only", "--host", "hal9000"])),
            Ok(WorkerArgs {
                read_only: true,
                hosts: vec!["hal9000".into()],
                ..WorkerArgs::default()
            })
        );
        assert_eq!(
            parse_worker_args(&args(&["--sync-remotes", "--host", "plato"])),
            Ok(WorkerArgs {
                sync_remotes: true,
                hosts: vec!["plato".into()],
                ..WorkerArgs::default()
            })
        );
        assert_eq!(
            parse_worker_args(&args(&["--provider", "pi", "--allow-reparse"])),
            Ok(WorkerArgs {
                provider: Some("pi".into()),
                allow_reparse: true,
                ..WorkerArgs::default()
            })
        );
        assert_eq!(
            parse_worker_args(&args(&["--copilot-premium", "--allow-reparse"])),
            Ok(WorkerArgs {
                copilot_premium: true,
                allow_reparse: true,
                ..WorkerArgs::default()
            })
        );
        assert!(parse_worker_args(&args(&["--provider"])).is_err());
        assert!(parse_worker_args(&args(&["--host"])).is_err());
        assert!(parse_worker_args(&args(&["--copilot-premium", "--provider", "pi"])).is_err());
        assert!(parse_worker_args(&args(&["--read-only", "--force-sync"])).is_err());
        assert!(parse_worker_args(&args(&["--read-only", "--allow-reparse"])).is_err());
        assert!(parse_worker_args(&args(&["--allow-reparse"])).is_err());
        assert!(parse_worker_args(&args(&["--provider", "pi", "--host", "hal9000"])).is_err());
        assert!(parse_worker_args(&args(&["--bogus"])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn launch_binary_identity_matches_the_running_test_binary() {
        let identity = binary_identity();
        assert!(identity.is_some());
        assert_eq!(identity, binary_identity());
    }

    #[test]
    fn maps_all_local_harnesses_and_antigravity_to_scriber_kinds() {
        assert_eq!(
            scriber_kinds(ProviderKind::ClaudeCode),
            Some(vec![Provider::Claude])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Codex),
            Some(vec![Provider::Codex])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Antigravity),
            Some(vec![Provider::Antigravity])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Copilot),
            Some(vec![Provider::Copilot, Provider::CopilotVscode])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::GeminiCli),
            Some(vec![Provider::Gemini])
        );
        assert_eq!(scriber_kinds(ProviderKind::Pi), Some(vec![Provider::Pi]));
        assert_eq!(scriber_kinds(ProviderKind::Omp), Some(vec![Provider::Omp]));
        assert_eq!(
            scriber_kinds(ProviderKind::OpenCode),
            Some(vec![Provider::OpenCode])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Cline),
            Some(vec![Provider::Cline])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::RooCode),
            Some(vec![Provider::Roo])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::OpenClaw),
            Some(vec![Provider::OpenClaw])
        );
        assert_eq!(scriber_kinds(ProviderKind::Aws), None);
        assert_eq!(scriber_kinds(ProviderKind::OpenRouter), None);

        // Exhaustiveness guard: every harness in `scriber::filter::ProviderKind::ALL`
        // must be covered by either `ALL_LOCAL_INSIGHT_PROVIDERS` or `EXTRA_SCRIBER_HARNESSES`.
        let mut covered: Vec<Provider> = ALL_LOCAL_INSIGHT_PROVIDERS
            .iter()
            .filter_map(|&p| scriber_kinds(p))
            .flatten()
            .collect();
        covered.extend(EXTRA_SCRIBER_HARNESSES.iter().map(|&(p, _, _)| p));
        for &kind in Provider::ALL {
            assert!(
                covered.contains(&kind),
                "scriber harness {kind:?} (`{}`) is missing from Burnrate Insights coverage",
                kind.id()
            );
        }
        assert_eq!(covered.len(), Provider::ALL.len());
    }

    #[test]
    fn canonical_tool_breakdown_unifies_cross_harness_tools() {
        let rows = vec![
            ToolRow {
                tool_name: "Bash".into(),
                count: 10,
            },
            ToolRow {
                tool_name: "default_api:run_command".into(),
                count: 5,
            },
            ToolRow {
                tool_name: "read_file".into(),
                count: 8,
            },
            ToolRow {
                tool_name: "Read".into(),
                count: 4,
            },
            ToolRow {
                tool_name: "apply_patch".into(),
                count: 7,
            },
        ];
        let out = canonical_tool_breakdown(rows);
        assert_eq!(out[0].tool, "shell");
        assert_eq!(out[0].count, 15);
        assert_eq!(out[1].tool, "read");
        assert_eq!(out[1].count, 12);
        assert_eq!(out[2].tool, "edit");
        assert_eq!(out[2].count, 7);
    }

    #[test]
    fn card_refreshes_read_the_index_while_another_process_holds_the_sync_lock() {
        let state = tempdir().unwrap();
        let copilot_home = tempdir().unwrap();
        write_copilot_fixture(copilot_home.path(), "22222222-bbbb", Utc::now(), 5);

        with_scriber_env(Some(state.path()), Some(copilot_home.path()), || {
            // Build the index first, as a finished earlier sync would have.
            assert_eq!(
                premium_requests_blocking(Some(state.path().to_path_buf()), false).unwrap(),
                5
            );
            // A long full sync now holds the index lock.
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(state.path().join("index.db.lock"))
                .unwrap();
            lock.lock().unwrap();
            assert!(index_lock_busy(Some(state.path())));

            let started = std::time::Instant::now();
            assert_eq!(
                premium_requests_blocking(Some(state.path().to_path_buf()), false).unwrap(),
                5
            );
            let usage = collect_single_provider_at(
                Some(state.path().to_path_buf()),
                ProviderKind::Copilot,
                false,
            )
            .unwrap();
            assert!(usage.is_some());
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "card refresh waited on the held index lock"
            );

            drop(lock);
            assert!(!index_lock_busy(Some(state.path())));
        });
    }

    #[test]
    fn a_missing_or_empty_index_is_never_reported_busy() {
        let state = tempdir().unwrap();
        assert!(!index_lock_busy(Some(state.path())));
        std::fs::write(state.path().join("index.db"), b"").unwrap();
        std::fs::write(state.path().join("index.db.lock"), b"").unwrap();
        assert!(!index_lock_busy(Some(state.path())));
    }

    #[test]
    fn collects_copilot_usage_and_cache_tokens_from_hermetic_fixture() {
        let state = tempdir().unwrap();
        let copilot_home = tempdir().unwrap();
        write_copilot_fixture(copilot_home.path(), "11111111-aaaa", Utc::now(), 7);

        let report = with_scriber_env(Some(state.path()), Some(copilot_home.path()), || {
            collect_blocking(
                Some(state.path().to_path_buf()),
                vec![Provider::Copilot],
                &[ProviderKind::Copilot, ProviderKind::OpenRouter],
                &[],
                SyncMode::EnsureFresh,
            )
        });

        assert!(report.available, "report: {:?}", report.message);
        assert_eq!(report.providers.len(), 1);
        assert_eq!(report.providers[0].provider, Some(ProviderKind::Copilot));
        assert_eq!(report.total_today_sessions, 1);
        assert_eq!(report.total_month_cache_read_tokens, 600);
        assert_eq!(report.total_month_cache_creation_tokens, 80);
        assert!(report.cache_hit_rate_pct().is_some_and(|r| r > 70.0));
        assert_eq!(report.top_projects.len(), 1);
        assert!(report.local_host.is_some());
        assert_eq!(report.hosts.len(), 1);
        assert!(report.hosts[0].is_local);
    }

    #[test]
    fn malformed_remotes_json_returns_config_error_without_failing() {
        let state = tempdir().unwrap();
        std::fs::write(state.path().join("remotes.json"), "{ invalid json").unwrap();
        let summary = sync_remotes_blocking(Some(state.path().to_path_buf()), &[]).unwrap();
        assert!(summary.config_error.is_some());
        assert!(summary.outcomes.is_empty());
    }

    #[test]
    fn host_breakdown_and_host_filter_separate_local_and_remote_sessions() {
        let state = tempdir().unwrap();
        let copilot_home = tempdir().unwrap();
        write_copilot_fixture(copilot_home.path(), "11111111-aaaa", Utc::now(), 7);

        with_scriber_env(Some(state.path()), Some(copilot_home.path()), || {
            // Seed local index first.
            let initial = collect_blocking(
                Some(state.path().to_path_buf()),
                vec![Provider::Copilot],
                &[ProviderKind::Copilot],
                &[],
                SyncMode::EnsureFresh,
            );
            assert!(initial.available);
            assert_eq!(initial.hosts.len(), 1);

            // Inject a remote host session directly into the v14 index.
            let db = rusqlite::Connection::open(state.path().join("index.db")).unwrap();
            let now_ms = Utc::now().timestamp_millis();
            db.execute(
                "INSERT INTO sessions(provider, host, project_name, session_id, file_path,
                    first_timestamp, last_timestamp, file_size, file_mtime, indexed_at)
                 VALUES ('codex', 'hal9000', '/remote/proj', 'rem-1', '/remotes/hal9000/s1.jsonl',
                         ?1, ?1, 100, 1, 1)",
                [now_ms],
            )
            .unwrap();
            let row_id = db.last_insert_rowid();
            db.execute(
                "INSERT INTO token_usage(session_id, model, cost_usd, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens)
                 VALUES (?1, 'gpt-5', 12.5, 1000, 500, 0, 0)",
                [row_id],
            )
            .unwrap();
            drop(db);

            // Unfiltered read-only report sees both local and remote hosts.
            let all = collect_blocking(
                Some(state.path().to_path_buf()),
                Vec::new(),
                &[ProviderKind::Copilot, ProviderKind::Codex],
                &[],
                SyncMode::ReadOnly,
            );
            assert!(all.available);
            assert_eq!(all.hosts.len(), 2);
            assert!(all.hosts.iter().any(|h| h.host == "hal9000" && !h.is_local));
            assert!(all.hosts.iter().any(|h| h.is_local));

            // Filtering by `hal9000` returns only remote sessions & spend.
            let remote_only = collect_blocking(
                Some(state.path().to_path_buf()),
                Vec::new(),
                &[ProviderKind::Copilot, ProviderKind::Codex],
                &["hal9000".to_string()],
                SyncMode::ReadOnly,
            );
            assert!(remote_only.available);
            assert_eq!(remote_only.hosts.len(), 1);
            assert_eq!(remote_only.hosts[0].host, "hal9000");
            assert!((remote_only.total_month_cost_usd - 12.5).abs() < 0.01);
        });
    }

    #[test]
    fn local_host_readonly_respects_override_and_strips_domain() {
        let state = tempdir().unwrap();
        with_scriber_env(Some(state.path()), None, || {
            let prev_host = std::env::var_os("SCRIBER_HOST");
            let prev_remotes = std::env::var_os("SCRIBER_REMOTES_CONFIG");
            struct Restore(Option<std::ffi::OsString>, Option<std::ffi::OsString>);
            impl Drop for Restore {
                fn drop(&mut self) {
                    unsafe {
                        match &self.0 {
                            Some(v) => std::env::set_var("SCRIBER_HOST", v),
                            None => std::env::remove_var("SCRIBER_HOST"),
                        }
                        match &self.1 {
                            Some(v) => std::env::set_var("SCRIBER_REMOTES_CONFIG", v),
                            None => std::env::remove_var("SCRIBER_REMOTES_CONFIG"),
                        }
                    }
                }
            }
            let _restore = Restore(prev_host, prev_remotes);
            unsafe {
                std::env::remove_var("SCRIBER_REMOTES_CONFIG");
                std::env::set_var("SCRIBER_HOST", "My-Workstation");
            }
            assert_eq!(local_host_readonly(), "my-workstation");

            unsafe {
                std::env::remove_var("SCRIBER_HOST");
            }
            // Without SCRIBER_HOST or remotes.json, returns the short OS hostname
            // (no domain dots) rather than an FQDN.
            let detected = local_host_readonly();
            assert!(!detected.is_empty());
            assert!(
                !detected.contains('.'),
                "expected short hostname without domain suffix, got `{detected}`"
            );

            // Header-only parsing honors `local_host` even if a remote entry is invalid.
            std::fs::write(
                state.path().join("remotes.json"),
                r#"{"local_host":"My-Mac","remotes":{"bad":{"ssh":"-oProxyCommand=id"}}}"#,
            )
            .unwrap();
            assert_eq!(local_host_readonly(), "my-mac");
        });
    }

    #[test]
    fn copilot_premium_requests_exclude_prior_month_sessions_resumed_this_month() {
        let month_start = start_of_month_utc_dt(Utc::now());
        let prev_month = month_start - chrono::Duration::hours(2);
        let this_month = month_start + chrono::Duration::hours(2);
        let make = |first: DateTime<Utc>, last: DateTime<Utc>, premium: u64| {
            scriber::index::IndexedSession {
                rowid: 1,
                host: String::new(),
                provider: "copilot".into(),
                project_name: "/work/demo".into(),
                session_id: Some("s".into()),
                file_path: "f".into(),
                first_timestamp_ms: Some(first.timestamp_millis()),
                last_timestamp_ms: Some(last.timestamp_millis()),
                message_count: 1,
                duration_ms: 1000,
                model: Some("gpt-5".into()),
                extras: Some(format!(r#"{{"premium_requests":{premium}}}"#)),
                present_on_disk: true,
                archived_at: None,
                cost_usd: 0.0,
            }
        };
        let sessions = vec![
            make(prev_month, this_month, 50), // started last month, resumed today -> excluded
            make(this_month, this_month, 7),  // started this month -> included
        ];
        assert_eq!(
            sum_premium_requests_since(&sessions, month_start.timestamp_millis()),
            7
        );
    }

    #[test]
    fn card_worker_skips_sync_while_provider_reparse_is_pending() {
        let state = tempdir().unwrap();
        let db_path = state.path().join("index.db");
        let _store = scriber::index::IndexStore::open_at(&db_path).unwrap();
        let db = rusqlite::Connection::open(&db_path).unwrap();

        // Cold provider (no `last_sync:copilot` yet): must NOT skip sync.
        assert!(!index_reparse_pending(
            Some(state.path()),
            &[Provider::Copilot]
        ));

        // Already-populated provider missing `provider_telemetry_revision:copilot`: skips card sync.
        db.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('last_sync:copilot', '1700000000')",
            [],
        )
        .unwrap();
        assert!(index_reparse_pending(
            Some(state.path()),
            &[Provider::Copilot]
        ));
        // Claude is exempt from `PROVIDER_TELEMETRY_REVISION`.
        assert!(!index_reparse_pending(
            Some(state.path()),
            &[Provider::Claude]
        ));

        // Once stamped at current revision, card workers sync normally again.
        db.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('provider_telemetry_revision:copilot', ?1)",
            [SCRIBER_PROVIDER_TELEMETRY_REVISION.to_string()],
        )
        .unwrap();
        assert!(!index_reparse_pending(
            Some(state.path()),
            &[Provider::Copilot]
        ));

        // Scriber 0.25's `PROVIDER_COST_REVISION` also gates OpenCode, Kilo, and Continue
        // card workers even after telemetry revision is already stamped.
        for provider in [Provider::OpenCode, Provider::Kilo, Provider::Continue] {
            let id = provider.id();
            assert!(!index_reparse_pending(Some(state.path()), &[provider]));
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, '1700000000')",
                [format!("last_sync:{id}")],
            )
            .unwrap();
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
                [
                    format!("provider_telemetry_revision:{id}"),
                    SCRIBER_PROVIDER_TELEMETRY_REVISION.to_string(),
                ],
            )
            .unwrap();
            assert!(index_reparse_pending(Some(state.path()), &[provider]));
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
                [
                    format!("provider_cost_revision:{id}"),
                    SCRIBER_PROVIDER_COST_REVISION.to_string(),
                ],
            )
            .unwrap();
            assert!(!index_reparse_pending(Some(state.path()), &[provider]));
        }
    }

    fn write_opencode_fixture(xdg_data_home: &Path, session_id: &str, at: DateTime<Utc>) {
        let storage = xdg_data_home.join("opencode").join("storage");
        let session_dir = storage.join("session").join("proj-demo");
        let msg_dir = storage.join("message").join(session_id);
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::create_dir_all(&msg_dir).unwrap();
        let ms = at.timestamp_millis();
        std::fs::write(
            session_dir.join(format!("{session_id}.json")),
            format!(
                r#"{{"id":"{session_id}","directory":"/work/demo","time":{{"created":{ms},"updated":{ms}}}}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            msg_dir.join("m1.json"),
            format!(
                concat!(
                    r#"{{"id":"m1","role":"assistant","providerID":"zai","#,
                    r#""modelID":"glm-5","cost":0,"#,
                    r#""tokens":{{"input":100000,"output":50000}},"#,
                    r#""time":{{"created":{ms}}}}}"#,
                ),
                ms = ms
            ),
        )
        .unwrap();
    }

    #[test]
    fn real_opencode_sync_satisfies_reparse_guard_and_allow_reparse_unblocks_card() {
        let state = tempdir().unwrap();
        let xdg = tempdir().unwrap();
        let now = Utc::now();
        write_opencode_fixture(xdg.path(), "ses-oc-1", now);

        with_scriber_env(Some(state.path()), None, || {
            let prev_xdg = std::env::var_os("XDG_DATA_HOME");
            struct RestoreXdg(Option<std::ffi::OsString>);
            impl Drop for RestoreXdg {
                fn drop(&mut self) {
                    unsafe {
                        match &self.0 {
                            Some(v) => std::env::set_var("XDG_DATA_HOME", v),
                            None => std::env::remove_var("XDG_DATA_HOME"),
                        }
                    }
                }
            }
            let _restore = RestoreXdg(prev_xdg);
            unsafe {
                std::env::set_var("XDG_DATA_HOME", xdg.path());
            }

            // Contract test: a real Scriber 0.25 sync of a newly-priced
            // OpenCode cloud namespace (`zai/glm-5`, `cost: 0`) must derive
            // non-zero API-rate cost and stamp exact revision values matching
            // Burnrate's constants (catching future Scriber bumps in either
            // direction).
            let initial = collect_single_provider_at(
                Some(state.path().to_path_buf()),
                ProviderKind::OpenCode,
                false,
            )
            .unwrap()
            .expect("initial opencode usage");
            assert!(
                initial.month_cost_usd > 0.0,
                "expected Scriber 0.25 to derive non-zero API-rate cost for cost:0 zai/glm-5 session"
            );
            assert!(
                !index_reparse_pending(Some(state.path()), &[Provider::OpenCode]),
                "real Scriber sync must satisfy index_reparse_pending without drift"
            );
            let db = rusqlite::Connection::open(state.path().join("index.db")).unwrap();
            let stamped_telemetry: i64 = db
                .query_row(
                    "SELECT value FROM meta WHERE key = 'provider_telemetry_revision:opencode'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .unwrap()
                .parse()
                .unwrap();
            let stamped_cost: i64 = db
                .query_row(
                    "SELECT value FROM meta WHERE key = 'provider_cost_revision:opencode'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                stamped_telemetry, SCRIBER_PROVIDER_TELEMETRY_REVISION,
                "SCRIBER_PROVIDER_TELEMETRY_REVISION drifted from Scriber"
            );
            assert_eq!(
                stamped_cost, SCRIBER_PROVIDER_COST_REVISION,
                "SCRIBER_PROVIDER_COST_REVISION drifted from Scriber"
            );

            // Simulate an existing 0.23 index where telemetry is stamped, cost
            // revision is still at 2 (< 3), last_sync is stale, and a second session arrived.
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('provider_cost_revision:opencode', '2')",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('last_sync:opencode', '1700000000')",
                [],
            )
            .unwrap();
            drop(db);
            write_opencode_fixture(xdg.path(), "ses-oc-2", now);
            assert!(index_reparse_pending(
                Some(state.path()),
                &[Provider::OpenCode]
            ));

            // With Local Insights ON (`allow_reparse = false`), the short 12 s
            // card worker defers the pending re-parse to the full worker.
            let deferred = collect_single_provider_at(
                Some(state.path().to_path_buf()),
                ProviderKind::OpenCode,
                false,
            )
            .unwrap()
            .expect("deferred opencode usage");
            assert_eq!(deferred.today_sessions, 1);
            assert!(index_reparse_pending(
                Some(state.path()),
                &[Provider::OpenCode]
            ));

            // With Local Insights OFF (`allow_reparse = true`), the card worker
            // completes the pending re-parse itself so the card never freezes.
            let refreshed = collect_single_provider_at(
                Some(state.path().to_path_buf()),
                ProviderKind::OpenCode,
                true,
            )
            .unwrap()
            .expect("refreshed opencode usage");
            assert_eq!(refreshed.today_sessions, 2);
            assert!(
                refreshed.month_cost_usd > initial.month_cost_usd * 1.5,
                "expected both sessions to be reflected after allow_reparse sync"
            );
            assert!(!index_reparse_pending(
                Some(state.path()),
                &[Provider::OpenCode]
            ));
        });
    }

    #[test]
    fn friendly_index_error_rewrites_newer_schema_errors_for_burnrate_users() {
        let raw = "index database schema v16 is newer than this scriber binary (v15); upgrade scriber before reading or writing this index";
        assert_eq!(
            friendly_index_error(raw).as_deref(),
            Some(
                "Update Burnrate to read the newer Scriber index (schema v16; this build supports up to v15)."
            )
        );
        assert_eq!(friendly_index_error("database is locked"), None);
    }

    #[cfg(unix)]
    #[test]
    fn process_group_kill_guard_terminates_child_process_group_on_drop() {
        use std::os::unix::process::CommandExt;

        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        let guard = ProcessGroupKillGuard::new(Some(pid)).expect("guard armed");
        drop(guard);

        let status = child.wait().expect("reap killed child");
        assert!(
            !status.success(),
            "child process group should have been killed by ProcessGroupKillGuard drop"
        );
    }
}
