//! Local Unix-domain-socket IPC bridge between the running Burnrate GUI app and
//! headless `burnrate` CLI / `burnrate mcp` invocations.
//!
//! Security & concurrency properties:
//! - Socket lives inside `<config_dir>/burnrate.sock` with mode `0600`.
//! - Both server AND client verify `peer_cred().uid() == self_euid()` before
//!   exchanging any request or response payloads.
//! - Dangling symlinks are safely replaced (via `symlink_metadata`); active
//!   sockets owned by another live GUI instance are never clobbered.
//! - `Drop` verifies the socket's `(dev, ino)` matches the listener we bound
//!   before unlinking.
//! - Direct fallback only triggers when the GUI socket is unavailable *before*
//!   a request is sent—never after a timeout or mid-flight I/O error, preventing
//!   duplicate mutations or double-billed AWS Cost Explorer fetches.

use std::sync::Arc;

use anyhow::Result;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{
    agent_api::{self, AgentRequest},
    state::{AppState, BackendEvent},
};

#[cfg(unix)]
use anyhow::{Context, anyhow};
#[cfg(unix)]
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
const IPC_SOCKET_FILE: &str = "burnrate.sock";
#[cfg(unix)]
const MAX_IPC_LINE_BYTES: usize = 1024 * 1024;
#[cfg(unix)]
const MAX_IPC_REPLY_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(unix)]
const MAX_CONCURRENT_IPC_CLIENTS: usize = 16;
#[cfg(unix)]
const IPC_CONNECT_TIMEOUT: Duration = Duration::from_millis(200);
#[cfg(unix)]
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(45);
#[cfg(unix)]
const IPC_UPDATE_TIMEOUT: Duration = Duration::from_secs(360);
#[cfg(unix)]
const IPC_INSIGHTS_SYNC_TIMEOUT: Duration = Duration::from_secs(1_200);

#[cfg(unix)]
fn ipc_read_timeout(request: &AgentRequest) -> Duration {
    match request {
        AgentRequest::UpdateInstall(_) => IPC_UPDATE_TIMEOUT,
        AgentRequest::Insights(Some(params)) if params.sync => IPC_INSIGHTS_SYNC_TIMEOUT,
        _ => IPC_IO_TIMEOUT,
    }
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
struct IpcReply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Distinguishes safe pre-send unavailability (fall back to direct SQLite) from
/// post-connect failures or application errors (MUST NOT re-execute).
#[cfg(unix)]
#[derive(Debug)]
pub(crate) enum IpcCallError {
    Unavailable,
    PostConnect(anyhow::Error),
    Application(anyhow::Error),
}

#[cfg(unix)]
pub(crate) fn socket_path() -> Result<PathBuf> {
    Ok(crate::config::config_dir()?.join(IPC_SOCKET_FILE))
}

#[cfg(unix)]
fn current_euid() -> Result<u32> {
    let (a, _b) = std::os::unix::net::UnixStream::pair()
        .context("failed to query current process UID via socketpair")?;
    a.set_nonblocking(true)?;
    let tokio_stream = tokio::net::UnixStream::from_std(a)?;
    Ok(tokio_stream
        .peer_cred()
        .context("failed to read local peer_cred")?
        .uid())
}

/// Handle owning the running IPC server task and socket file lifecycle.
pub(crate) struct IpcServerHandle {
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(unix)]
    bound_dev_ino: (u64, u64),
    #[cfg(unix)]
    abort_handle: tokio::task::AbortHandle,
}

#[cfg(unix)]
impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        self.abort_handle.abort();
        if let Ok(meta) = std::fs::symlink_metadata(&self.socket_path)
            && (meta.dev(), meta.ino()) == self.bound_dev_ino
        {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }
}

/// Start the local IPC listener on `<config_dir>/burnrate.sock` inside `runtime`.
/// Returns `Ok(None)` if another live Burnrate GUI instance already owns the socket.
#[cfg(unix)]
pub(crate) fn start_server(
    runtime: &tokio::runtime::Runtime,
    state: Arc<AppState>,
    event_tx: mpsc::UnboundedSender<BackendEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> Result<Option<IpcServerHandle>> {
    let path = socket_path()?;
    start_server_at(runtime, path, state, event_tx, wake_ui)
}

#[cfg(not(unix))]
pub(crate) fn start_server(
    _runtime: &tokio::runtime::Runtime,
    _state: Arc<AppState>,
    _event_tx: mpsc::UnboundedSender<BackendEvent>,
    _wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> Result<Option<IpcServerHandle>> {
    Ok(None)
}

#[cfg(unix)]
pub(crate) fn start_server_at(
    runtime: &tokio::runtime::Runtime,
    path: PathBuf,
    state: Arc<AppState>,
    event_tx: mpsc::UnboundedSender<BackendEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> Result<Option<IpcServerHandle>> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

    if let Some(parent) = path.parent() {
        crate::config::create_private_dir(parent)?;
    }

    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_socket() && std::os::unix::net::UnixStream::connect(&path).is_ok() {
            // Another live Burnrate GUI instance already owns this socket.
            return Ok(None);
        }
        // Stale socket or dangling symlink — remove before binding.
        if meta.file_type().is_socket() || meta.file_type().is_symlink() {
            let _ = std::fs::remove_file(&path);
        } else {
            anyhow::bail!("refusing to replace non-socket path at {}", path.display());
        }
    }

    let std_listener = std::os::unix::net::UnixListener::bind(&path)
        .with_context(|| format!("failed to bind IPC socket {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to harden IPC socket {}", path.display()))?;
    let meta = std::fs::symlink_metadata(&path)
        .with_context(|| format!("failed to stat IPC socket {}", path.display()))?;
    let owner_uid = meta.uid();
    let bound_dev_ino = (meta.dev(), meta.ino());
    std_listener
        .set_nonblocking(true)
        .context("failed to set IPC socket non-blocking")?;

    let _guard = runtime.enter();
    let listener = tokio::net::UnixListener::from_std(std_listener)
        .context("failed to register IPC listener with Tokio")?;
    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_IPC_CLIENTS));

    let task = runtime.spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(err) => {
                    eprintln!("Burnrate IPC accept error (retrying): {err}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let Ok(permit) = Arc::clone(&semaphore).acquire_owned().await else {
                break;
            };
            let state = Arc::clone(&state);
            let event_tx = event_tx.clone();
            let wake_ui = Arc::clone(&wake_ui);
            tokio::spawn(async move {
                let _permit = permit;
                if let Err(err) =
                    handle_connection(stream, owner_uid, state, event_tx, wake_ui).await
                {
                    eprintln!("Burnrate IPC client error: {err:#}");
                }
            });
        }
    });

    Ok(Some(IpcServerHandle {
        socket_path: path,
        bound_dev_ino,
        abort_handle: task.abort_handle(),
    }))
}

#[cfg(unix)]
async fn handle_connection(
    mut stream: tokio::net::UnixStream,
    owner_uid: u32,
    state: Arc<AppState>,
    event_tx: mpsc::UnboundedSender<BackendEvent>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,
) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let cred = stream
        .peer_cred()
        .context("failed to verify IPC peer credentials")?;
    if cred.uid() != owner_uid {
        let reply = IpcReply {
            ok: false,
            result: None,
            error: Some("unauthorized IPC peer UID".to_string()),
        };
        let mut payload = serde_json::to_vec(&reply)?;
        payload.push(b'\n');
        let _ = stream.write_all(&payload).await;
        return Ok(());
    }

    let (reader, mut writer) = stream.split();
    let mut limited = BufReader::new(reader.take((MAX_IPC_LINE_BYTES + 1) as u64));
    let mut line = String::new();
    let n = tokio::time::timeout(IPC_IO_TIMEOUT, limited.read_line(&mut line))
        .await
        .context("timed out reading IPC request")??;
    if n == 0 {
        return Ok(());
    }
    if line.len() > MAX_IPC_LINE_BYTES {
        let reply = IpcReply {
            ok: false,
            result: None,
            error: Some("IPC request exceeds maximum allowed size".to_string()),
        };
        let mut payload = serde_json::to_vec(&reply)?;
        payload.push(b'\n');
        let _ = writer.write_all(&payload).await;
        return Ok(());
    }

    #[cfg(feature = "updater")]
    let mut pending_relaunch = None;
    let reply = match serde_json::from_str::<AgentRequest>(line.trim()) {
        Ok(request) => match agent_api::execute_with_effects(&state, request, "live-gui").await {
            Ok(outcome) => {
                if let Some(dashboard) = outcome.sync_dashboard {
                    let _ = event_tx.send(BackendEvent::ExternalStateSync(dashboard));
                    wake_ui();
                }
                #[cfg(feature = "updater")]
                {
                    pending_relaunch = outcome.relaunch;
                }
                IpcReply {
                    ok: true,
                    result: Some(outcome.value),
                    error: None,
                }
            }
            Err(err) => IpcReply {
                ok: false,
                result: None,
                error: Some(format!("{err:#}")),
            },
        },
        Err(err) => IpcReply {
            ok: false,
            result: None,
            error: Some(format!("invalid IPC request: {err}")),
        },
    };

    let mut payload = serde_json::to_vec(&reply)?;
    payload.push(b'\n');
    tokio::time::timeout(IPC_IO_TIMEOUT, writer.write_all(&payload))
        .await
        .context("timed out writing IPC response")??;
    writer.flush().await?;

    // Trigger GUI relaunch only AFTER flushing the JSON reply so the CLI client
    // always receives its response cleanly before the old GUI process exits.
    #[cfg(feature = "updater")]
    if let Some(prepared) = pending_relaunch {
        let _ = event_tx.send(BackendEvent::UpdateReadyToReload(prepared));
        wake_ui();
    }
    Ok(())
}

/// Dispatch an `AgentRequest` through the running Burnrate GUI over local IPC when
/// available, or fall back to direct in-process SQLite ONLY when no live GUI is
/// listening on the socket (never re-executing after a post-connect timeout/error).
pub(crate) async fn dispatch_request(request: AgentRequest) -> Result<Value> {
    #[cfg(unix)]
    if let Ok(path) = socket_path()
        && std::fs::symlink_metadata(&path).is_ok()
    {
        match try_call_ipc_at(&path, &request).await {
            Ok(value) => return Ok(value),
            Err(IpcCallError::Unavailable) => {
                // Socket missing or connection refused — safe to fall back directly.
            }
            Err(IpcCallError::Application(err)) => return Err(err),
            Err(IpcCallError::PostConnect(err)) => {
                // Request was already delivered to the running GUI; do NOT re-execute
                // locally to avoid duplicate mutations or double-billed AWS calls.
                return Err(err.context("Burnrate GUI IPC failed after request delivery"));
            }
        }
    }

    let state = AppState::open_direct()?;
    let outcome = agent_api::execute_with_effects(&state, request, "direct").await?;
    #[cfg(feature = "updater")]
    if let Some(prepared) = outcome.relaunch {
        crate::updater::spawn_relauncher(&prepared, false)?;
    }
    Ok(outcome.value)
}

#[cfg(unix)]
pub(crate) async fn try_call_ipc_at(
    path: &Path,
    request: &AgentRequest,
) -> std::result::Result<Value, IpcCallError> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let stream = match tokio::time::timeout(
        IPC_CONNECT_TIMEOUT,
        tokio::net::UnixStream::connect(path),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(_)) | Err(_) => return Err(IpcCallError::Unavailable),
    };

    // Verify peer UID before sending any request (which may carry credentials).
    let my_uid = current_euid().map_err(IpcCallError::PostConnect)?;
    let peer_uid = stream
        .peer_cred()
        .context("failed to verify Burnrate GUI peer UID")
        .map_err(IpcCallError::PostConnect)?
        .uid();
    if peer_uid != my_uid {
        return Err(IpcCallError::PostConnect(anyhow!(
            "refusing to send IPC request to socket owned by UID {peer_uid} (expected {my_uid})"
        )));
    }

    let mut payload = serde_json::to_vec(request)
        .context("serialize IPC request")
        .map_err(IpcCallError::PostConnect)?;
    payload.push(b'\n');

    let (reader, mut writer) = stream.into_split();
    tokio::time::timeout(IPC_IO_TIMEOUT, writer.write_all(&payload))
        .await
        .map_err(|_| IpcCallError::PostConnect(anyhow!("IPC write timed out")))?
        .map_err(|err| IpcCallError::PostConnect(anyhow!("IPC write failed: {err}")))?;
    writer
        .flush()
        .await
        .map_err(|err| IpcCallError::PostConnect(anyhow!("IPC flush failed: {err}")))?;

    let mut line = String::new();
    let mut buf_reader = BufReader::new(reader.take(MAX_IPC_REPLY_BYTES));
    tokio::time::timeout(ipc_read_timeout(request), buf_reader.read_line(&mut line))
        .await
        .map_err(|_| IpcCallError::PostConnect(anyhow!("IPC response timed out")))?
        .map_err(|err| IpcCallError::PostConnect(anyhow!("IPC read failed: {err}")))?;

    if line.trim().is_empty() {
        return Err(IpcCallError::PostConnect(anyhow!("empty IPC reply")));
    }

    let reply: IpcReply = serde_json::from_str(line.trim())
        .map_err(|err| IpcCallError::PostConnect(anyhow!("malformed IPC reply: {err}")))?;
    if reply.ok {
        Ok(reply.result.unwrap_or(Value::Null))
    } else {
        Err(IpcCallError::Application(anyhow!(
            "{}",
            reply
                .error
                .unwrap_or_else(|| "unknown IPC error".to_string())
        )))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tempfile::tempdir;

    use super::*;
    use crate::{
        agent_api::{AccountAddParams, StatusParams, StatusResponse},
        models::{AccountNotificationConfig, ProviderKind, RefreshPolicy, SecretStorageMode},
        storage::ConfigStore,
    };

    #[test]
    fn ipc_round_trip_mutates_live_state_and_notifies_gui() {
        let dir = tempdir().unwrap();
        let store = Arc::new(
            ConfigStore::open_at(
                dir.path().join("burnrate.sqlite"),
                dir.path().join("accounts.json"),
            )
            .unwrap(),
        );
        let state = AppState::from_store_for_tests(store).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_clone = Arc::clone(&wakes);
        let wake_fn: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            wakes_clone.fetch_add(1, Ordering::Relaxed);
        });

        let sock = dir.path().join("burnrate.sock");
        // Pre-seed a dangling symlink to verify start_server_at cleans it safely.
        std::os::unix::fs::symlink(dir.path().join("nonexistent-target"), &sock).unwrap();

        let handle = start_server_at(&runtime, sock.clone(), Arc::clone(&state), tx, wake_fn)
            .unwrap()
            .expect("IPC server should bind after removing dangling symlink");

        // Starting a second server on an active socket returns Ok(None) without clobbering it.
        let (tx2, _rx2) = mpsc::unbounded_channel();
        let second = start_server_at(
            &runtime,
            sock.clone(),
            Arc::clone(&state),
            tx2,
            Arc::new(|| {}),
        )
        .unwrap();
        assert!(second.is_none());

        // Add an account over IPC
        let created = runtime
            .block_on(try_call_ipc_at(
                &sock,
                &AgentRequest::AccountAdd(AccountAddParams {
                    provider: ProviderKind::OpenRouter,
                    label: "IPC Test".to_string(),
                    enabled: true,
                    endpoint_override: None,
                    secret_storage: SecretStorageMode::Plaintext,
                    secret: None,
                    aws_profile: None,
                    aws_region: None,
                    aws_categories: Vec::new(),
                    copy_aws_categories_from: None,
                    monthly_budget_usd: None,
                    copilot_plan: None,
                    copilot_custom_limit: None,
                    refresh_policy: RefreshPolicy::Inherit,
                    notifications: AccountNotificationConfig::default(),
                }),
            ))
            .unwrap();
        assert_eq!(created["label"], "IPC Test");
        assert!(wakes.load(Ordering::Relaxed) >= 1);
        assert!(matches!(
            rx.try_recv().unwrap(),
            BackendEvent::ExternalStateSync(_)
        ));

        // Read cached status over IPC and verify source == "live-gui"
        let status_val = runtime
            .block_on(try_call_ipc_at(
                &sock,
                &AgentRequest::Status(StatusParams {
                    cached: true,
                    provider: None,
                }),
            ))
            .unwrap();
        let status: StatusResponse = serde_json::from_value(status_val).unwrap();
        assert_eq!(status.source, "live-gui");
        assert_eq!(status.accounts.len(), 1);
        assert_eq!(status.accounts[0].account.label, "IPC Test");

        // Drop handle and confirm socket file is cleaned up cleanly.
        drop(handle);
        assert!(std::fs::symlink_metadata(&sock).is_err());
    }

    #[test]
    fn ipc_read_timeout_uses_extended_timeout_only_for_syncing_insights() {
        use crate::agent_api::{InsightsParams, UpdateInstallParams};

        assert_eq!(
            ipc_read_timeout(&AgentRequest::Insights(None)),
            IPC_IO_TIMEOUT
        );
        assert_eq!(
            ipc_read_timeout(&AgentRequest::Insights(Some(InsightsParams {
                hosts: vec!["hal9000".into()],
                sync: false,
            }))),
            IPC_IO_TIMEOUT
        );
        assert_eq!(
            ipc_read_timeout(&AgentRequest::Insights(Some(InsightsParams {
                hosts: Vec::new(),
                sync: true,
            }))),
            IPC_INSIGHTS_SYNC_TIMEOUT
        );
        assert_eq!(
            ipc_read_timeout(&AgentRequest::UpdateInstall(UpdateInstallParams {
                channel: None,
                relaunch: false,
            })),
            IPC_UPDATE_TIMEOUT
        );
    }
}
