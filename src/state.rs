//! Core application state & async controller (completely decoupled from GUI).
//!
//! Manages the SQLite `ConfigStore`, in-memory `AppConfig`, `ProviderClient`,
//! `LoginManager`, and `scriber` insights cache. Can be driven both from the
//! egui UI (via channels) and headlessly from `burnrate debug`.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use chrono::Utc;
use tokio::sync::mpsc;

use crate::{
    config::{self, AppConfig},
    insights, key_store,
    models::{
        AccountConfig, AccountInput, AccountNotificationConfig, AccountView, AppSettings,
        AwsApiUsageStats, DashboardState, LocalUsageReport, LoginComplete, LoginFailed,
        LoginMethod, LoginProgress, ProviderKind, RefreshPolicy, SecretStorageMode, UsageSnapshot,
    },
    notifications::{self, NotificationEvaluator},
    providers::{
        self, FetchMode, ProviderClient,
        login::{self, LoginManager, LoginOutcome},
    },
    storage::{self, ConfigStore},
    tray,
};

/// Aborts the wrapped task when dropped without being awaited, so a cancelled
/// refresh (an HTTP or IPC timeout, or shutdown) never leaves provider fetches
/// and their child processes running in the background.
struct AbortOnDrop<T>(Option<tokio::task::JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    async fn join(mut self) -> std::result::Result<T, tokio::task::JoinError> {
        match self.0.take() {
            Some(handle) => handle.await,
            None => unreachable!("AbortOnDrop is only joined once"),
        }
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = &self.0 {
            handle.abort();
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum BackendEvent {
    DashboardUpdated(DashboardState),
    ExternalStateSync(DashboardState),
    /// Reverse-DNS (Tailscale MagicDNS) name for the running web view's URL.
    WebDisplayUrlResolved {
        addr: std::net::SocketAddr,
        url: String,
    },
    AccountsMutated(Vec<AccountView>),
    AccountSnapshotUpdated {
        snapshot: UsageSnapshot,
        aws_api_usage: AwsApiUsageStats,
    },
    LocalUsageUpdated {
        report: LocalUsageReport,
        clear_busy: bool,
    },
    RemoteSyncFinished {
        updated: bool,
    },
    LoginStarted {
        view: AccountView,
        provider: ProviderKind,
        method: LoginMethod,
        activate_app: bool,
    },
    LoginProgress(LoginProgress),
    LoginComplete(LoginComplete),
    LoginFailed(LoginFailed),
    SingleAccountError {
        account_id: String,
        error: String,
    },
    TestNotificationResult(Result<(), String>),
    #[cfg(feature = "updater")]
    UpdateChecked {
        seq: u64,
        manual: bool,
        result: Result<Option<crate::models::UpdateInfo>, String>,
    },
    #[cfg(feature = "updater")]
    UpdateProgress(crate::updater::UpdatePhase),
    #[cfg(feature = "updater")]
    UpdateReadyToReload(crate::updater::PreparedRelaunch),
    #[cfg(feature = "updater")]
    UpdateInstallFailed {
        channel: crate::models::UpdateChannel,
        release_id: String,
        error: String,
    },
    StatusError(String),
}

const MIN_REMOTE_SYNC_INTERVAL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default)]
struct RemoteHostSyncRecord {
    ssh_target: String,
    error: Option<String>,
    warnings: Vec<String>,
    consecutive_failures: u32,
    next_retry_at: Option<Instant>,
}

#[derive(Debug, Default)]
struct RemoteSyncState {
    last_attempt: Option<Instant>,
    config_error: Option<String>,
    hosts: HashMap<String, RemoteHostSyncRecord>,
}

fn remote_failure_backoff(consecutive_failures: u32) -> Duration {
    match consecutive_failures {
        0 => Duration::ZERO,
        1 => Duration::from_secs(5 * 60),
        2 => Duration::from_secs(15 * 60),
        3 => Duration::from_secs(30 * 60),
        _ => Duration::from_secs(60 * 60),
    }
}

pub(crate) struct AppState {
    config_store: Arc<ConfigStore>,
    config: Mutex<AppConfig>,
    last_data_version: AtomicI64,
    provider_client: ProviderClient,
    login_manager: LoginManager,
    local_usage: Mutex<Option<LocalUsageReport>>,
    remote_sync_in_flight: AtomicBool,
    remote_sync_state: Mutex<RemoteSyncState>,
    notifier: Mutex<NotificationEvaluator>,
    notifications_dispatch_enabled: AtomicBool,
}

impl AppState {
    pub(crate) fn load() -> Result<Arc<Self>> {
        let config_store = Arc::new(ConfigStore::open()?);
        // Run filesystem/CLI auto-detection BEFORE acquiring SQLite's IMMEDIATE write lock.
        let detected = providers::detect_accounts();
        let (config, _) = config_store.update_config_if_changed_atomic(|config| {
            let detected_changed = config.merge_detected(detected);
            if !config_store.created_database() {
                gc_orphaned_cli_dirs(config);
            }
            Ok(detected_changed)
        })?;
        let data_version = config_store.data_version().unwrap_or(0);

        Ok(Arc::new(Self {
            config_store,
            config: Mutex::new(config),
            last_data_version: AtomicI64::new(data_version),
            provider_client: ProviderClient::new(),
            login_manager: LoginManager::new(),
            local_usage: Mutex::new(None),
            remote_sync_in_flight: AtomicBool::new(false),
            remote_sync_state: Mutex::new(RemoteSyncState::default()),
            notifier: Mutex::new(NotificationEvaluator::new()),
            notifications_dispatch_enabled: AtomicBool::new(false),
        }))
    }

    /// Lightweight headless open for CLI/MCP fallback commands: opens SQLite and loads
    /// persisted state without running provider auto-detection, orphan GC, or write locks.
    pub(crate) fn open_direct() -> Result<Arc<Self>> {
        let config_store = Arc::new(ConfigStore::open()?);
        let config = config_store.load_config()?;
        let data_version = config_store.data_version().unwrap_or(0);

        Ok(Arc::new(Self {
            config_store,
            config: Mutex::new(config),
            last_data_version: AtomicI64::new(data_version),
            provider_client: ProviderClient::new(),
            login_manager: LoginManager::new(),
            local_usage: Mutex::new(None),
            remote_sync_in_flight: AtomicBool::new(false),
            remote_sync_state: Mutex::new(RemoteSyncState::default()),
            notifier: Mutex::new(NotificationEvaluator::new()),
            notifications_dispatch_enabled: AtomicBool::new(false),
        }))
    }

    /// Construct an `AppState` backed by an existing `ConfigStore` (used by tests).
    #[cfg(test)]
    pub(crate) fn from_store_for_tests(config_store: Arc<ConfigStore>) -> Result<Arc<Self>> {
        let config = config_store.load_config()?;
        let data_version = config_store.data_version().unwrap_or(0);
        Ok(Arc::new(Self {
            config_store,
            config: Mutex::new(config),
            last_data_version: AtomicI64::new(data_version),
            provider_client: ProviderClient::new(),
            login_manager: LoginManager::new(),
            local_usage: Mutex::new(None),
            remote_sync_in_flight: AtomicBool::new(false),
            remote_sync_state: Mutex::new(RemoteSyncState::default()),
            notifier: Mutex::new(NotificationEvaluator::new()),
            notifications_dispatch_enabled: AtomicBool::new(false),
        }))
    }

    /// While holding `self.config`, check `PRAGMA data_version` and reload from SQLite
    /// if another process committed changes. Holding `self.config` first preserves the
    /// global lock order (`self.config` -> `config_store.conn`) and prevents stale overwrites.
    fn sync_if_external_changed_locked(&self, current: &mut AppConfig) {
        let Ok(version) = self.config_store.data_version() else {
            return;
        };
        if version != self.last_data_version.load(Ordering::Relaxed)
            && let Ok(fresh) = self.config_store.load_config()
        {
            *current = fresh;
            self.last_data_version.store(version, Ordering::Relaxed);
        }
    }

    /// Returns `true` when Burnrate created a brand-new SQLite database on this launch.
    pub(crate) fn is_first_run(&self) -> bool {
        self.config_store.created_database()
    }

    /// Enables live desktop notification dispatch (called only by the GUI shell,
    /// keeping `burnrate debug` and tests completely silent).
    pub(crate) fn enable_desktop_notifications(&self) {
        self.notifications_dispatch_enabled
            .store(true, Ordering::Relaxed);
    }

    pub(crate) fn list_accounts(&self) -> Vec<AccountView> {
        let mut guard = self.config.lock().expect("config lock");
        self.sync_if_external_changed_locked(&mut guard);
        guard.views()
    }

    pub(crate) fn account_config(&self, id: &str) -> Option<AccountConfig> {
        let mut guard = self.config.lock().expect("config lock");
        self.sync_if_external_changed_locked(&mut guard);
        guard.accounts.iter().find(|a| a.id == id).cloned()
    }

    pub(crate) fn settings(&self) -> AppSettings {
        let mut guard = self.config.lock().expect("config lock");
        self.sync_if_external_changed_locked(&mut guard);
        guard.settings.clone()
    }

    pub(crate) fn cached_snapshot(&self, account_id: &str) -> Option<UsageSnapshot> {
        let settings = self.settings();
        self.config_store
            .load_cached_snapshot(account_id)
            .ok()
            .flatten()
            .map(|persisted| providers::apply_thresholds(persisted.snapshot, &settings))
    }

    /// Read persisted cached snapshots for all enabled accounts without hitting
    /// network APIs or mutating notification deduplication state.
    pub(crate) fn cached_dashboard(&self) -> DashboardState {
        let (accounts, enabled, settings) = {
            let mut guard = self.config.lock().expect("config lock");
            self.sync_if_external_changed_locked(&mut guard);
            (
                guard.views(),
                guard.enabled_accounts_ordered(),
                guard.settings.clone(),
            )
        };
        let mut snapshots = Vec::new();
        for account in &enabled {
            if let Ok(Some(persisted)) = self.config_store.load_cached_snapshot(&account.id) {
                snapshots.push(providers::apply_thresholds(persisted.snapshot, &settings));
            }
        }
        let tray_summary = tray::summarize_with_display(&snapshots, settings.menubar_display);
        DashboardState {
            accounts,
            snapshots,
            tray_summary,
            settings,
            aws_api_usage: self.aws_api_usage(),
        }
    }

    pub(crate) fn aws_api_usage(&self) -> AwsApiUsageStats {
        let cap = self.settings().aws_monthly_request_cap;
        let month = storage::current_month_key();
        self.config_store
            .aws_api_usage_for_month(&month, cap)
            .unwrap_or(AwsApiUsageStats {
                month_key: month,
                requests_used: 0,
                monthly_cap: cap,
            })
    }

    pub(crate) fn save_settings(&self, settings: AppSettings) -> Result<AppSettings> {
        self.update_config(|config| {
            config.settings = settings;
            Ok(config.settings.clone())
        })
    }

    /// Persist only the menu-bar popover layout so a concurrent settings edit
    /// from the CLI/IPC is never overwritten by a stale in-memory copy.
    pub(crate) fn set_compact_hud(&self, compact: bool) -> Result<AppSettings> {
        self.update_config(|config| {
            config.settings.compact_hud = compact;
            Ok(config.settings.clone())
        })
    }

    fn update_config<R>(&self, update: impl FnOnce(&mut AppConfig) -> Result<R>) -> Result<R> {
        let mut current = self.config.lock().expect("config lock");
        let (next, result) = self.config_store.update_config_atomic(update)?;
        *current = next;
        if let Ok(ver) = self.config_store.data_version() {
            self.last_data_version.store(ver, Ordering::Relaxed);
        }
        Ok(result)
    }

    fn update_config_if_changed(
        &self,
        update: impl FnOnce(&mut AppConfig) -> Result<bool>,
    ) -> Result<()> {
        let mut current = self.config.lock().expect("config lock");
        let (next, changed) = self.config_store.update_config_if_changed_atomic(update)?;
        if changed {
            *current = next;
            if let Ok(ver) = self.config_store.data_version() {
                self.last_data_version.store(ver, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    pub(crate) fn save_account(&self, mut input: AccountInput) -> Result<Vec<AccountView>> {
        if input.provider == ProviderKind::Nous
            && input
                .secret
                .as_deref()
                .is_some_and(|secret| !secret.trim().is_empty())
        {
            return Err(anyhow!(
                "Nous credentials are managed by Hermes; manual secrets are not supported."
            ));
        }

        // Hermes owns one credential. Preserve the singleton guard under the
        // transaction even if another process added Nous while the picker was open.
        if input.provider == ProviderKind::Nous && input.id.is_none() {
            return self.update_config(|config| {
                config.upsert_manual(input);
                Ok(config.views())
            });
        }

        // Resolve the target and perform keyring I/O before taking the SQLite write lock.
        let previous = input.id.as_deref().and_then(|id| self.account_config(id));
        if input.id.is_none() {
            input.id = Some(format!(
                "{}-{}",
                input.provider.as_str(),
                uuid::Uuid::new_v4().simple()
            ));
        }

        let mut staged = previous.clone().unwrap_or_else(|| {
            let now = Utc::now();
            AccountConfig {
                id: input.id.clone().expect("id assigned above"),
                provider: input.provider,
                label: input.label.clone(),
                enabled: input.enabled,
                auto_detected: false,
                credential_path: None,
                endpoint_override: input.endpoint_override.clone(),
                secret_storage: input.secret_storage,
                keyring_account: None,
                plaintext_secret: None,
                email: None,
                config_dir: None,
                aws_profile: input.aws_profile.clone(),
                aws_region: input.aws_region.clone(),
                aws_monthly_budget_usd: input.aws_monthly_budget_usd,
                aws_categories: input.aws_categories.clone(),
                copilot_plan: input.copilot_plan,
                copilot_custom_limit: input.copilot_custom_limit,
                refresh_policy: input.refresh_policy,
                monthly_budget_usd: input.monthly_budget_usd,
                notifications: input.notifications.clone(),
                order_index: None,
                created_at: now,
                updated_at: now,
            }
        });
        staged.provider = input.provider;
        staged.secret_storage = input.secret_storage;

        let incoming_secret = input.secret.take().filter(|s| !s.trim().is_empty());
        if !staged.provider.supports_manual_secret() {
            key_store::clear_secret(&mut staged)?;
        } else if let Some(secret) = incoming_secret {
            key_store::set_secret(&mut staged, Some(secret))?;
            key_store::validate_plaintext_mode(&staged)?;
        } else if let Some(ref prev) = previous {
            key_store::migrate_secret(prev, &mut staged)?;
        }

        let final_keyring_account = staged.keyring_account;
        let final_plaintext_secret = staged.plaintext_secret;

        enum PostCacheAction {
            None,
            Delete(String),
            PatchAwsMeta {
                account_id: String,
                label: String,
                new_budget: Option<f64>,
                revision_ms: i64,
            },
        }

        let (views, saved_account, post_cache) = self.update_config(|config| {
            let previous = input.id.as_ref().and_then(|id| {
                config
                    .accounts
                    .iter()
                    .find(|account| &account.id == id)
                    .cloned()
            });
            let account = config.upsert_manual(input.clone());

            let account = config
                .accounts
                .iter_mut()
                .find(|item| item.id == account.id)
                .expect("upserted account exists");

            account.keyring_account = final_keyring_account;
            account.plaintext_secret = final_plaintext_secret;

            let aws_identity_changed = previous.as_ref().is_some_and(|prev| {
                account.provider == ProviderKind::Aws
                    && (prev.aws_profile != account.aws_profile
                        || prev.aws_region != account.aws_region)
            });
            let aws_meta_changed = previous.as_ref().is_some_and(|prev| {
                account.provider == ProviderKind::Aws
                    && (prev.label != account.label
                        || prev.aws_monthly_budget_usd != account.aws_monthly_budget_usd)
            });

            let post_cache = if aws_identity_changed {
                PostCacheAction::Delete(account.id.clone())
            } else if aws_meta_changed {
                PostCacheAction::PatchAwsMeta {
                    account_id: account.id.clone(),
                    label: account.label.clone(),
                    new_budget: account.aws_monthly_budget_usd,
                    revision_ms: account.updated_at.timestamp_millis(),
                }
            } else {
                PostCacheAction::None
            };

            let saved_account = account.clone();
            Ok((config.views(), saved_account, post_cache))
        })?;

        match post_cache {
            PostCacheAction::None => {}
            PostCacheAction::Delete(id) => {
                let _ = self.config_store.delete_cached_snapshot(&id);
            }
            PostCacheAction::PatchAwsMeta {
                account_id,
                label,
                new_budget,
                revision_ms,
            } => {
                if let Ok(Some(mut cached)) = self.config_store.load_cached_snapshot(&account_id) {
                    cached.snapshot.label = label;
                    let valid_budget = new_budget.filter(|b| b.is_finite() && *b > 0.0);
                    // Patch AWS monthly budget in-place at $0.00 API cost so budget
                    // edits reflect immediately without forcing a billable fetch.
                    let mut mtd_info: Option<(usize, f64, String)> = None;
                    let mut has_projected = false;
                    for (idx, bucket) in cached.snapshot.usage_buckets.iter_mut().enumerate() {
                        if bucket.id == "aws-mtd" {
                            bucket.limit = valid_budget;
                            bucket.remaining = valid_budget.map(|b| (b - bucket.used).max(0.0));
                            if valid_budget.is_none() {
                                bucket.status = crate::models::SnapshotStatus::Healthy;
                            }
                            mtd_info = Some((idx, bucket.used, bucket.unit.clone()));
                        } else if bucket.id.eq_ignore_ascii_case("aws-projected") {
                            has_projected = true;
                            bucket.limit = valid_budget;
                            bucket.remaining = valid_budget.map(|b| (b - bucket.used).max(0.0));
                        }
                    }
                    if valid_budget.is_none() {
                        cached
                            .snapshot
                            .usage_buckets
                            .retain(|b| !b.id.eq_ignore_ascii_case("aws-projected"));
                        if matches!(
                            cached.snapshot.status,
                            crate::models::SnapshotStatus::Warning
                                | crate::models::SnapshotStatus::Exhausted
                        ) {
                            cached.snapshot.status = crate::models::SnapshotStatus::Healthy;
                        }
                    } else if !has_projected
                        && cached.snapshot.status != crate::models::SnapshotStatus::Stale
                        && let Some((mtd_idx, mtd_used, mtd_unit)) = mtd_info
                    {
                        use chrono::Datelike;
                        let snap_day = cached.snapshot.fetched_at.date_naive();
                        let now_day = Utc::now().date_naive();
                        if (snap_day.year(), snap_day.month()) == (now_day.year(), now_day.month())
                            && let Some(proj) = providers::aws::synthesize_projected_bucket(
                                mtd_used,
                                &mtd_unit,
                                valid_budget,
                                snap_day,
                            )
                        {
                            cached.snapshot.usage_buckets.insert(mtd_idx + 1, proj);
                        }
                    }
                    let settings = self.settings();
                    if cached.snapshot.status == crate::models::SnapshotStatus::Stale {
                        // Preserve `Stale` on the snapshot while keeping bucket statuses
                        // consistent with the updated budget.
                        providers::apply_bucket_thresholds(
                            &mut cached.snapshot.usage_buckets,
                            &settings,
                        );
                    } else {
                        cached.snapshot = providers::apply_thresholds(cached.snapshot, &settings);
                    }
                    cached.snapshot.quota =
                        providers::primary_quota(&cached.snapshot.usage_buckets);
                    let _ = self.config_store.save_cached_snapshot(
                        &account_id,
                        &cached.snapshot,
                        cached.fetched_at_ms,
                        revision_ms,
                    );
                }
            }
        }

        self.provider_client.invalidate_account(&saved_account);
        Ok(views)
    }

    pub(crate) fn toggle_account(&self, id: &str, enabled: bool) -> Result<Vec<AccountView>> {
        self.update_config(|config| {
            if let Some(account) = config.accounts.iter_mut().find(|a| a.id == id) {
                account.enabled = enabled;
                account.updated_at = Utc::now();
            }
            Ok(config.views())
        })
    }

    pub(crate) fn detect_accounts(&self) -> Result<(Vec<AccountView>, usize)> {
        let detected = providers::detect_accounts();
        let mut added = 0usize;
        self.update_config_if_changed(|config| {
            let prev_len = config.accounts.len();
            let changed = config.merge_detected(detected);
            added = config.accounts.len().saturating_sub(prev_len);
            Ok(changed)
        })?;
        Ok((self.list_accounts(), added))
    }

    pub(crate) fn reorder_accounts(&self, ids: &[String]) -> Result<Vec<AccountView>> {
        self.update_config(|config| {
            config.reorder(ids);
            Ok(config.views())
        })
    }

    pub(crate) async fn remove_account(&self, id: &str) -> Result<Vec<AccountView>> {
        let removed = self.update_config(|config| {
            let removed = config.remove(id);
            Ok((removed, config.views()))
        })?;
        let (removed, views) = removed;
        let _ = self.config_store.delete_cached_snapshot(id);
        if let Some(account) = removed {
            let _ = key_store::remove_secret(&account);
            teardown_managed_cli(&account).await;
        }
        Ok(views)
    }

    pub(crate) async fn logout_account(&self, id: &str) -> Result<Vec<AccountView>> {
        // Ensure account exists before removing; `remove_account` handles managed CLI teardown once.
        let exists = {
            let config = self.config.lock().expect("config lock");
            config.accounts.iter().any(|a| a.id == id)
        };
        if !exists {
            return Err(anyhow!("account no longer exists"));
        }
        self.remove_account(id).await
    }

    pub(crate) async fn snapshots(&self, mode: FetchMode) -> Vec<UsageSnapshot> {
        let (accounts, settings) = {
            let mut guard = self.config.lock().expect("config lock");
            self.sync_if_external_changed_locked(&mut guard);
            (guard.enabled_accounts_ordered(), guard.settings.clone())
        };

        let mut tasks = Vec::with_capacity(accounts.len());
        for (index, account) in accounts.into_iter().enumerate() {
            let provider_client = self.provider_client.clone();
            let store = self.config_store.clone();
            let settings = settings.clone();
            let task_account = account.clone();
            let handle = AbortOnDrop::new(tokio::spawn(async move {
                provider_client
                    .refresh_account(&task_account, &settings, &store, mode)
                    .await
            }));
            tasks.push((index, account, handle));
        }

        let mut snapshots = Vec::with_capacity(tasks.len());
        for (index, account, handle) in tasks {
            match handle.join().await {
                Ok(snapshot) => snapshots.push((index, snapshot)),
                Err(error) => snapshots.push((
                    index,
                    providers::error_snapshot(&account, anyhow!("provider task panicked: {error}")),
                )),
            }
        }
        snapshots.sort_by_key(|(index, _)| *index);
        let snapshots: Vec<UsageSnapshot> = snapshots.into_iter().map(|(_, s)| s).collect();
        self.persist_discovered_emails(&snapshots);
        self.evaluate_and_dispatch_notifications(&snapshots);
        snapshots
    }

    /// Force-refresh a single specific account (including billable AWS Cost Explorer
    /// accounts when the user explicitly clicks Fetch on that card).
    pub(crate) async fn refresh_single_account(&self, account_id: &str) -> Result<UsageSnapshot> {
        let (account, settings) = {
            let mut guard = self.config.lock().expect("config lock");
            self.sync_if_external_changed_locked(&mut guard);
            let account = guard
                .accounts
                .iter()
                .find(|a| a.id == account_id)
                .cloned()
                .ok_or_else(|| anyhow!("account not found"))?;
            (account, guard.settings.clone())
        };

        let snapshot = self
            .provider_client
            .refresh_account(
                &account,
                &settings,
                &self.config_store,
                FetchMode::ForceAccount,
            )
            .await;
        self.persist_discovered_emails(std::slice::from_ref(&snapshot));
        self.evaluate_and_dispatch_notifications(std::slice::from_ref(&snapshot));
        Ok(snapshot)
    }

    fn evaluate_and_dispatch_notifications(&self, snapshots: &[UsageSnapshot]) {
        if !self.notifications_dispatch_enabled.load(Ordering::Relaxed) {
            return;
        }
        let (accounts, settings) = {
            let guard = self.config.lock().expect("config lock");
            (guard.accounts.clone(), guard.settings.clone())
        };
        let alerts = self
            .notifier
            .lock()
            .expect("notifier lock")
            .evaluate(&accounts, snapshots, &settings);
        notifications::dispatch_notifications(alerts);
    }

    pub(crate) async fn dashboard(&self, mode: FetchMode) -> DashboardState {
        let snapshots = self.snapshots(mode).await;
        let accounts = self.list_accounts();
        let settings = self.settings();
        let tray_summary = tray::summarize_with_display(&snapshots, settings.menubar_display);
        let aws_api_usage = self.aws_api_usage();
        DashboardState {
            accounts,
            snapshots,
            tray_summary,
            settings,
            aws_api_usage,
        }
    }

    /// Load immediately available state from SQLite cache without hitting any network APIs,
    /// so the UI renders instantaneously on startup.
    pub(crate) fn initial_cached_dashboard(&self) -> DashboardState {
        let accounts = self.list_accounts();
        let settings = self.settings();
        let (all_accounts, enabled) = {
            let guard = self.config.lock().expect("config lock");
            (guard.accounts.clone(), guard.enabled_accounts_ordered())
        };
        let mut snapshots = Vec::new();
        for account in &enabled {
            if let Ok(Some(persisted)) = self.config_store.load_cached_snapshot(&account.id) {
                snapshots.push(persisted.snapshot);
            }
        }
        // Seed deduplication state from persisted startup snapshots so launching
        // Burnrate never re-spams alerts for already-crossed windows or errors.
        self.notifier
            .lock()
            .expect("notifier lock")
            .seed_from_cached(&all_accounts, &snapshots, &settings);
        let tray_summary = tray::summarize_with_display(&snapshots, settings.menubar_display);
        DashboardState {
            accounts,
            snapshots,
            tray_summary,
            settings,
            aws_api_usage: self.aws_api_usage(),
        }
    }

    fn disabled_insights_report() -> LocalUsageReport {
        LocalUsageReport {
            available: false,
            message: Some("Local insights are disabled in Settings.".to_string()),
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

    fn apply_remote_sync_annotations(&self, report: &mut LocalUsageReport, host_filter: &[String]) {
        if !self.settings().sync_remote_hosts {
            return;
        }
        let state = self
            .remote_sync_state
            .lock()
            .expect("remote_sync_state lock");
        if let Some(ref cfg_err) = state.config_error
            && host_filter.is_empty()
            && report.available
        {
            let suffix = format!("Remote config warning: {cfg_err}");
            match report.message.as_mut() {
                Some(existing) if !existing.contains(&suffix) => {
                    existing.push_str(" · ");
                    existing.push_str(&suffix);
                }
                None => report.message = Some(suffix),
                _ => {}
            }
        }
        for (host, rec) in &state.hosts {
            if !host_filter.is_empty() && !host_filter.iter().any(|h| h.eq_ignore_ascii_case(host))
            {
                continue;
            }
            if let Some(entry) = report
                .hosts
                .iter_mut()
                .find(|h| h.host.eq_ignore_ascii_case(host))
            {
                entry.sync_error = rec.error.clone();
                entry.warnings = rec.warnings.clone();
            } else if rec.error.is_some() || !rec.warnings.is_empty() {
                report.hosts.push(crate::models::LocalHostUsage {
                    host: host.clone(),
                    is_local: false,
                    today_cost_usd: 0.0,
                    today_sessions: 0,
                    week_cost_usd: 0.0,
                    month_cost_usd: 0.0,
                    month_sessions: 0,
                    month_input_tokens: 0,
                    month_output_tokens: 0,
                    month_cache_read_tokens: 0,
                    month_cache_creation_tokens: 0,
                    providers: Vec::new(),
                    last_sync_at: None,
                    ssh_target: Some(rec.ssh_target.clone()),
                    sync_error: rec.error.clone(),
                    warnings: rec.warnings.clone(),
                });
            }
        }
    }

    /// Ensure stale local harnesses are synced without triggering SSH remotes.
    /// Used by headless CLI/MCP/serve callers when the GUI is not running.
    pub(crate) async fn ensure_local_usage_fresh(&self) {
        if !self.settings().local_insights {
            return;
        }
        insights::ensure_local_usage_fresh().await;
    }

    /// Read the current `LocalUsageReport` without triggering local or remote syncs
    /// (opening the index may still complete a one-time Scriber schema migration).
    pub(crate) async fn read_local_usage(&self, hosts: Vec<String>) -> LocalUsageReport {
        if !self.settings().local_insights {
            return Self::disabled_insights_report();
        }
        let mut report = insights::read_local_usage_report(hosts.clone()).await;
        if report.available {
            self.apply_remote_sync_annotations(&mut report, &hosts);
            if hosts.is_empty() {
                *self.local_usage.lock().expect("local_usage lock") = Some(report.clone());
            }
            report
        } else if hosts.is_empty()
            && let Some(mut previous) = self.local_usage.lock().expect("local_usage lock").clone()
        {
            self.apply_remote_sync_annotations(&mut previous, &[]);
            previous
        } else {
            report
        }
    }

    /// Sync local harnesses (`scriber 0.20`) and return an updated `LocalUsageReport`.
    /// Never triggers remote SSH sync; never holds locks across the worker run.
    pub(crate) async fn sync_local_usage(&self, force_sync: bool) -> LocalUsageReport {
        if !self.settings().local_insights {
            return Self::disabled_insights_report();
        }

        let mut report =
            insights::sync_local_usage(insights::ALL_LOCAL_INSIGHT_PROVIDERS.to_vec(), force_sync)
                .await;
        if report.available {
            self.apply_remote_sync_annotations(&mut report, &[]);
            *self.local_usage.lock().expect("local_usage lock") = Some(report.clone());
            report
        } else if let Some(mut previous) =
            self.local_usage.lock().expect("local_usage lock").clone()
        {
            self.apply_remote_sync_annotations(&mut previous, &[]);
            previous
        } else {
            report
        }
    }

    /// Single-flight background/manual SSH remote sync with per-host failure backoff.
    /// Returns `Some(summary)` when a sync ran, or `None` if skipped (disabled, already
    /// in flight, below minimum interval floor, or all hosts currently in backoff).
    pub(crate) async fn sync_remote_hosts(
        &self,
        manual: bool,
    ) -> Option<insights::RemoteSyncSummary> {
        let settings = self.settings();
        if !settings.local_insights || !settings.sync_remote_hosts {
            return None;
        }
        let configured = insights::inspect_configured_remotes();
        if let Some(err) = configured.error {
            self.remote_sync_state
                .lock()
                .expect("remote_sync_state lock")
                .config_error = Some(err.clone());
            return Some(insights::RemoteSyncSummary {
                config_error: Some(err),
                outcomes: Vec::new(),
            });
        }
        let auto_hosts: Vec<String> = configured
            .remotes
            .into_iter()
            .filter_map(|(name, auto)| auto.then_some(name))
            .collect();
        // Prune removed or disabled hosts so stale errors disappear promptly.
        {
            let mut st = self
                .remote_sync_state
                .lock()
                .expect("remote_sync_state lock");
            st.config_error = None;
            st.hosts.retain(|host, _| auto_hosts.contains(host));
        }
        if auto_hosts.is_empty() {
            return None;
        }

        let now = Instant::now();
        let due_hosts: Vec<String> = {
            let st = self
                .remote_sync_state
                .lock()
                .expect("remote_sync_state lock");
            if !manual
                && st
                    .last_attempt
                    .is_some_and(|at| now.duration_since(at) < MIN_REMOTE_SYNC_INTERVAL)
            {
                return None;
            }
            if manual {
                auto_hosts
            } else {
                auto_hosts
                    .into_iter()
                    .filter(|host| {
                        st.hosts
                            .get(host)
                            .and_then(|rec| rec.next_retry_at)
                            .is_none_or(|retry_at| now >= retry_at)
                    })
                    .collect()
            }
        };
        if due_hosts.is_empty() {
            return None;
        }

        if self
            .remote_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        struct InFlightGuard<'a>(&'a AtomicBool);
        impl Drop for InFlightGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = InFlightGuard(&self.remote_sync_in_flight);

        // Run one isolated worker and timeout per host so a slow/unreachable
        // remote never discards completed results or penalizes healthy hosts.
        let mut combined = insights::RemoteSyncSummary::default();
        for host in due_hosts {
            let result = insights::sync_remote_hosts(vec![host.clone()]).await;
            let finished = Instant::now();
            let mut st = self
                .remote_sync_state
                .lock()
                .expect("remote_sync_state lock");
            st.last_attempt = Some(finished);
            match result {
                Ok(summary) => {
                    if summary.config_error.is_some() {
                        st.config_error = summary.config_error.clone();
                        combined.config_error = summary.config_error;
                    }
                    for outcome in summary.outcomes {
                        let rec = st.hosts.entry(outcome.host.clone()).or_default();
                        rec.ssh_target = outcome.ssh_target.clone();
                        rec.warnings = outcome.warnings.clone();
                        if let Some(ref err) = outcome.error {
                            rec.error = Some(err.clone());
                            rec.consecutive_failures = rec.consecutive_failures.saturating_add(1);
                            rec.next_retry_at =
                                Some(finished + remote_failure_backoff(rec.consecutive_failures));
                        } else {
                            rec.error = None;
                            rec.consecutive_failures = 0;
                            rec.next_retry_at = None;
                        }
                        combined.outcomes.push(outcome);
                    }
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    let rec = st.hosts.entry(host.clone()).or_default();
                    rec.error = Some(msg.clone());
                    rec.consecutive_failures = rec.consecutive_failures.saturating_add(1);
                    rec.next_retry_at =
                        Some(finished + remote_failure_backoff(rec.consecutive_failures));
                    combined.outcomes.push(insights::RemoteHostSyncOutcome {
                        host,
                        ssh_target: rec.ssh_target.clone(),
                        updated_sessions: 0,
                        error: Some(msg),
                        warnings: Vec::new(),
                    });
                }
            }
        }

        if combined.outcomes.iter().any(|o| o.updated_sessions > 0) {
            let _ = self.read_local_usage(Vec::new()).await;
        }
        Some(combined)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_account_login(
        self: &Arc<Self>,
        provider: ProviderKind,
        method: LoginMethod,
        label: String,
        reauth_id: Option<String>,
        draft_refresh_policy: Option<RefreshPolicy>,
        draft_notifications: Option<AccountNotificationConfig>,
        draft_monthly_budget_usd: Option<f64>,
        event_tx: mpsc::UnboundedSender<BackendEvent>,
        wake_ui: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<AccountView> {
        login::ensure_provider_login_supported(provider, method).await?;

        let (input_tx, input_rx) = mpsc::unbounded_channel();
        let is_reauth = reauth_id.is_some();
        let (id, config_dir, email_hint, view) = match reauth_id {
            Some(reauth_id) => {
                let account = {
                    let config = self.config.lock().expect("config lock");
                    config
                        .accounts
                        .iter()
                        .find(|a| a.id == reauth_id)
                        .cloned()
                        .ok_or_else(|| anyhow!("account no longer exists"))?
                };
                if account.config_dir.is_none() && !account.auto_detected {
                    return Err(anyhow!(
                        "This account has no isolated CLI home. Remove and re-add via sign-in to get an isolated home."
                    ));
                }
                self.login_manager
                    .reserve(&account.id, true, input_tx.clone())?;
                let view = match self.account_view(&account.id) {
                    Some(v) => v,
                    None => {
                        self.login_manager.finish(&account.id);
                        return Err(anyhow!("account no longer exists"));
                    }
                };
                (account.id, account.config_dir, account.email, view)
            }
            None => {
                let id = format!("{}-{}", provider.as_str(), uuid::Uuid::new_v4().simple());
                self.login_manager.reserve(&id, false, input_tx.clone())?;
                let view = match self.create_pending_login(
                    provider,
                    &id,
                    label,
                    draft_refresh_policy.unwrap_or(RefreshPolicy::Inherit),
                    draft_notifications.unwrap_or_default(),
                    draft_monthly_budget_usd,
                ) {
                    Ok(v) => v,
                    Err(err) => {
                        self.login_manager.finish(&id);
                        return Err(err);
                    }
                };
                let config_dir = view.config_dir.clone();
                (id, config_dir, None, view)
            }
        };

        let (progress_tx, mut progress_rx) = mpsc::unbounded_channel::<LoginProgress>();
        let event_tx_prog = event_tx.clone();
        let wake_prog = wake_ui.clone();
        tokio::spawn(async move {
            while let Some(prog) = progress_rx.recv().await {
                let _ = event_tx_prog.send(BackendEvent::LoginProgress(prog));
                wake_prog();
            }
        });

        let state = Arc::clone(self);
        let id_task = id.clone();
        let handle = tokio::spawn(async move {
            let result = login::run_login(
                provider,
                method,
                id_task.clone(),
                config_dir,
                email_hint,
                input_rx,
                progress_tx,
            )
            .await;
            state
                .finalize_login(provider, &id_task, is_reauth, result, &event_tx, &wake_ui)
                .await;
        });
        self.login_manager.attach(&id, handle.abort_handle());

        Ok(view)
    }

    pub(crate) fn submit_account_login_code(&self, id: &str, code: String) -> Result<()> {
        let code = code.trim();
        if code.is_empty() {
            return Err(anyhow!("Paste the authentication code first."));
        }
        self.login_manager.submit_input(id, code.to_string())
    }

    pub(crate) fn cancel_account_login(&self, id: &str) -> Result<(bool, Vec<AccountView>)> {
        let Some(is_reauth) = self.login_manager.cancel(id) else {
            return Ok((false, self.list_accounts()));
        };
        if !is_reauth {
            self.discard_pending_login(id);
        }
        Ok((true, self.list_accounts()))
    }

    fn account_view(&self, id: &str) -> Option<AccountView> {
        self.list_accounts().into_iter().find(|v| v.id == id)
    }

    fn create_pending_login(
        &self,
        provider: ProviderKind,
        id: &str,
        label: String,
        refresh_policy: RefreshPolicy,
        notifications: AccountNotificationConfig,
        monthly_budget_usd: Option<f64>,
    ) -> Result<AccountView> {
        let label = {
            let trimmed = label.trim();
            if trimmed.is_empty() {
                provider.display_name().to_string()
            } else {
                trimmed.to_string()
            }
        };
        let dir_string = if provider == ProviderKind::Antigravity {
            None
        } else {
            let dir = config::account_cli_dir(provider, id)?;
            config::create_private_dir(&dir)?;
            Some(dir.display().to_string())
        };

        let result = self.update_config(|config| {
            let now = Utc::now();
            config.accounts.push(AccountConfig {
                id: id.to_string(),
                provider,
                label,
                enabled: false,
                auto_detected: false,
                credential_path: dir_string.clone(),
                endpoint_override: None,
                secret_storage: SecretStorageMode::Keyring,
                keyring_account: None,
                plaintext_secret: None,
                email: None,
                config_dir: dir_string.clone(),
                aws_profile: None,
                aws_region: None,
                aws_monthly_budget_usd: None,
                aws_categories: Vec::new(),
                copilot_plan: None,
                copilot_custom_limit: None,
                refresh_policy,
                monthly_budget_usd,
                notifications,
                order_index: None,
                created_at: now,
                updated_at: now,
            });
            config
                .views()
                .into_iter()
                .find(|v| v.id == id)
                .ok_or_else(|| anyhow!("pending login account vanished"))
        });
        if result.is_err() {
            cleanup_managed_dir(dir_string.as_deref());
        }
        result
    }

    async fn finalize_login(
        &self,
        provider: ProviderKind,
        id: &str,
        is_reauth: bool,
        result: Result<LoginOutcome>,
        event_tx: &mpsc::UnboundedSender<BackendEvent>,
        wake_ui: &Arc<dyn Fn() + Send + Sync>,
    ) {
        self.login_manager.finish(id);
        let promoted = result.and_then(|outcome| {
            if is_reauth {
                self.refresh_signed_in_account(id, outcome)
            } else {
                self.finalize_pending_account(provider, id, outcome)
            }
        });
        match promoted {
            Ok(_view) => {
                let _ = event_tx.send(BackendEvent::LoginComplete(LoginComplete {
                    id: id.to_string(),
                }));
                let dashboard = self.dashboard(FetchMode::Scheduled).await;
                let _ = event_tx.send(BackendEvent::DashboardUpdated(dashboard));
                wake_ui();
            }
            Err(error) => {
                if !is_reauth {
                    self.discard_pending_login(id);
                }
                let _ = event_tx.send(BackendEvent::LoginFailed(LoginFailed {
                    id: id.to_string(),
                    error: error.to_string(),
                }));
                wake_ui();
            }
        }
    }

    fn refresh_signed_in_account(&self, id: &str, outcome: LoginOutcome) -> Result<AccountView> {
        self.update_config(|config| {
            let account = config
                .accounts
                .iter_mut()
                .find(|a| a.id == id)
                .ok_or_else(|| anyhow!("account no longer exists"))?;
            if let Some(email) = outcome.email {
                account.email = Some(email);
            }
            account.enabled = true;
            account.updated_at = Utc::now();
            self.provider_client.invalidate_account(account);
            config
                .views()
                .into_iter()
                .find(|v| v.id == id)
                .ok_or_else(|| anyhow!("account no longer exists"))
        })
    }

    fn finalize_pending_account(
        &self,
        provider: ProviderKind,
        id: &str,
        outcome: LoginOutcome,
    ) -> Result<AccountView> {
        let mut stale_dir_to_clean: Option<String> = None;
        let view = self.update_config(|config| {
            let pending_idx = config
                .accounts
                .iter()
                .position(|a| a.id == id)
                .ok_or_else(|| anyhow!("pending account disappeared"))?;

            if let Some(ref email) = outcome.email
                && let Some(existing_idx) = config.accounts.iter().position(|a| {
                    a.id != id
                        && a.provider == provider
                        && a.email
                            .as_deref()
                            .is_some_and(|e| e.eq_ignore_ascii_case(email))
                })
            {
                let pending = config.accounts.remove(pending_idx);
                let target_idx = if existing_idx > pending_idx {
                    existing_idx - 1
                } else {
                    existing_idx
                };
                let existing = &mut config.accounts[target_idx];
                stale_dir_to_clean = existing.config_dir.clone();
                existing.config_dir = pending.config_dir;
                existing.credential_path = pending.credential_path;
                existing.enabled = true;
                existing.updated_at = Utc::now();
                let target_id = existing.id.clone();
                return config
                    .views()
                    .into_iter()
                    .find(|v| v.id == target_id)
                    .ok_or_else(|| anyhow!("adopted account disappeared"));
            }

            let pending = &mut config.accounts[pending_idx];
            pending.email = outcome.email;
            pending.enabled = true;
            pending.updated_at = Utc::now();
            config
                .views()
                .into_iter()
                .find(|v| v.id == id)
                .ok_or_else(|| anyhow!("finalized account disappeared"))
        })?;

        if let Some(stale_dir) = stale_dir_to_clean {
            #[cfg(target_os = "macos")]
            if provider == ProviderKind::ClaudeCode {
                login::delete_claude_keychain_for_dir(Some(&stale_dir));
            }
            cleanup_managed_dir(Some(&stale_dir));
        }

        Ok(view)
    }

    fn discard_pending_login(&self, id: &str) {
        let removed = self.update_config(|config| Ok(config.remove(id)));
        if let Ok(Some(account)) = removed {
            cleanup_managed_dir(account.config_dir.as_deref());
        }
    }

    fn persist_discovered_emails(&self, snapshots: &[UsageSnapshot]) {
        let _ = self.update_config_if_changed(|config| {
            let mut changed = false;
            for snapshot in snapshots {
                if let Some(email) = snapshot.email.as_deref()
                    && let Some(account) = config
                        .accounts
                        .iter_mut()
                        .find(|a| a.id == snapshot.account_id)
                    && account.email.as_deref() != Some(email)
                {
                    account.email = Some(email.to_string());
                    changed = true;
                }
            }
            Ok(changed)
        });
    }
}

async fn teardown_managed_cli(account: &AccountConfig) {
    let Some(dir) = account.config_dir.as_deref() else {
        return;
    };
    if !config::is_managed_cli_dir(Path::new(dir)) {
        return;
    }
    let _ = login::run_logout(account.provider, Some(dir)).await;
    #[cfg(target_os = "macos")]
    if account.provider == ProviderKind::ClaudeCode {
        login::delete_claude_keychain(account);
    }
    cleanup_managed_dir(Some(dir));
}

fn cleanup_managed_dir(dir: Option<&str>) {
    let Some(dir) = dir.filter(|d| !d.trim().is_empty()) else {
        return;
    };
    let path = Path::new(dir);
    if config::is_managed_cli_dir(path) && path.exists() {
        let _ = fs::remove_dir_all(path);
    }
}

fn gc_orphaned_cli_dirs(config: &AppConfig) {
    let referenced: HashSet<PathBuf> = config
        .accounts
        .iter()
        .filter_map(|a| a.config_dir.as_deref())
        .map(PathBuf::from)
        .collect();
    for dir in config::existing_managed_cli_dirs() {
        if !referenced.contains(&dir) && config::is_managed_cli_dir(&dir) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::models::{SnapshotStatus, UsageBucketSnapshot};

    #[tokio::test]
    async fn dropping_the_guard_aborts_the_task_but_joining_does_not() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let task = AbortOnDrop::new(tokio::spawn(async move {
            let _tx = tx;
            std::future::pending::<()>().await;
        }));
        drop(task);
        // The sender lived inside the aborted task, so the receiver sees it close.
        assert!(rx.await.is_err());

        let done = AbortOnDrop::new(tokio::spawn(async { 7 }));
        assert_eq!(done.join().await.unwrap(), 7);
    }

    fn test_state() -> (tempfile::TempDir, Arc<AppState>) {
        let dir = tempdir().unwrap();
        let store = Arc::new(
            ConfigStore::open_at(
                dir.path().join("burnrate.sqlite"),
                dir.path().join("accounts.json"),
            )
            .unwrap(),
        );
        let state = AppState::from_store_for_tests(store).unwrap();
        (dir, state)
    }

    fn base_input(provider: ProviderKind, label: &str) -> AccountInput {
        AccountInput {
            id: None,
            provider,
            label: label.to_string(),
            enabled: true,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Plaintext,
            secret: None,
            aws_profile: None,
            aws_region: None,
            aws_monthly_budget_usd: None,
            monthly_budget_usd: None,
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: RefreshPolicy::Inherit,
            notifications: AccountNotificationConfig::default(),
        }
    }

    #[test]
    fn adding_nous_twice_preserves_existing_preferences() {
        let (_dir, state) = test_state();
        let mut first = base_input(ProviderKind::Nous, "Personal");
        first.enabled = false;
        first.refresh_policy = RefreshPolicy::ManualOnly;
        state.save_account(first).unwrap();
        let accounts = state
            .save_account(base_input(ProviderKind::Nous, "Nous"))
            .unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].label, "Personal");
        assert!(!accounts[0].enabled);
        assert!(matches!(
            accounts[0].refresh_policy,
            RefreshPolicy::ManualOnly
        ));
    }

    #[test]
    fn rejects_manual_secret_for_nous_accounts() {
        let (_dir, state) = test_state();
        let mut input = base_input(ProviderKind::Nous, "Nous");
        input.secret = Some("secret-token".to_string());
        let err = state.save_account(input).unwrap_err();
        assert!(err.to_string().contains("Hermes"));
    }

    #[test]
    fn account_crud_reorder_toggle_and_settings_persist() {
        let (_dir, state) = test_state();
        let mut aws1 = base_input(ProviderKind::Aws, "AWS Prod");
        aws1.aws_profile = Some("prod".to_string());
        let views = state.save_account(aws1).unwrap();
        assert_eq!(views.len(), 1);
        let id1 = views[0].id.clone();

        let mut aws2 = base_input(ProviderKind::Aws, "AWS Dev");
        aws2.aws_profile = Some("dev".to_string());
        let views = state.save_account(aws2).unwrap();
        assert_eq!(views.len(), 2);
        let id2 = views[1].id.clone();

        let reordered = state.reorder_accounts(&[id2.clone(), id1.clone()]).unwrap();
        assert_eq!(reordered[0].id, id2);
        assert_eq!(reordered[1].id, id1);

        let toggled = state.toggle_account(&id1, false).unwrap();
        assert!(!toggled.iter().find(|a| a.id == id1).unwrap().enabled);

        let mut settings = state.settings();
        settings.default_refresh_secs = 600;
        let saved = state.save_settings(settings).unwrap();
        assert_eq!(saved.default_refresh_secs, 600);
        assert_eq!(state.settings().default_refresh_secs, 600);
    }

    #[test]
    fn aws_budget_edit_patches_cached_snapshot_without_invalidating_while_profile_edit_invalidates()
    {
        let (_dir, state) = test_state();
        let mut aws = base_input(ProviderKind::Aws, "AWS Prod");
        aws.aws_profile = Some("prod".to_string());
        aws.aws_region = Some("us-east-1".to_string());
        aws.aws_monthly_budget_usd = Some(100.0);
        let views = state.save_account(aws.clone()).unwrap();
        let id = views[0].id.clone();

        use chrono::Datelike;
        let now_day = Utc::now().date_naive();
        let mid_month =
            chrono::TimeZone::with_ymd_and_hms(&Utc, now_day.year(), now_day.month(), 15, 12, 0, 0)
                .unwrap();
        let snap = UsageSnapshot {
            account_id: id.clone(),
            provider: ProviderKind::Aws,
            label: "AWS Prod".to_string(),
            status: SnapshotStatus::Warning,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "aws-mtd".to_string(),
                label: "Month-to-date".to_string(),
                window: Some("month-to-date".to_string()),
                used: 85.0,
                limit: Some(100.0),
                remaining: Some(15.0),
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Warning,
            }],
            quota: None,
            message: None,
            fetched_at: mid_month,
        };
        state
            .config_store
            .save_cached_snapshot(&id, &snap, 1_000, 1_000)
            .unwrap();

        // Editing budget & label patches cached snapshot in-place at $0.00 API cost,
        // updates `quota.limit`, and synthesizes `aws-projected` for current-month caches.
        aws.id = Some(id.clone());
        aws.label = "AWS Production".to_string();
        aws.aws_monthly_budget_usd = Some(250.0);
        state.save_account(aws.clone()).unwrap();
        let patched = state
            .config_store
            .load_cached_snapshot(&id)
            .unwrap()
            .expect("cache preserved on budget edit");
        assert_eq!(patched.snapshot.label, "AWS Production");
        assert_eq!(patched.snapshot.usage_buckets[0].limit, Some(250.0));
        assert_eq!(patched.snapshot.usage_buckets[0].remaining, Some(165.0));
        assert_eq!(patched.snapshot.quota.as_ref().unwrap().limit, Some(250.0));
        assert_eq!(patched.snapshot.status, SnapshotStatus::Healthy);
        let proj = patched
            .snapshot
            .usage_buckets
            .iter()
            .find(|b| b.id == "aws-projected")
            .expect("synthesized projected bucket");
        assert_eq!(proj.limit, Some(250.0));
        assert!(proj.used >= 158.0 && proj.used <= 176.0);
        assert_eq!(proj.status, SnapshotStatus::Healthy);

        // Lowering budget below projected spend escalates to Warning immediately.
        aws.aws_monthly_budget_usd = Some(150.0);
        state.save_account(aws.clone()).unwrap();
        let lowered = state
            .config_store
            .load_cached_snapshot(&id)
            .unwrap()
            .expect("cache preserved on budget lower");
        assert_eq!(lowered.snapshot.status, SnapshotStatus::Warning);
        assert_eq!(
            lowered
                .snapshot
                .usage_buckets
                .iter()
                .find(|b| b.id == "aws-projected")
                .unwrap()
                .status,
            SnapshotStatus::Warning
        );

        // Clearing budget removes `aws-projected` and resets status to Healthy.
        aws.aws_monthly_budget_usd = None;
        state.save_account(aws.clone()).unwrap();
        let cleared = state
            .config_store
            .load_cached_snapshot(&id)
            .unwrap()
            .expect("cache preserved on budget clear");
        assert!(
            cleared
                .snapshot
                .usage_buckets
                .iter()
                .all(|b| b.id != "aws-projected")
        );
        assert_eq!(cleared.snapshot.status, SnapshotStatus::Healthy);
        assert_eq!(cleared.snapshot.quota.as_ref().unwrap().limit, None);

        // Previous-month or Stale cached snapshots must NOT synthesize stale `aws-projected`.
        let prev_month_snap = UsageSnapshot {
            fetched_at: chrono::TimeZone::with_ymd_and_hms(&Utc, 2025, 1, 15, 12, 0, 0).unwrap(),
            ..snap.clone()
        };
        state
            .config_store
            .save_cached_snapshot(&id, &prev_month_snap, 1_000, 1_000)
            .unwrap();
        aws.aws_monthly_budget_usd = Some(250.0);
        state.save_account(aws.clone()).unwrap();
        let prev_patched = state
            .config_store
            .load_cached_snapshot(&id)
            .unwrap()
            .unwrap();
        assert!(
            prev_patched
                .snapshot
                .usage_buckets
                .iter()
                .all(|b| b.id != "aws-projected"),
            "previous-month cached snapshot must not synthesize expired projected bucket"
        );

        let stale_snap = UsageSnapshot {
            status: SnapshotStatus::Stale,
            ..snap
        };
        state
            .config_store
            .save_cached_snapshot(&id, &stale_snap, 1_000, 1_000)
            .unwrap();
        aws.aws_monthly_budget_usd = Some(50.0);
        state.save_account(aws.clone()).unwrap();
        let stale_patched = state
            .config_store
            .load_cached_snapshot(&id)
            .unwrap()
            .unwrap();
        assert_eq!(stale_patched.snapshot.status, SnapshotStatus::Stale);
        assert_eq!(
            stale_patched.snapshot.usage_buckets[0].status,
            SnapshotStatus::Exhausted
        );
        assert!(
            stale_patched
                .snapshot
                .usage_buckets
                .iter()
                .all(|b| b.id != "aws-projected"),
            "stale snapshot must not synthesize projected bucket from partial data"
        );

        // Changing AWS profile invalidates the cached snapshot cleanly.
        aws.aws_profile = Some("staging".to_string());
        state.save_account(aws).unwrap();
        assert!(
            state
                .config_store
                .load_cached_snapshot(&id)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn concurrent_app_states_do_not_clobber_each_others_mutations() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("burnrate.sqlite");
        let legacy = dir.path().join("accounts.json");

        let store_gui = Arc::new(ConfigStore::open_at(db.clone(), legacy.clone()).unwrap());
        let state_gui = AppState::from_store_for_tests(store_gui).unwrap();

        let store_cli = Arc::new(ConfigStore::open_at(db, legacy).unwrap());
        let state_cli = AppState::from_store_for_tests(store_cli).unwrap();

        // Process A (GUI) adds an account.
        let mut aws = base_input(ProviderKind::Aws, "AWS Prod");
        aws.aws_profile = Some("prod".to_string());
        state_gui.save_account(aws).unwrap();

        // Process B (CLI) adds a second account without restarting.
        let or = base_input(ProviderKind::OpenRouter, "OpenRouter");
        state_cli.save_account(or).unwrap();

        // Process A (GUI) now updates settings — must NOT clobber Process B's OpenRouter account!
        let mut s = state_gui.settings();
        s.default_refresh_secs = 900;
        state_gui.save_settings(s).unwrap();

        let gui_accounts = state_gui.list_accounts();
        assert_eq!(gui_accounts.len(), 2);
        assert!(gui_accounts.iter().any(|a| a.label == "AWS Prod"));
        assert!(gui_accounts.iter().any(|a| a.label == "OpenRouter"));

        let cli_accounts = state_cli.list_accounts();
        assert_eq!(cli_accounts.len(), 2);
        assert_eq!(state_cli.settings().default_refresh_secs, 900);
    }

    #[test]
    fn remote_failure_backoff_scales_and_caps() {
        assert_eq!(remote_failure_backoff(0), Duration::ZERO);
        assert_eq!(remote_failure_backoff(1), Duration::from_secs(5 * 60));
        assert_eq!(remote_failure_backoff(2), Duration::from_secs(15 * 60));
        assert_eq!(remote_failure_backoff(3), Duration::from_secs(30 * 60));
        assert_eq!(remote_failure_backoff(4), Duration::from_secs(60 * 60));
        assert_eq!(remote_failure_backoff(10), Duration::from_secs(60 * 60));
    }

    #[test]
    fn remote_sync_annotations_respect_setting_and_sync_guards_floor_and_pruning() {
        let dir = tempdir().unwrap();
        let scriber_dir = tempdir().unwrap();
        let store = Arc::new(
            ConfigStore::open_at(
                dir.path().join("burnrate.sqlite"),
                dir.path().join("accounts.json"),
            )
            .unwrap(),
        );
        let state = AppState::from_store_for_tests(store).unwrap();

        // Seed stale remote state for a removed host + a config error.
        {
            let mut st = state.remote_sync_state.lock().unwrap();
            st.config_error = Some("stale warning".into());
            st.hosts.insert(
                "removed-host".into(),
                RemoteHostSyncRecord {
                    ssh_target: "removed.example".into(),
                    error: Some("ssh refused".into()),
                    warnings: Vec::new(),
                    consecutive_failures: 2,
                    next_retry_at: Some(Instant::now() + Duration::from_secs(600)),
                },
            );
        }

        // When sync_remote_hosts is false, annotations are skipped entirely.
        let mut settings = state.settings();
        settings.sync_remote_hosts = false;
        state.save_settings(settings).unwrap();

        let mut report = AppState::disabled_insights_report();
        report.available = true;
        report.message = None;
        state.apply_remote_sync_annotations(&mut report, &[]);
        assert!(report.hosts.is_empty());
        assert!(report.message.is_none());

        // Re-enable sync_remote_hosts: annotations now appear.
        let mut settings = state.settings();
        settings.sync_remote_hosts = true;
        state.save_settings(settings).unwrap();
        state.apply_remote_sync_annotations(&mut report, &[]);
        assert_eq!(report.hosts.len(), 1);
        assert_eq!(report.hosts[0].host, "removed-host");
        assert!(
            report
                .message
                .as_deref()
                .is_some_and(|m| m.contains("stale warning"))
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        crate::insights::test_support::with_scriber_env(Some(scriber_dir.path()), None, || {
            // Configure one auto_sync remote `plato` (not `removed-host`).
            std::fs::write(
                scriber_dir.path().join("remotes.json"),
                r#"{"remotes":{"plato":{"ssh":"plato.example","auto_sync":true}}}"#,
            )
            .unwrap();

            // Set recent `last_attempt` so background sync hits the 300s interval floor
            // AFTER pruning `removed-host` and clearing `config_error` (never runs SSH).
            {
                let mut st = state.remote_sync_state.lock().unwrap();
                st.last_attempt = Some(Instant::now());
            }
            let skipped = rt.block_on(state.sync_remote_hosts(false));
            assert!(skipped.is_none());
            {
                let st = state.remote_sync_state.lock().unwrap();
                assert!(st.config_error.is_none());
                assert!(
                    !st.hosts.contains_key("removed-host"),
                    "removed host should be pruned when remotes.json changes"
                );
            }

            // Single-flight guard skips manual sync while another remote sync is in flight.
            state.remote_sync_in_flight.store(true, Ordering::Release);
            let concurrent = rt.block_on(state.sync_remote_hosts(true));
            state.remote_sync_in_flight.store(false, Ordering::Release);
            assert!(concurrent.is_none());
        });
    }
}
