mod anthropic_api;
mod antigravity;
pub(crate) mod aws;
mod claude;
mod codex;
mod copilot;
mod deepseek;
mod local_harness;
pub(crate) mod login;
mod nous;
mod openai_api;
mod openrouter;
mod runpod;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use reqwest::{Client, Url};

use crate::{
    key_store,
    models::{
        AccountConfig, AppSettings, ProviderKind, QuotaSnapshot, RefreshPolicy, SnapshotStatus,
        SubscriptionPlan, SubscriptionSnapshot, UsageBucketSnapshot, UsageSnapshot,
    },
    storage::{self, ConfigStore},
};

const PROVIDER_TIMEOUT: Duration = Duration::from_secs(20);

/// Controls how aggressively `ProviderClient::refresh_account` fetches vs reuses cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FetchMode {
    /// Background / startup refresh: strictly honors `RefreshPolicy` (never polls `ManualOnly`).
    Scheduled,
    /// User clicked global "Refresh All": forces non-billable providers, but still protects
    /// billable providers (`AWS`) under their `RefreshPolicy` so global refresh never burns money.
    ManualAll,
    /// User explicitly clicked Fetch on this specific account (including AWS). Still enforces
    /// the hard monthly AWS Cost Explorer request cap.
    ForceAccount,
}

#[derive(Clone)]
pub(crate) struct ProviderClient {
    http: Client,
    cache: Arc<Mutex<HashMap<String, ProviderCacheEntry>>>,
    fetch_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    aws_fetch_lock: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone)]
struct ProviderCacheEntry {
    snapshot: UsageSnapshot,
    last_fetched_at: u64,
}

impl ProviderClient {
    pub(crate) fn new() -> Self {
        // Forbid cross-origin redirects on credentialed provider requests so
        // non-Authorization headers (e.g. Anthropic's `x-api-key`) can never be
        // forwarded to a different scheme/host/port.
        let same_origin_redirects = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            if let Some(prev) = attempt.previous().last() {
                let next = attempt.url();
                let same_origin = prev.scheme() == next.scheme()
                    && prev.host_str() == next.host_str()
                    && prev.port_or_known_default() == next.port_or_known_default();
                if !same_origin {
                    return attempt.error("blocked cross-origin redirect for credentialed request");
                }
            }
            attempt.follow()
        });
        Self {
            http: Client::builder()
                .timeout(PROVIDER_TIMEOUT)
                .redirect(same_origin_redirects)
                .build()
                .expect("provider HTTP client should build"),
            cache: Arc::new(Mutex::new(HashMap::new())),
            fetch_locks: Arc::new(Mutex::new(HashMap::new())),
            aws_fetch_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub(crate) fn invalidate_account(&self, account: &AccountConfig) {
        let mut cache = self.cache.lock().expect("provider cache lock");
        let prefix = cache_key_prefix(account);
        cache.retain(|key, _| !key.starts_with(&prefix));
        if account.provider == ProviderKind::ClaudeCode {
            claude::invalidate_cache(&account.id);
        }
    }

    pub(crate) async fn refresh_account(
        &self,
        account: &AccountConfig,
        settings: &AppSettings,
        store: &ConfigStore,
        mode: FetchMode,
    ) -> UsageSnapshot {
        let policy = account
            .provider
            .effective_refresh_policy(account.refresh_policy, settings);
        let now = now_millis();

        // Check if we can serve from memory or SQLite cache without hitting any external API.
        if let Some(snapshot) = self.resolve_cached_or_manual(account, policy, store, mode, now) {
            return apply_thresholds(snapshot, settings);
        }

        let lock = self.fetch_lock(account);
        let _guard = lock.lock().await;
        let now = now_millis();
        if let Some(snapshot) = self.resolve_cached_or_manual(account, policy, store, mode, now) {
            return apply_thresholds(snapshot, settings);
        }

        // Serialize billable AWS cap checks + Cost Explorer calls across all AWS accounts
        // so concurrent fetches cannot overshoot the monthly request cap.
        let _aws_guard = if account.provider == ProviderKind::Aws {
            Some(self.aws_fetch_lock.lock().await)
        } else {
            None
        };

        // Enforce the hard monthly AWS Cost Explorer request cap BEFORE making any AWS API call
        // (and reserve every paginated request atomically in SQLite inside `aws::fetch_with_reserver`
        // so concurrent processes or crashes can never overshoot the cap). Fails closed if usage
        // accounting cannot be read from SQLite.
        let aws_month_key = storage::current_month_key();
        if account.provider == ProviderKind::Aws && settings.aws_monthly_request_cap > 0 {
            match store.aws_api_usage_for_month(&aws_month_key, settings.aws_monthly_request_cap) {
                Ok(stats) => {
                    if stats.cap_reached() {
                        let msg = format!(
                            "Monthly AWS Cost Explorer request cap reached ({}/{} requests = ${:.2} in {}). Raise the cap in Settings → Cost Safety to fetch again.",
                            stats.requests_used,
                            stats.monthly_cap,
                            stats.estimated_cost_usd(),
                            stats.month_key
                        );
                        if let Ok(Some(persisted)) = store.load_cached_snapshot(&account.id) {
                            let mut stale = persisted.snapshot;
                            stale.status = SnapshotStatus::Stale;
                            stale.message = Some(msg);
                            return apply_thresholds(stale, settings);
                        }
                        return error_snapshot(account, anyhow!(msg));
                    }
                }
                Err(err) => {
                    let msg = format!(
                        "Blocked billable AWS Cost Explorer fetch because monthly cap accounting is unavailable: {err}"
                    );
                    if let Ok(Some(persisted)) = store.load_cached_snapshot(&account.id) {
                        let mut stale = persisted.snapshot;
                        stale.status = SnapshotStatus::Stale;
                        stale.message = Some(msg);
                        return apply_thresholds(stale, settings);
                    }
                    return error_snapshot(account, anyhow!(msg));
                }
            }
        }

        let mut aws_billable_requests_made = 0u32;
        let result: Result<UsageSnapshot> = match account.provider {
            ProviderKind::ClaudeCode => {
                claude::fetch_with_force(&self.http, account, mode != FetchMode::Scheduled).await
            }
            ProviderKind::Codex => codex::fetch(&self.http, account).await,
            ProviderKind::Antigravity => {
                let mut snapshot =
                    antigravity::fetch(account, mode == FetchMode::ForceAccount).await;
                if mode != FetchMode::ForceAccount
                    && let Ok(s) = snapshot.as_mut()
                    && s.email.is_some()
                    && let Ok(Some(cache)) = store.load_cached_snapshot(&account.id)
                    && cache.snapshot.email == s.email
                    && cache.snapshot.provider == account.provider
                {
                    s.subscription = cache.snapshot.subscription;
                }
                snapshot
            }
            ProviderKind::Copilot => {
                copilot::fetch(&self.http, account, !settings.local_insights).await
            }
            ProviderKind::Nous => nous::fetch(&self.http, account).await,
            ProviderKind::OpenRouter => openrouter::fetch(&self.http, account).await,
            ProviderKind::Runpod => runpod::fetch(&self.http, account).await,
            ProviderKind::DeepSeek => deepseek::fetch(&self.http, account).await,
            ProviderKind::AnthropicApi => anthropic_api::fetch(&self.http, account).await,
            ProviderKind::OpenAiApi => openai_api::fetch(&self.http, account).await,
            ProviderKind::Aws => {
                let cap = settings.aws_monthly_request_cap;
                match aws::fetch_with_reserver(account, || {
                    store.try_reserve_aws_api_request(&aws_month_key, cap)
                })
                .await
                {
                    Ok(outcome) => {
                        aws_billable_requests_made = outcome.billable_requests;
                        Ok(outcome.snapshot)
                    }
                    Err(error) => {
                        let (error, requests) = error.into_parts();
                        aws_billable_requests_made = requests;
                        Err(error)
                    }
                }
            }
            ProviderKind::GeminiCli
            | ProviderKind::Pi
            | ProviderKind::Omp
            | ProviderKind::OpenCode
            | ProviderKind::Cline
            | ProviderKind::RooCode
            | ProviderKind::OpenClaw => {
                local_harness::fetch(account, !settings.local_insights).await
            }
        };

        let revision_ms = account.updated_at.timestamp_millis();
        match result {
            Ok(snapshot) => {
                let snapshot = apply_thresholds(snapshot, settings);
                self.remember_entry(account, snapshot.clone(), now);
                let _ = store.save_cached_snapshot(&account.id, &snapshot, now, revision_ms);
                snapshot
            }
            Err(error) => {
                let snapshot = error_snapshot(account, error);
                // If billable Cost Explorer work was attempted before failing, cache the failure
                // both in memory and on disk so scheduled retries cannot keep spending money.
                if account.provider == ProviderKind::Aws && aws_billable_requests_made > 0 {
                    self.remember_entry(account, snapshot.clone(), now);
                    let _ = store.save_cached_snapshot(&account.id, &snapshot, now, revision_ms);
                }
                snapshot
            }
        }
    }

    fn resolve_cached_or_manual(
        &self,
        account: &AccountConfig,
        policy: RefreshPolicy,
        store: &ConfigStore,
        mode: FetchMode,
        now: u64,
    ) -> Option<UsageSnapshot> {
        // Explicit single-account ForceAccount always fetches (subject to AWS monthly cap).
        if mode == FetchMode::ForceAccount {
            return None;
        }
        // Global ManualAll forces fresh fetches for FREE providers, while still protecting
        // billable providers (AWS) under their configured policy.
        if mode == FetchMode::ManualAll && !account.provider.is_billable() {
            return None;
        }

        let revision_ms = account.updated_at.timestamp_millis();

        // Check in-memory cache first, then persisted SQLite cache (survives app restarts!).
        let cached = self.in_memory_entry(account).or_else(|| {
            let persisted = store.load_cached_snapshot(&account.id).ok()??;
            // For non-billable accounts, an account edit invalidates persisted cache.
            // For billable ManualOnly accounts, keep showing the last persisted snapshot
            // until the user explicitly clicks Fetch.
            if !account.provider.is_billable() && persisted.account_revision_ms != revision_ms {
                return None;
            }
            let entry = ProviderCacheEntry {
                snapshot: persisted.snapshot,
                last_fetched_at: persisted.fetched_at_ms,
            };
            self.remember_entry(account, entry.snapshot.clone(), entry.last_fetched_at);
            Some(entry)
        });

        // Global ManualAll strictly refreshes FREE providers only — billable AWS
        // accounts are NEVER polled by global "Refresh" (even if scheduled TTL expired).
        if mode == FetchMode::ManualAll && account.provider.is_billable() {
            return Some(match cached {
                Some(entry) => entry.snapshot,
                None => manual_pending_snapshot(account),
            });
        }

        match policy {
            RefreshPolicy::ManualOnly => {
                if let Some(entry) = cached {
                    Some(entry.snapshot)
                } else {
                    Some(manual_pending_snapshot(account))
                }
            }
            RefreshPolicy::Interval { seconds } => {
                let ttl_ms = seconds.max(60).saturating_mul(1_000);
                if let Some(entry) = cached {
                    let age = now.saturating_sub(entry.last_fetched_at);
                    if age < ttl_ms {
                        return Some(entry.snapshot);
                    }
                }
                None
            }
            RefreshPolicy::Inherit => None,
        }
    }

    fn fetch_lock(&self, account: &AccountConfig) -> Arc<tokio::sync::Mutex<()>> {
        self.fetch_locks
            .lock()
            .expect("provider fetch locks")
            .entry(cache_key_prefix(account))
            .or_default()
            .clone()
    }

    fn in_memory_entry(&self, account: &AccountConfig) -> Option<ProviderCacheEntry> {
        let cache = self.cache.lock().expect("provider cache lock");
        cache.get(&cache_key(account)).cloned()
    }

    fn remember_entry(&self, account: &AccountConfig, snapshot: UsageSnapshot, now: u64) {
        let mut cache = self.cache.lock().expect("provider cache lock");
        let prefix = cache_key_prefix(account);
        cache.retain(|key, _| !key.starts_with(&prefix));
        cache.insert(
            cache_key(account),
            ProviderCacheEntry {
                snapshot,
                last_fetched_at: now,
            },
        );
    }
}

fn manual_pending_snapshot(account: &AccountConfig) -> UsageSnapshot {
    let message = if account.provider == ProviderKind::Aws {
        let est = aws::estimate_requests(account);
        format!(
            "Manual fetch only (safe default) · click Fetch to query AWS Cost Explorer (~{est} request{}, ~${:.2}).",
            if est == 1 { "" } else { "s" },
            f64::from(est) * crate::models::AWS_COST_PER_REQUEST_USD
        )
    } else {
        "Manual fetch only — click Fetch on this card to refresh.".to_string()
    };
    UsageSnapshot {
        account_id: account.id.clone(),
        provider: account.provider,
        label: account.label.clone(),
        status: SnapshotStatus::ManualPending,
        email: account.email.clone(),
        subscription: None,
        usage_buckets: Vec::new(),
        quota: None,
        message: Some(message),
        fetched_at: Utc::now(),
    }
}

/// Re-evaluate per-bucket statuses against the user's configured warning/critical
/// thresholds. Returns `true` if at least one bounded bucket was recomputed.
pub(crate) fn apply_bucket_thresholds(
    buckets: &mut [UsageBucketSnapshot],
    settings: &AppSettings,
) -> bool {
    let warn_ratio = (settings.warning_threshold_pct / 100.0).clamp(0.01, 0.99);
    let crit_ratio = (settings.critical_threshold_pct / 100.0).clamp(0.0, warn_ratio);

    let mut any_recomputed = false;
    for bucket in buckets {
        // Never escalate Day-1 linear extrapolations (`local-projected`) into Warning/Critical.
        if bucket.id.eq_ignore_ascii_case("local-projected") {
            bucket.status = SnapshotStatus::Healthy;
            continue;
        }
        // AWS month-end forecast stays Healthy while projected under budget and
        // escalates to Warning once projected spend reaches or exceeds 100% of budget.
        if bucket.id.eq_ignore_ascii_case("aws-projected") {
            bucket.status = aws::projected_budget_status(bucket.used, bucket.limit);
            if bucket.limit.is_some_and(|l| l > 0.0) {
                any_recomputed = true;
            }
            continue;
        }
        if let (Some(limit), Some(remaining)) = (bucket.limit, bucket.remaining)
            && limit > 0.0
        {
            let ratio = remaining / limit;
            bucket.status = if ratio <= crit_ratio {
                SnapshotStatus::Exhausted
            } else if ratio <= warn_ratio {
                SnapshotStatus::Warning
            } else {
                SnapshotStatus::Healthy
            };
            any_recomputed = true;
        }
    }
    any_recomputed
}

/// Re-evaluate bucket & overall statuses against the user's configured
/// warning/critical thresholds while preserving non-quota states (Error, Stale, ManualPending).
pub(crate) fn apply_thresholds(
    mut snapshot: UsageSnapshot,
    settings: &AppSettings,
) -> UsageSnapshot {
    if matches!(
        snapshot.status,
        SnapshotStatus::Error
            | SnapshotStatus::Stale
            | SnapshotStatus::ManualPending
            | SnapshotStatus::NotConfigured
    ) {
        return snapshot;
    }

    let any_recomputed = apply_bucket_thresholds(&mut snapshot.usage_buckets, settings);
    if any_recomputed && !snapshot.usage_buckets.is_empty() {
        // Nous Portal intentionally remains Healthy when `subscription-credits` hits $0
        // as long as `total-credits` (which includes purchased top-up credits) is positive.
        let nous_has_total_credits = snapshot.provider == ProviderKind::Nous
            && snapshot
                .usage_buckets
                .iter()
                .any(|b| b.id == "total-credits" && b.remaining.is_some_and(|r| r > 0.0));
        if nous_has_total_credits {
            snapshot.status = SnapshotStatus::Healthy;
        } else {
            let scored: Vec<_> = snapshot
                .usage_buckets
                .iter()
                .filter(|b| !b.id.eq_ignore_ascii_case("local-projected"))
                .cloned()
                .collect();
            if !scored.is_empty() {
                snapshot.status = overall_status(&scored);
            }
        }
    }
    snapshot
}

fn cache_key(account: &AccountConfig) -> String {
    format!(
        "{}{}:{}",
        cache_key_prefix(account),
        account.endpoint_override.as_deref().unwrap_or_default(),
        account.updated_at.timestamp_millis()
    )
}

fn cache_key_prefix(account: &AccountConfig) -> String {
    format!("{}:{}:", account.provider.as_str(), account.id)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after UNIX_EPOCH")
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Auto-discover all locally installed harnesses and environment-configured API
/// accounts across macOS and Linux. AWS is intentionally NOT auto-enabled with
/// polling — users can pick from discovered `~/.aws/config` profiles in Accounts.
pub(crate) fn detect_accounts() -> Vec<AccountConfig> {
    let mut accounts = Vec::new();
    for detected in [
        claude::detect(),
        codex::detect(),
        antigravity::detect(),
        copilot::detect(),
        nous::detect(),
        openrouter::detect(),
        runpod::detect(),
        deepseek::detect(),
        anthropic_api::detect(),
        openai_api::detect(),
    ]
    .into_iter()
    .flatten()
    {
        accounts.push(detected);
    }
    accounts.extend(local_harness::detect_all());
    accounts
}

pub(crate) fn error_snapshot(account: &AccountConfig, error: anyhow::Error) -> UsageSnapshot {
    UsageSnapshot {
        account_id: account.id.clone(),
        provider: account.provider,
        label: account.label.clone(),
        status: SnapshotStatus::Error,
        email: account.email.clone(),
        subscription: None,
        usage_buckets: Vec::new(),
        quota: None,
        message: Some(error.to_string()),
        fetched_at: Utc::now(),
    }
}

fn endpoint(account: &AccountConfig, env_key: &str, default: &str) -> Result<String> {
    let value = account
        .endpoint_override
        .clone()
        .or_else(|| std::env::var(env_key).ok())
        .unwrap_or_else(|| default.to_string());

    validate_endpoint(&value)?;
    Ok(value)
}

fn validate_endpoint(value: &str) -> Result<()> {
    let url = Url::parse(value).with_context(|| format!("invalid endpoint URL: {value}"))?;
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_localhost(&url) => Ok(()),
        "http" => Err(anyhow!(
            "endpoint overrides must use HTTPS unless targeting localhost"
        )),
        scheme => Err(anyhow!("unsupported endpoint URL scheme: {scheme}")),
    }
}

fn is_localhost(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost") | Some("127.0.0.1") | Some("::1")
    )
}

fn number(value: &serde_json::Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        let value = value.pointer(key)?;
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|item| item.parse::<f64>().ok()))
    })
}

fn bool_value(value: &serde_json::Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        let value = value.pointer(key)?;
        value.as_bool().or_else(|| {
            value
                .as_str()
                .and_then(|item| match item.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => Some(true),
                    "false" | "no" | "0" => Some(false),
                    _ => None,
                })
        })
    })
}

fn text(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .pointer(key)
            .and_then(|value| value.as_str())
            .map(ToString::to_string)
    })
}

fn datetime(value: &serde_json::Value, keys: &[&str]) -> Option<DateTime<Utc>> {
    text(value, keys)
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(&value).ok())
        .map(|value| value.with_timezone(&Utc))
}

fn status_from_remaining(limit: Option<f64>, remaining: Option<f64>) -> SnapshotStatus {
    match (limit, remaining) {
        (Some(limit), Some(remaining)) if limit > 0.0 && remaining / limit <= 0.05 => {
            SnapshotStatus::Exhausted
        }
        (Some(limit), Some(remaining)) if limit > 0.0 && remaining / limit <= 0.2 => {
            SnapshotStatus::Warning
        }
        _ => SnapshotStatus::Healthy,
    }
}

fn quota_from_bucket(bucket: &UsageBucketSnapshot) -> QuotaSnapshot {
    QuotaSnapshot {
        used: bucket.used,
        limit: bucket.limit,
        remaining: bucket.remaining,
        unit: bucket.unit.clone(),
        reset_at: bucket.reset_at,
    }
}

pub(crate) fn primary_quota(buckets: &[UsageBucketSnapshot]) -> Option<QuotaSnapshot> {
    buckets.first().map(quota_from_bucket)
}

fn overall_status(buckets: &[UsageBucketSnapshot]) -> SnapshotStatus {
    if buckets.iter().any(|bucket| {
        matches!(
            bucket.status,
            SnapshotStatus::Exhausted | SnapshotStatus::Error
        )
    }) {
        SnapshotStatus::Exhausted
    } else if buckets
        .iter()
        .any(|bucket| bucket.status == SnapshotStatus::Warning)
    {
        SnapshotStatus::Warning
    } else {
        SnapshotStatus::Healthy
    }
}

fn bucket_from_parts(
    id: impl Into<String>,
    label: impl Into<String>,
    window: Option<String>,
    quota: QuotaSnapshot,
) -> UsageBucketSnapshot {
    let status = status_from_remaining(quota.limit, quota.remaining);
    UsageBucketSnapshot {
        id: id.into(),
        label: label.into(),
        window,
        used: quota.used,
        limit: quota.limit,
        remaining: quota.remaining,
        unit: quota.unit,
        reset_at: quota.reset_at,
        status,
    }
}

fn parse_usage_buckets(value: &serde_json::Value, default_unit: &str) -> Vec<UsageBucketSnapshot> {
    let mut buckets = Vec::new();
    for pointer in [
        "/result/rate_limits",
        "/result/usage_buckets",
        "/result/buckets",
        "/data/rate_limits",
        "/data/usage_buckets",
        "/data/buckets",
        "/usage/rate_limits",
        "/usage/buckets",
        "/rate_limits",
        "/usage_buckets",
        "/buckets",
        "/limits",
    ] {
        let Some(items) = value.pointer(pointer).and_then(|value| value.as_array()) else {
            continue;
        };
        for (index, item) in items.iter().enumerate() {
            if let Some(bucket) = parse_usage_bucket(item, index, default_unit) {
                buckets.push(bucket);
            }
        }
        if !buckets.is_empty() {
            return buckets;
        }
    }

    Vec::new()
}

fn parse_usage_bucket(
    value: &serde_json::Value,
    index: usize,
    default_unit: &str,
) -> Option<UsageBucketSnapshot> {
    let limit = number(
        value,
        &[
            "/limit",
            "/quota/limit",
            "/max",
            "/maximum",
            "/cap",
            "/total",
            "/total_allowed",
        ],
    );
    let remaining = number(
        value,
        &[
            "/remaining",
            "/quota/remaining",
            "/available",
            "/remaining_quota",
            "/remaining_requests",
            "/remaining_tokens",
        ],
    );
    let used = number(
        value,
        &[
            "/used",
            "/quota/used",
            "/consumed",
            "/usage",
            "/used_quota",
            "/used_requests",
            "/used_tokens",
        ],
    )
    .or_else(|| {
        limit
            .zip(remaining)
            .map(|(limit, remaining)| limit - remaining)
    })
    .unwrap_or(0.0);

    if limit.is_none() && remaining.is_none() && used == 0.0 {
        return None;
    }

    let explicit_id = text(
        value,
        &[
            "/id",
            "/name",
            "/key",
            "/type",
            "/bucket",
            "/window",
            "/period",
            "/limit_type",
        ],
    );
    let raw_id = explicit_id
        .clone()
        .unwrap_or_else(|| format!("{default_unit}-{index}"));
    let label = explicit_id
        .as_deref()
        .map(bucket_label)
        .unwrap_or_else(|| title_case(default_unit));
    let window = bucket_window(&raw_id);
    let reset_at = datetime(
        value,
        &[
            "/reset_at",
            "/resetAt",
            "/resets_at",
            "/resetsAt",
            "/reset_time",
            "/resetTime",
            "/expires_at",
            "/expiresAt",
        ],
    );
    let unit = text(value, &["/unit", "/quota/unit"]).unwrap_or_else(|| default_unit.to_string());

    Some(bucket_from_parts(
        slug(&raw_id),
        label,
        window,
        QuotaSnapshot {
            used: used.max(0.0),
            limit,
            remaining,
            unit,
            reset_at,
        },
    ))
}

fn bucket_label(value: &str) -> String {
    let normalized = value.replace(['_', '-'], " ").to_ascii_lowercase();
    if normalized.contains("5") && normalized.contains("hour") {
        "5-hour".to_string()
    } else if normalized.contains("week") {
        "Weekly".to_string()
    } else if normalized.contains("day") || normalized.contains("24") {
        "Daily".to_string()
    } else if normalized.contains("month") {
        "Monthly".to_string()
    } else if normalized.trim().is_empty() {
        "Quota".to_string()
    } else {
        title_case(&normalized)
    }
}

fn bucket_window(value: &str) -> Option<String> {
    let normalized = value.replace(['_', '-'], " ").to_ascii_lowercase();
    if normalized.contains("5") && normalized.contains("hour") {
        Some("5-hour".to_string())
    } else if normalized.contains("week") {
        Some("weekly".to_string())
    } else if normalized.contains("day") || normalized.contains("24") {
        Some("daily".to_string())
    } else if normalized.contains("month") {
        Some("monthly".to_string())
    } else {
        None
    }
}

fn title_case(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn slug(value: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in value.chars().flat_map(|ch| ch.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "quota".to_string()
    } else {
        out
    }
}

fn plan_from_text(value: Option<&str>) -> SubscriptionPlan {
    let Some(value) = value else {
        return SubscriptionPlan::Unknown;
    };
    let value = value.to_ascii_lowercase();
    if value.contains("claude_max") || value.contains("max") {
        SubscriptionPlan::Max
    } else if value.contains("team") {
        SubscriptionPlan::Team
    } else if value.contains("enterprise") {
        SubscriptionPlan::Enterprise
    } else if value.contains("pro")
        || value.contains("plus")
        || value.contains("stripe_subscription")
    {
        SubscriptionPlan::Pro
    } else if value.contains("free") {
        SubscriptionPlan::Free
    } else {
        SubscriptionPlan::Unknown
    }
}

fn plan_label(plan: SubscriptionPlan, raw: Option<&str>) -> String {
    match plan {
        SubscriptionPlan::Free => "Free".to_string(),
        SubscriptionPlan::Pro => {
            if raw.is_some_and(|v| {
                let lower = v.to_ascii_lowercase();
                lower.contains("plus") && !lower.contains("pro")
            }) {
                "Plus".to_string()
            } else {
                "Pro".to_string()
            }
        }
        SubscriptionPlan::Max => raw
            .and_then(|value| {
                value.split('_').rev().find_map(|part| {
                    part.strip_suffix('x')
                        .and_then(|count| count.parse::<u32>().ok())
                        .map(|count| format!("Max {count}x"))
                })
            })
            .unwrap_or_else(|| "Max".to_string()),
        SubscriptionPlan::Team => "Team".to_string(),
        SubscriptionPlan::Enterprise => "Enterprise".to_string(),
        SubscriptionPlan::Unknown => "Unknown plan".to_string(),
    }
}

fn subscription_from_json(
    value: &serde_json::Value,
    source: &str,
    plan_keys: &[&str],
) -> Option<SubscriptionSnapshot> {
    let raw_plan = text(value, plan_keys);
    let rate_limit_tier = text(
        value,
        &[
            "/rate_limit_tier",
            "/rateLimitTier",
            "/organizationRateLimitTier",
            "/oauthAccount/organizationRateLimitTier",
            "/account/rate_limit_tier",
            "/account/rateLimitTier",
        ],
    );
    let plan = plan_from_text(raw_plan.as_deref().or(rate_limit_tier.as_deref()));
    if plan == SubscriptionPlan::Unknown && raw_plan.is_none() && rate_limit_tier.is_none() {
        return None;
    }
    let extra_usage_enabled = bool_value(
        value,
        &[
            "/extra_usage_enabled",
            "/extraUsageEnabled",
            "/hasExtraUsageEnabled",
            "/oauthAccount/hasExtraUsageEnabled",
            "/account/hasExtraUsageEnabled",
        ],
    );

    Some(SubscriptionSnapshot {
        banked_resets: None,
        plan,
        plan_label: plan_label(plan, rate_limit_tier.as_deref().or(raw_plan.as_deref())),
        rate_limit_tier,
        extra_usage_enabled,
        source: source.to_string(),
    })
}

fn token_from_config(account: &AccountConfig) -> Result<Option<String>> {
    if let Some(secret) = key_store::get_secret(account)? {
        return Ok(Some(secret));
    }

    let Some(path) = &account.credential_path else {
        return Ok(None);
    };
    if path.starts_with("env:") {
        return Ok(None);
    }
    let path = std::path::Path::new(path);
    if path.is_file() {
        return read_token_file(path, account.provider);
    }

    for candidate in ["auth.json", ".credentials.json", "credentials.json"] {
        let candidate = path.join(candidate);
        if candidate.exists() {
            return read_token_file(&candidate, account.provider);
        }
    }

    Ok(None)
}

fn read_token_file(path: &std::path::Path, provider: ProviderKind) -> Result<Option<String>> {
    let contents = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let json: serde_json::Value = serde_json::from_str(&contents)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(find_token(&json, token_pointers(provider)))
}

fn token_pointers(provider: ProviderKind) -> &'static [&'static str] {
    match provider {
        ProviderKind::ClaudeCode => &[
            "/claudeAiOauth/accessToken",
            "/oauth/accessToken",
            "/oauth/access_token",
            "/accessToken",
            "/access_token",
            "/oauthAccessToken",
            "/oauth_access_token",
        ],
        ProviderKind::Codex => &[
            "/tokens/access_token",
            "/tokens/accessToken",
            "/auth/access_token",
            "/auth/accessToken",
            "/access_token",
            "/accessToken",
            "/api_key",
            "/apiKey",
        ],
        ProviderKind::OpenRouter
        | ProviderKind::Runpod
        | ProviderKind::DeepSeek
        | ProviderKind::AnthropicApi
        | ProviderKind::OpenAiApi => &["/api_key", "/apiKey", "/key"],
        _ => &[],
    }
}

fn find_token(value: &serde_json::Value, pointers: &[&str]) -> Option<String> {
    pointers.iter().find_map(|pointer| {
        value
            .pointer(pointer)
            .and_then(|value| value.as_str())
            .filter(|token| !token.is_empty())
            .map(ToString::to_string)
    })
}

fn require_token(account: &AccountConfig) -> Result<String> {
    token_from_config(account)?.ok_or_else(|| anyhow!("no credential found for {}", account.label))
}

pub(crate) fn resolve_cli(name: &str) -> std::path::PathBuf {
    if name.contains('/') || name.contains(std::path::MAIN_SEPARATOR) {
        return std::path::PathBuf::from(name);
    }
    find_in_dirs(name, &cli_search_dirs()).unwrap_or_else(|| std::path::PathBuf::from(name))
}

pub(crate) fn augmented_path() -> std::ffi::OsString {
    std::env::join_paths(cli_search_dirs())
        .unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub(crate) const CREDENTIAL_ENV_OVERRIDES: &[&str] = &[
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
];

pub(crate) fn claude_binary_name() -> String {
    claude::claude_binary()
}

pub(crate) fn codex_binary_name() -> String {
    codex::codex_binary()
}

pub(crate) fn agy_binary_name() -> String {
    antigravity::agy_binary_name()
}

pub(crate) fn strip_credential_env(command: &mut tokio::process::Command) {
    for key in CREDENTIAL_ENV_OVERRIDES {
        command.env_remove(key);
    }
}

pub(crate) fn strip_credential_env_std(command: &mut std::process::Command) {
    for key in CREDENTIAL_ENV_OVERRIDES {
        command.env_remove(key);
    }
}

fn cli_search_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    let push = |dir: std::path::PathBuf, dirs: &mut Vec<std::path::PathBuf>| {
        if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            push(dir, &mut dirs);
        }
    }
    for dir in common_bin_dirs() {
        push(dir, &mut dirs);
    }
    dirs
}

fn find_in_dirs(name: &str, dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

#[cfg(unix)]
fn common_bin_dirs() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut dirs = Vec::new();
    if let Some(home) = dirs::home_dir() {
        for rel in [
            ".nix-profile/bin",
            ".local/state/nix/profile/bin",
            ".local/bin",
            ".cargo/bin",
            "bin",
            ".npm-global/bin",
            ".npm-packages/bin",
            ".yarn/bin",
            ".config/yarn/global/node_modules/.bin",
            ".bun/bin",
            ".deno/bin",
            ".volta/bin",
        ] {
            dirs.push(home.join(rel));
        }
    }
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/local/sbin"),
        PathBuf::from("/run/current-system/sw/bin"),
        PathBuf::from("/nix/var/nix/profiles/default/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ]);
    if let Some(user) = std::env::var_os("USER") {
        let mut per_user = PathBuf::from("/etc/profiles/per-user");
        per_user.push(user);
        per_user.push("bin");
        dirs.push(per_user);
    }
    dirs
}

#[cfg(not(unix))]
fn common_bin_dirs() -> Vec<std::path::PathBuf> {
    Vec::new()
}

#[cfg(unix)]
fn is_executable_file(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &std::path::Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::models::SecretStorageMode;

    fn aws_account() -> AccountConfig {
        AccountConfig {
            id: "aws-test".to_string(),
            provider: ProviderKind::Aws,
            label: "Prod AWS".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Keyring,
            keyring_account: None,
            plaintext_secret: None,
            email: None,
            config_dir: None,
            aws_profile: Some("prod".to_string()),
            aws_region: Some("us-east-1".to_string()),
            aws_monthly_budget_usd: Some(100.0),
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: RefreshPolicy::Inherit,
            monthly_budget_usd: None,
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn aws_manual_only_and_global_refresh_never_poll_billable_accounts() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();
        let client = ProviderClient::new();
        let settings = AppSettings::default();
        let mut manual_account = aws_account();
        manual_account.refresh_policy = RefreshPolicy::ManualOnly;

        let scheduled = client
            .refresh_account(&manual_account, &settings, &store, FetchMode::Scheduled)
            .await;
        assert_eq!(scheduled.status, SnapshotStatus::ManualPending);

        // Even with the default Daily policy, global Refresh (ManualAll) never polls AWS.
        let default_account = aws_account();
        let global = client
            .refresh_account(&default_account, &settings, &store, FetchMode::ManualAll)
            .await;
        assert_eq!(global.status, SnapshotStatus::ManualPending);
    }

    #[tokio::test]
    async fn aws_hard_monthly_cap_blocks_forced_fetch() {
        let dir = tempdir().unwrap();
        let store = ConfigStore::open_at(
            dir.path().join("burnrate.sqlite"),
            dir.path().join("accounts.json"),
        )
        .unwrap();
        let month = storage::current_month_key();
        store.record_aws_api_requests(&month, 60).unwrap();

        let client = ProviderClient::new();
        let settings = AppSettings::default();
        let account = aws_account();

        let snap = client
            .refresh_account(&account, &settings, &store, FetchMode::ForceAccount)
            .await;
        assert_eq!(snap.status, SnapshotStatus::Error);
        assert!(
            snap.message
                .unwrap()
                .contains("Monthly AWS Cost Explorer request cap reached")
        );
    }

    #[test]
    fn custom_warning_and_critical_thresholds_override_bucket_status() {
        let settings = AppSettings {
            warning_threshold_pct: 40.0,
            critical_threshold_pct: 15.0,
            ..Default::default()
        };

        let snap = UsageSnapshot {
            account_id: "c".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "5h".to_string(),
                label: "5-hour".to_string(),
                window: None,
                used: 70.0,
                limit: Some(100.0),
                remaining: Some(30.0),
                unit: "%".to_string(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: None,
            fetched_at: Utc::now(),
        };

        let updated = apply_thresholds(snap, &settings);
        assert_eq!(updated.status, SnapshotStatus::Warning);
        assert_eq!(updated.usage_buckets[0].status, SnapshotStatus::Warning);
    }

    #[test]
    fn apply_thresholds_preserves_nous_healthy_when_purchased_credits_remain() {
        let settings = AppSettings::default();
        let snap = UsageSnapshot {
            account_id: "nous-1".to_string(),
            provider: ProviderKind::Nous,
            label: "Nous Portal".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "total-credits".to_string(),
                    label: "Total credits".to_string(),
                    window: None,
                    used: 0.0,
                    limit: None,
                    remaining: Some(42.50),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "subscription-credits".to_string(),
                    label: "Subscription credits".to_string(),
                    window: None,
                    used: 0.0,
                    limit: Some(110.0),
                    remaining: Some(0.0),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Exhausted,
                },
            ],
            quota: None,
            message: None,
            fetched_at: Utc::now(),
        };
        let updated = apply_thresholds(snap, &settings);
        assert_eq!(updated.status, SnapshotStatus::Healthy);
    }

    #[test]
    fn apply_thresholds_escalates_aws_projected_only_at_or_above_budget() {
        let settings = AppSettings::default(); // warning_threshold_pct = 20% left (80% used)
        let make_aws_snap = |projected: f64| UsageSnapshot {
            account_id: "aws-1".to_string(),
            provider: ProviderKind::Aws,
            label: "Quantierra AWS".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "aws-mtd".to_string(),
                    label: "AWS month-to-date".to_string(),
                    window: Some("month-to-date".to_string()),
                    used: 1100.0,
                    limit: Some(3000.0),
                    remaining: Some(1900.0),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "aws-projected".to_string(),
                    label: "Projected month".to_string(),
                    window: Some("month-end forecast".to_string()),
                    used: projected,
                    limit: Some(3000.0),
                    remaining: Some((3000.0 - projected).max(0.0)),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: None,
            fetched_at: Utc::now(),
        };

        // 90% projected ($2,700 / $3,000) stays Healthy despite 80% global warning threshold.
        let under = apply_thresholds(make_aws_snap(2700.0), &settings);
        assert_eq!(under.status, SnapshotStatus::Healthy);
        assert_eq!(under.usage_buckets[1].status, SnapshotStatus::Healthy);

        // 102% projected ($3,060 / $3,000) escalates bucket & snapshot to Warning.
        let over = apply_thresholds(make_aws_snap(3060.0), &settings);
        assert_eq!(over.status, SnapshotStatus::Warning);
        assert_eq!(over.usage_buckets[1].status, SnapshotStatus::Warning);
    }
}
