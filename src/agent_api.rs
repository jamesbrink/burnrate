//! Unified, GUI-independent command and JSON API layer shared by the
//! `burnrate` CLI, local Unix-socket IPC bridge, and optional `burnrate mcp` server.
//!
//! Enforces Burnrate's core invariants identically across all surfaces:
//! - Never exposes raw secrets (`AccountView` only reports `hasSecret: bool`).
//! - Never polls billable AWS Cost Explorer accounts without explicit opt-in
//!   (`forceBillable: true`), while still enforcing the hard monthly API cap.
//! - Supports partial account & settings patches without clobbering other fields.

#[cfg(feature = "updater")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fmt, sync::Arc};

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(feature = "updater")]
use crate::updater::{self, PreparedRelaunch, SelfUpdateCapability};
use crate::{
    autostart,
    models::{
        AWS_MIN_REFRESH_INTERVAL_SECS, AccountConfig, AccountInput, AccountNotificationConfig,
        AccountView, AppSettings, AwsApiUsageStats, AwsCategoryConfig, AwsCostFilter,
        BucketNotificationRule, CopilotPlan, DashboardState, LocalUsageReport, MenuBarDisplay,
        ProviderKind, RefreshPolicy, SecretStorageMode, SnapshotStatus, ThemePreference,
        TraySummary, UpdateChannel, UpdateInfo, UsageBucketSnapshot, UsageSnapshot,
    },
    notifications,
    providers::{FetchMode, aws as aws_provider},
    state::AppState,
};

#[cfg(feature = "updater")]
static UPDATE_INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// Result of executing an `AgentRequest`: JSON response payload, optional updated
/// dashboard for live GUI sync, and optional prepared self-update relaunch.
pub(crate) struct ExecutionOutcome {
    pub value: Value,
    pub sync_dashboard: Option<DashboardState>,
    #[cfg(feature = "updater")]
    pub relaunch: Option<PreparedRelaunch>,
}

/// Wire-level request dispatched over local IPC or executed directly in-process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub(crate) enum AgentRequest {
    Status(StatusParams),
    Alerts(AlertsParams),
    SendTestNotification,
    Refresh(RefreshParams),
    AccountsList,
    AccountGet(AccountIdParams),
    AccountsDetect,
    AccountToggle(AccountToggleParams),
    AccountAdd(AccountAddParams),
    AccountUpdate(AccountUpdateParams),
    AccountRemove(AccountIdParams),
    AccountsReorder(AccountsReorderParams),
    Insights(Option<InsightsParams>),
    AwsBudget,
    AwsProfiles,
    SettingsGet,
    SettingsUpdate(SettingsPatch),
    UpdateCheck(UpdateCheckParams),
    UpdateInstall(UpdateInstallParams),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InsightsParams {
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Explicitly run a local + configured-remote Scriber sync before reading.
    #[serde(default)]
    pub sync: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusParams {
    #[serde(default)]
    pub cached: bool,
    #[serde(default)]
    pub provider: Option<ProviderKind>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AlertsParams {
    #[serde(default)]
    pub cached: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefreshParams {
    #[serde(default)]
    pub account_id: Option<String>,
    /// Required to explicitly force-poll billable providers (AWS Cost Explorer).
    #[serde(default)]
    pub force_billable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountIdParams {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountToggleParams {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountsReorderParams {
    pub ids: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountAddParams {
    pub provider: ProviderKind,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub endpoint_override: Option<String>,
    #[serde(default = "default_secret_storage")]
    pub secret_storage: SecretStorageMode,
    /// Optional secret value resolved on the caller side (e.g. from `--secret-env` or `--secret-stdin`).
    /// Never logged or returned in any response.
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub aws_profile: Option<String>,
    #[serde(default)]
    pub aws_region: Option<String>,
    #[serde(default)]
    pub aws_categories: Vec<AwsCategoryConfig>,
    #[serde(default)]
    pub copy_aws_categories_from: Option<String>,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub copilot_plan: Option<CopilotPlan>,
    #[serde(default)]
    pub copilot_custom_limit: Option<f64>,
    #[serde(default)]
    pub refresh_policy: RefreshPolicy,
    #[serde(default)]
    pub notifications: AccountNotificationConfig,
}

impl fmt::Debug for AccountAddParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountAddParams")
            .field("provider", &self.provider)
            .field("label", &self.label)
            .field("enabled", &self.enabled)
            .field("endpoint_override", &self.endpoint_override)
            .field("secret_storage", &self.secret_storage)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("aws_profile", &self.aws_profile)
            .field("aws_region", &self.aws_region)
            .field("aws_categories", &self.aws_categories)
            .field("copy_aws_categories_from", &self.copy_aws_categories_from)
            .field("monthly_budget_usd", &self.monthly_budget_usd)
            .field("copilot_plan", &self.copilot_plan)
            .field("copilot_custom_limit", &self.copilot_custom_limit)
            .field("refresh_policy", &self.refresh_policy)
            .field("notifications", &self.notifications)
            .finish()
    }
}

/// Partial upsert for a single per-bucket notification rule. When
/// `threshold_used_pct` is `None`, the server preserves any existing rule's
/// threshold (or falls back to the account / global default).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BucketRuleUpsert {
    pub bucket_key: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub threshold_used_pct: Option<f64>,
}

// Legacy clients serialize untouched fields as null, so null must stay a no-op.
// Give an explicit clear its own wire value rather than conflating it with null.
mod clearable {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    enum Action {
        Clear,
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Patch<T> {
        Action { action: Action },
        Value(T),
    }

    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(None) => serde_json::json!({"action": Action::Clear}).serialize(s),
            _ => value.serialize(s),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Ok(
            Option::<Patch<T>>::deserialize(d)?.map(|patch| match patch {
                Patch::Action {
                    action: Action::Clear,
                } => None,
                Patch::Value(v) => Some(v),
            }),
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountUpdateParams {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub endpoint_override: Option<Option<String>>,
    #[serde(default, with = "clearable")]
    pub aws_profile: Option<Option<String>>,
    #[serde(default)]
    pub aws_region: Option<Option<String>>,
    #[serde(default)]
    pub aws_categories: Option<Vec<AwsCategoryConfig>>,
    #[serde(default)]
    pub aws_category_upserts: Vec<AwsCategoryConfig>,
    #[serde(default)]
    pub copy_aws_categories_from: Option<String>,
    #[serde(default, with = "clearable")]
    pub monthly_budget_usd: Option<Option<f64>>,
    #[serde(default)]
    pub copilot_plan: Option<Option<CopilotPlan>>,
    #[serde(default)]
    pub copilot_custom_limit: Option<Option<f64>>,
    #[serde(default)]
    pub refresh_policy: Option<RefreshPolicy>,
    #[serde(default)]
    pub notifications_enabled: Option<bool>,
    #[serde(default)]
    pub notification_threshold_used_pct: Option<Option<f64>>,
    #[serde(default)]
    pub notify_on_error: Option<bool>,
    #[serde(default)]
    pub notify_on_reset: Option<bool>,
    #[serde(default)]
    pub bucket_rules: Option<Vec<BucketNotificationRule>>,
    #[serde(default)]
    pub bucket_rule_upserts: Vec<BucketRuleUpsert>,
    #[serde(default)]
    pub bucket_rule_removals: Vec<String>,
    #[serde(default)]
    pub secret_storage: Option<SecretStorageMode>,
    #[serde(default)]
    pub secret: Option<String>,
}

impl AccountUpdateParams {
    pub(crate) fn is_empty_patch(&self) -> bool {
        self.label.is_none()
            && self.enabled.is_none()
            && self.endpoint_override.is_none()
            && self.aws_profile.is_none()
            && self.aws_region.is_none()
            && self.aws_categories.is_none()
            && self.aws_category_upserts.is_empty()
            && self.copy_aws_categories_from.is_none()
            && self.monthly_budget_usd.is_none()
            && self.copilot_plan.is_none()
            && self.copilot_custom_limit.is_none()
            && self.refresh_policy.is_none()
            && self.notifications_enabled.is_none()
            && self.notification_threshold_used_pct.is_none()
            && self.notify_on_error.is_none()
            && self.notify_on_reset.is_none()
            && self.bucket_rules.is_none()
            && self.bucket_rule_upserts.is_empty()
            && self.bucket_rule_removals.is_empty()
            && self.secret_storage.is_none()
            && self.secret.is_none()
    }
}

impl fmt::Debug for AccountUpdateParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountUpdateParams")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("enabled", &self.enabled)
            .field("endpoint_override", &self.endpoint_override)
            .field("aws_profile", &self.aws_profile)
            .field("aws_region", &self.aws_region)
            .field("aws_categories", &self.aws_categories)
            .field("aws_category_upserts", &self.aws_category_upserts)
            .field("copy_aws_categories_from", &self.copy_aws_categories_from)
            .field("monthly_budget_usd", &self.monthly_budget_usd)
            .field("copilot_plan", &self.copilot_plan)
            .field("copilot_custom_limit", &self.copilot_custom_limit)
            .field("refresh_policy", &self.refresh_policy)
            .field("notifications_enabled", &self.notifications_enabled)
            .field(
                "notification_threshold_used_pct",
                &self.notification_threshold_used_pct,
            )
            .field("notify_on_error", &self.notify_on_error)
            .field("notify_on_reset", &self.notify_on_reset)
            .field("bucket_rules", &self.bucket_rules)
            .field("bucket_rule_upserts", &self.bucket_rule_upserts)
            .field("bucket_rule_removals", &self.bucket_rule_removals)
            .field("secret_storage", &self.secret_storage)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsPatch {
    #[serde(default)]
    pub hide_from_dock: Option<bool>,
    #[serde(default)]
    pub start_in_tray: Option<bool>,
    #[serde(default)]
    pub open_at_login: Option<bool>,
    #[serde(default)]
    pub theme: Option<ThemePreference>,
    #[serde(default)]
    pub update_channel: Option<UpdateChannel>,
    #[serde(default)]
    pub local_insights: Option<bool>,
    #[serde(default)]
    pub default_refresh_secs: Option<u64>,
    #[serde(default)]
    pub insights_refresh_secs: Option<u64>,
    #[serde(default)]
    pub sync_remote_hosts: Option<bool>,
    #[serde(default)]
    pub aws_default_policy: Option<RefreshPolicy>,
    #[serde(default)]
    pub aws_monthly_request_cap: Option<u32>,
    #[serde(default)]
    pub warning_threshold_pct: Option<f64>,
    #[serde(default)]
    pub critical_threshold_pct: Option<f64>,
    #[serde(default)]
    pub notifications_enabled: Option<bool>,
    #[serde(default)]
    pub default_notification_threshold_pct: Option<f64>,
    #[serde(default)]
    pub notify_on_errors: Option<bool>,
    #[serde(default)]
    pub notify_on_resets: Option<bool>,
    #[serde(default)]
    pub auto_check_updates: Option<bool>,
    #[serde(default)]
    pub auto_install_updates: Option<bool>,
    #[serde(default)]
    pub menubar_display: Option<MenuBarDisplay>,
    #[serde(default)]
    pub web_server_enabled: Option<bool>,
    #[serde(default)]
    pub web_server_bind: Option<String>,
    #[serde(default)]
    pub web_server_port: Option<u16>,
    #[serde(default)]
    pub web_server_allow_refresh: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusResponse {
    pub source: String,
    pub cached_only: bool,
    pub generated_at: DateTime<Utc>,
    pub tray_summary: TraySummary,
    pub aws_api_usage: AwsBudgetResponse,
    pub accounts: Vec<AccountStatusItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountStatusItem {
    pub account: AccountView,
    pub snapshot: Option<UsageSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AlertsResponse {
    pub source: String,
    pub generated_at: DateTime<Utc>,
    pub alert_count: usize,
    pub alerts: Vec<AccountAlertItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountAlertItem {
    pub account_id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub status: SnapshotStatus,
    pub message: Option<String>,
    pub buckets: Vec<UsageBucketSnapshot>,
    pub fetched_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AwsBudgetResponse {
    pub month_key: String,
    pub requests_used: u32,
    pub monthly_cap: u32,
    pub estimated_cost_usd: f64,
    pub cap_reached: bool,
}

impl From<AwsApiUsageStats> for AwsBudgetResponse {
    fn from(stats: AwsApiUsageStats) -> Self {
        Self {
            estimated_cost_usd: stats.estimated_cost_usd(),
            cap_reached: stats.cap_reached(),
            month_key: stats.month_key,
            requests_used: stats.requests_used,
            monthly_cap: stats.monthly_cap,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectResponse {
    pub added: usize,
    pub accounts: Vec<AccountView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefreshResponse {
    pub source: String,
    pub scope: String,
    pub snapshots: Vec<UsageSnapshot>,
    pub aws_api_usage: AwsBudgetResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AwsProfilesResponse {
    pub profiles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TestNotificationResponse {
    pub sent: bool,
    pub source: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCheckParams {
    #[serde(default)]
    pub channel: Option<UpdateChannel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateInstallParams {
    #[serde(default)]
    pub channel: Option<UpdateChannel>,
    #[serde(default = "default_true")]
    pub relaunch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCheckResponse {
    pub source: String,
    pub current_version: String,
    pub build_sha: Option<String>,
    pub channel: UpdateChannel,
    pub can_self_update: bool,
    pub install_target: Option<String>,
    pub unsupported_reason: Option<String>,
    pub update_available: bool,
    pub update: Option<UpdateInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateInstallResponse {
    pub source: String,
    pub updated: bool,
    pub from_version: String,
    pub to_version: String,
    pub channel: UpdateChannel,
    pub install_target: Option<String>,
    pub relaunching: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoveResponse {
    pub removed: bool,
    pub id: String,
    pub remaining_accounts: usize,
}

fn default_true() -> bool {
    true
}

fn default_secret_storage() -> SecretStorageMode {
    SecretStorageMode::Keyring
}

/// Resolve an account selector by exact ID first, then unambiguous case-insensitive
/// label or provider slug (e.g. `"claude-code"` when only one Claude account exists).
pub(crate) fn resolve_account(state: &AppState, selector: &str) -> Result<AccountConfig> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        bail!("account id or label cannot be empty");
    }
    if let Some(exact) = state.account_config(trimmed) {
        return Ok(exact);
    }

    let accounts = state.list_accounts();
    let label_matches: Vec<&AccountView> = accounts
        .iter()
        .filter(|a| a.label.eq_ignore_ascii_case(trimmed))
        .collect();
    if label_matches.len() == 1 {
        return state
            .account_config(&label_matches[0].id)
            .ok_or_else(|| anyhow!("account `{}` no longer exists", label_matches[0].id));
    }
    if label_matches.len() > 1 {
        let ids: Vec<&str> = label_matches.iter().map(|a| a.id.as_str()).collect();
        bail!(
            "ambiguous account label `{trimmed}`; matching ids: {}",
            ids.join(", ")
        );
    }

    let provider_matches: Vec<&AccountView> = accounts
        .iter()
        .filter(|a| a.provider.as_str().eq_ignore_ascii_case(trimmed))
        .collect();
    if provider_matches.len() == 1 {
        return state
            .account_config(&provider_matches[0].id)
            .ok_or_else(|| anyhow!("account `{}` no longer exists", provider_matches[0].id));
    }
    if provider_matches.len() > 1 {
        let ids: Vec<&str> = provider_matches.iter().map(|a| a.id.as_str()).collect();
        bail!(
            "multiple `{trimmed}` accounts exist; specify an exact id: {}",
            ids.join(", ")
        );
    }

    bail!("account `{trimmed}` not found")
}

/// Execute an `AgentRequest` directly against `state`, returning JSON output and
/// any live GUI side-effects (dashboard sync or self-update relaunch).
pub(crate) async fn execute_with_effects(
    state: &Arc<AppState>,
    request: AgentRequest,
    source: &str,
) -> Result<ExecutionOutcome> {
    match request {
        AgentRequest::UpdateCheck(params) => {
            let channel = params
                .channel
                .unwrap_or_else(|| state.settings().update_channel);
            let resp = run_update_check(channel, source).await?;
            Ok(ExecutionOutcome {
                value: serde_json::to_value(resp)?,
                sync_dashboard: None,
                #[cfg(feature = "updater")]
                relaunch: None,
            })
        }
        AgentRequest::UpdateInstall(params) => {
            let channel = params
                .channel
                .unwrap_or_else(|| state.settings().update_channel);
            run_update_install(channel, params.relaunch, source).await
        }
        other => {
            let (value, sync_dashboard) = execute_standard(state, other, source).await?;
            Ok(ExecutionOutcome {
                value,
                sync_dashboard,
                #[cfg(feature = "updater")]
                relaunch: None,
            })
        }
    }
}

/// Convenience wrapper for callers (such as unit tests or read/write MCP handlers)
/// that only need the JSON payload and optional dashboard sync.
#[cfg(test)]
pub(crate) async fn execute(
    state: &Arc<AppState>,
    request: AgentRequest,
    source: &str,
) -> Result<(Value, Option<DashboardState>)> {
    let out = execute_with_effects(state, request, source).await?;
    Ok((out.value, out.sync_dashboard))
}

async fn execute_standard(
    state: &Arc<AppState>,
    request: AgentRequest,
    source: &str,
) -> Result<(Value, Option<DashboardState>)> {
    match request {
        AgentRequest::Status(params) => {
            let (dashboard, sync) = if params.cached {
                (state.cached_dashboard(), None)
            } else {
                let d = state.dashboard(FetchMode::Scheduled).await;
                let sync_copy = d.clone();
                (d, Some(sync_copy))
            };
            let items: Vec<AccountStatusItem> = dashboard
                .accounts
                .iter()
                .filter(|acc| params.provider.is_none_or(|p| acc.provider == p))
                .map(|acc| {
                    let snapshot = dashboard
                        .snapshots
                        .iter()
                        .find(|s| s.account_id == acc.id)
                        .cloned()
                        .or_else(|| state.cached_snapshot(&acc.id));
                    AccountStatusItem {
                        account: acc.clone(),
                        snapshot,
                    }
                })
                .collect();
            let resp = StatusResponse {
                source: source.to_string(),
                cached_only: params.cached,
                generated_at: Utc::now(),
                tray_summary: dashboard.tray_summary,
                aws_api_usage: dashboard.aws_api_usage.into(),
                accounts: items,
            };
            Ok((serde_json::to_value(resp)?, sync))
        }
        AgentRequest::Alerts(params) => {
            let (dashboard, sync) = if params.cached {
                (state.cached_dashboard(), None)
            } else {
                let d = state.dashboard(FetchMode::Scheduled).await;
                let sync_copy = d.clone();
                (d, Some(sync_copy))
            };
            let alerts: Vec<AccountAlertItem> = dashboard
                .snapshots
                .into_iter()
                .filter(|snap| {
                    matches!(
                        snap.status,
                        SnapshotStatus::Warning
                            | SnapshotStatus::Exhausted
                            | SnapshotStatus::Error
                            | SnapshotStatus::Stale
                    )
                })
                .map(|snap| {
                    let flagged_buckets: Vec<UsageBucketSnapshot> = snap
                        .usage_buckets
                        .into_iter()
                        .filter(|b| {
                            matches!(
                                b.status,
                                SnapshotStatus::Warning
                                    | SnapshotStatus::Exhausted
                                    | SnapshotStatus::Error
                                    | SnapshotStatus::Stale
                            )
                        })
                        .collect();
                    AccountAlertItem {
                        account_id: snap.account_id,
                        provider: snap.provider,
                        label: snap.label,
                        status: snap.status,
                        message: snap.message,
                        buckets: flagged_buckets,
                        fetched_at: snap.fetched_at,
                    }
                })
                .collect();
            let resp = AlertsResponse {
                source: source.to_string(),
                generated_at: Utc::now(),
                alert_count: alerts.len(),
                alerts,
            };
            Ok((serde_json::to_value(resp)?, sync))
        }
        AgentRequest::SendTestNotification => {
            let result =
                tokio::task::spawn_blocking(notifications::send_test_notification_blocking)
                    .await
                    .map_err(|err| anyhow!("test notification task panicked: {err}"))?;
            match result {
                Ok(()) => {
                    let resp = TestNotificationResponse {
                        sent: true,
                        source: source.to_string(),
                        detail: "Test desktop notification delivered.".to_string(),
                    };
                    Ok((serde_json::to_value(resp)?, None))
                }
                Err(msg) => bail!("failed to deliver test notification: {msg}"),
            }
        }
        AgentRequest::Refresh(params) => {
            if let Some(selector) = params.account_id {
                let account = resolve_account(state, &selector)?;
                if account.provider.is_billable() && !params.force_billable {
                    bail!(
                        "Refusing to force-poll billable AWS Cost Explorer account `{}` ({}) without explicit confirmation (~$0.01/page). Pass `--force-billable` (or `forceBillable: true`) only if the user explicitly requested a live AWS fetch, or use `status --cached` to read the cached snapshot.",
                        account.id,
                        account.label
                    );
                }
                let snapshot = state.refresh_single_account(&account.id).await?;
                let dashboard = state.cached_dashboard();
                let resp = RefreshResponse {
                    source: source.to_string(),
                    scope: format!("account:{}", account.id),
                    snapshots: vec![snapshot],
                    aws_api_usage: state.aws_api_usage().into(),
                };
                Ok((serde_json::to_value(resp)?, Some(dashboard)))
            } else {
                if params.force_billable {
                    bail!(
                        "`--force-billable` requires a specific AWS account ID or label; global refresh never force-polls billable AWS accounts."
                    );
                }
                let dashboard = state.dashboard(FetchMode::ManualAll).await;
                let resp = RefreshResponse {
                    source: source.to_string(),
                    scope: "all-free".to_string(),
                    snapshots: dashboard.snapshots.clone(),
                    aws_api_usage: dashboard.aws_api_usage.clone().into(),
                };
                Ok((serde_json::to_value(resp)?, Some(dashboard)))
            }
        }
        AgentRequest::AccountsList => {
            let accounts = state.list_accounts();
            Ok((serde_json::to_value(accounts)?, None))
        }
        AgentRequest::AccountGet(params) => {
            let config = resolve_account(state, &params.id)?;
            let view = state
                .list_accounts()
                .into_iter()
                .find(|a| a.id == config.id)
                .ok_or_else(|| anyhow!("account `{}` not found", config.id))?;
            let snapshot = state.cached_snapshot(&config.id);
            let resp = AccountStatusItem {
                account: view,
                snapshot,
            };
            Ok((serde_json::to_value(resp)?, None))
        }
        AgentRequest::AccountsDetect => {
            let (accounts, added) = state.detect_accounts()?;
            let sync = (added > 0).then(|| state.cached_dashboard());
            let resp = DetectResponse { added, accounts };
            Ok((serde_json::to_value(resp)?, sync))
        }
        AgentRequest::AccountToggle(params) => {
            let existing = resolve_account(state, &params.id)?;
            let accounts = state.toggle_account(&existing.id, params.enabled)?;
            let updated = accounts
                .into_iter()
                .find(|a| a.id == existing.id)
                .ok_or_else(|| anyhow!("account `{}` disappeared", existing.id))?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(updated)?, Some(sync)))
        }
        AgentRequest::AccountAdd(params) => {
            let label = params.label.trim().to_string();
            if label.is_empty() {
                bail!("account label cannot be empty");
            }
            if params
                .secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                && !params.provider.supports_manual_secret()
            {
                bail!(
                    "provider `{}` does not accept manual secrets",
                    params.provider.as_str()
                );
            }
            if let Some(budget) = params.monthly_budget_usd
                && (!budget.is_finite() || budget <= 0.0)
            {
                bail!("monthly budget must be a positive finite USD amount");
            }
            if let Some(limit) = params.copilot_custom_limit
                && (!limit.is_finite() || limit <= 0.0)
            {
                bail!("copilot custom limit must be a positive finite number");
            }
            if let Some(ref url) = params.endpoint_override {
                validate_endpoint_override(url)?;
            }
            validate_provider_refresh_policy(params.provider, params.refresh_policy)?;
            let mut notifications = params.notifications;
            if let Some(pct) = notifications.default_threshold_used_pct
                && (!pct.is_finite() || !(1.0..=100.0).contains(&pct))
            {
                bail!("notification threshold must be between 1 and 100");
            }
            validate_bucket_rules(&notifications.bucket_rules)?;
            normalize_and_dedup_bucket_rules(&mut notifications.bucket_rules, params.provider);
            if params.provider != ProviderKind::Aws
                && (!params.aws_categories.is_empty() || params.copy_aws_categories_from.is_some())
            {
                bail!(
                    "AWS categories can only be configured on `aws` accounts (got `{}`)",
                    params.provider.as_str()
                );
            }
            let mut aws_categories = if let Some(ref copy_from) = params.copy_aws_categories_from {
                let source_acc = resolve_account(state, copy_from)?;
                if source_acc.provider != ProviderKind::Aws {
                    bail!(
                        "cannot copy AWS categories from non-AWS account `{}` ({})",
                        source_acc.label,
                        source_acc.provider.as_str()
                    );
                }
                source_acc.aws_categories
            } else {
                Vec::new()
            };
            merge_aws_categories(&mut aws_categories, params.aws_categories);
            validate_aws_categories(&aws_categories)?;
            let (aws_monthly_budget_usd, monthly_budget_usd) =
                if params.provider == ProviderKind::Aws {
                    (params.monthly_budget_usd, None)
                } else {
                    (None, params.monthly_budget_usd)
                };
            let before_ids: std::collections::HashSet<String> =
                state.list_accounts().into_iter().map(|a| a.id).collect();
            let input = AccountInput {
                id: None,
                provider: params.provider,
                label: label.clone(),
                enabled: params.enabled,
                endpoint_override: params.endpoint_override,
                secret_storage: params.secret_storage,
                secret: params.secret,
                aws_profile: params.aws_profile,
                aws_region: params.aws_region,
                aws_monthly_budget_usd,
                aws_categories,
                copilot_plan: params.copilot_plan,
                copilot_custom_limit: params.copilot_custom_limit,
                refresh_policy: params.refresh_policy,
                monthly_budget_usd,
                notifications,
            };
            let views = state.save_account(input)?;
            let created = views
                .iter()
                .find(|v| !before_ids.contains(&v.id))
                .or_else(|| {
                    views
                        .iter()
                        .find(|v| v.provider == params.provider && v.label == label)
                })
                .or_else(|| {
                    (params.provider == ProviderKind::Nous)
                        .then(|| views.iter().find(|v| v.provider == ProviderKind::Nous))
                        .flatten()
                })
                .cloned()
                .ok_or_else(|| anyhow!("saved account could not be located"))?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(created)?, Some(sync)))
        }
        AgentRequest::AccountUpdate(params) => {
            if params.is_empty_patch() {
                bail!("no account fields provided to update");
            }
            let existing = resolve_account(state, &params.id)?;
            if params
                .secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                && !existing.provider.supports_manual_secret()
            {
                bail!(
                    "provider `{}` does not accept manual secrets",
                    existing.provider.as_str()
                );
            }
            let label = match params.label {
                Some(l) => {
                    let trimmed = l.trim().to_string();
                    if trimmed.is_empty() {
                        bail!("account label cannot be empty");
                    }
                    trimmed
                }
                None => existing.label.clone(),
            };
            let enabled = params.enabled.unwrap_or(existing.enabled);
            let endpoint_override = match params.endpoint_override {
                Some(Some(url)) => {
                    validate_endpoint_override(&url)?;
                    Some(url)
                }
                Some(None) => None,
                None => existing.endpoint_override.clone(),
            };
            let aws_profile = params
                .aws_profile
                .unwrap_or_else(|| existing.aws_profile.clone());
            let aws_region = params
                .aws_region
                .unwrap_or_else(|| existing.aws_region.clone());

            let (aws_monthly_budget_usd, monthly_budget_usd) = match params.monthly_budget_usd {
                Some(new_budget) => {
                    if let Some(b) = new_budget
                        && (!b.is_finite() || b <= 0.0)
                    {
                        bail!("monthly budget must be a positive finite USD amount");
                    }
                    if existing.provider == ProviderKind::Aws {
                        (new_budget, None)
                    } else {
                        (existing.aws_monthly_budget_usd, new_budget)
                    }
                }
                None => (existing.aws_monthly_budget_usd, existing.monthly_budget_usd),
            };

            let copilot_plan = params.copilot_plan.unwrap_or(existing.copilot_plan);
            let copilot_custom_limit = match params.copilot_custom_limit {
                Some(Some(limit)) => {
                    if !limit.is_finite() || limit <= 0.0 {
                        bail!("copilot custom limit must be a positive finite number");
                    }
                    Some(limit)
                }
                Some(None) => None,
                None => existing.copilot_custom_limit,
            };
            let refresh_policy = match params.refresh_policy {
                Some(policy) => {
                    validate_provider_refresh_policy(existing.provider, policy)?;
                    policy
                }
                None => existing.refresh_policy,
            };
            let mut notifications = existing.notifications.clone();
            if let Some(notif_enabled) = params.notifications_enabled {
                notifications.enabled = notif_enabled;
            }
            if let Some(threshold) = params.notification_threshold_used_pct {
                if let Some(pct) = threshold
                    && (!pct.is_finite() || !(1.0..=100.0).contains(&pct))
                {
                    bail!("notification threshold must be between 1 and 100");
                }
                notifications.default_threshold_used_pct = threshold;
            }
            if let Some(notify_err) = params.notify_on_error {
                notifications.notify_on_error = notify_err;
            }
            if let Some(notify_reset) = params.notify_on_reset {
                notifications.notify_on_reset = notify_reset;
            }
            if let Some(mut replaced_rules) = params.bucket_rules {
                validate_bucket_rules(&replaced_rules)?;
                normalize_and_dedup_bucket_rules(&mut replaced_rules, existing.provider);
                notifications.bucket_rules = replaced_rules;
            }
            if !params.bucket_rule_upserts.is_empty() {
                let global_default = state.settings().default_notification_threshold_pct;
                for upsert in params.bucket_rule_upserts {
                    if upsert.bucket_key.trim().is_empty() {
                        bail!("bucket rule `bucketKey` cannot be empty");
                    }
                    if let Some(pct) = upsert.threshold_used_pct
                        && (!pct.is_finite() || !(1.0..=100.0).contains(&pct))
                    {
                        bail!(
                            "bucket rule `{}` threshold must be between 1 and 100",
                            upsert.bucket_key
                        );
                    }
                    let canonical_key =
                        canonicalize_bucket_key(&upsert.bucket_key, Some(existing.provider));
                    let existing_pos = notifications
                        .bucket_rules
                        .iter()
                        .position(|r| r.bucket_key.eq_ignore_ascii_case(&canonical_key));
                    let resolved_threshold = upsert
                        .threshold_used_pct
                        .or_else(|| {
                            existing_pos.map(|i| notifications.bucket_rules[i].threshold_used_pct)
                        })
                        .unwrap_or_else(|| {
                            crate::models::default_bucket_threshold_pct(
                                &canonical_key,
                                notifications
                                    .default_threshold_used_pct
                                    .unwrap_or(global_default),
                            )
                        });
                    let mut rule = BucketNotificationRule {
                        bucket_key: upsert.bucket_key,
                        label: upsert.label.unwrap_or_default(),
                        enabled: upsert.enabled,
                        threshold_used_pct: resolved_threshold,
                    };
                    normalize_bucket_rule_for_provider(&mut rule, existing.provider);
                    if let Some(pos) = existing_pos {
                        notifications.bucket_rules[pos] = rule;
                    } else {
                        notifications.bucket_rules.push(rule);
                    }
                }
            }
            if !params.bucket_rule_removals.is_empty() {
                for key in &params.bucket_rule_removals {
                    let canonical = canonicalize_bucket_key(key, Some(existing.provider));
                    notifications.bucket_rules.retain(|r| {
                        !r.bucket_key.eq_ignore_ascii_case(key.trim())
                            && !r.bucket_key.eq_ignore_ascii_case(&canonical)
                    });
                }
            }

            let aws_cat_touched = params.aws_categories.is_some()
                || !params.aws_category_upserts.is_empty()
                || params.copy_aws_categories_from.is_some();
            if aws_cat_touched && existing.provider != ProviderKind::Aws {
                bail!(
                    "AWS categories can only be configured on `aws` accounts (`{}` is `{}`)",
                    existing.label,
                    existing.provider.as_str()
                );
            }
            if params.aws_categories.is_some() && params.copy_aws_categories_from.is_some() {
                bail!(
                    "cannot specify both `awsCategories` and `copyAwsCategoriesFrom` in the same update"
                );
            }

            let mut aws_categories = if let Some(replaced) = params.aws_categories {
                replaced
            } else if let Some(ref copy_from) = params.copy_aws_categories_from {
                let source_acc = resolve_account(state, copy_from)?;
                if source_acc.provider != ProviderKind::Aws {
                    bail!(
                        "cannot copy AWS categories from non-AWS account `{}` ({})",
                        source_acc.label,
                        source_acc.provider.as_str()
                    );
                }
                source_acc.aws_categories
            } else {
                existing.aws_categories.clone()
            };
            if !params.aws_category_upserts.is_empty() {
                merge_aws_categories(&mut aws_categories, params.aws_category_upserts);
            }
            validate_aws_categories(&aws_categories)?;

            let input = AccountInput {
                id: Some(existing.id.clone()),
                provider: existing.provider,
                label,
                enabled,
                endpoint_override,
                secret_storage: params.secret_storage.unwrap_or(existing.secret_storage),
                secret: params.secret,
                aws_profile,
                aws_region,
                aws_monthly_budget_usd,
                aws_categories,
                copilot_plan,
                copilot_custom_limit,
                refresh_policy,
                monthly_budget_usd,
                notifications,
            };
            let views = state.save_account(input)?;
            let updated = views
                .into_iter()
                .find(|v| v.id == existing.id)
                .ok_or_else(|| anyhow!("updated account `{}` disappeared", existing.id))?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(updated)?, Some(sync)))
        }
        AgentRequest::AccountRemove(params) => {
            let existing = resolve_account(state, &params.id)?;
            let remaining = state.remove_account(&existing.id).await?;
            let sync = state.cached_dashboard();
            let resp = RemoveResponse {
                removed: true,
                id: existing.id,
                remaining_accounts: remaining.len(),
            };
            Ok((serde_json::to_value(resp)?, Some(sync)))
        }
        AgentRequest::AccountsReorder(params) => {
            if params.ids.is_empty() {
                bail!("reorder requires at least one account id or label");
            }
            let mut resolved_ids = Vec::with_capacity(params.ids.len());
            let mut seen = std::collections::HashSet::new();
            for selector in &params.ids {
                let acc = resolve_account(state, selector)?;
                if seen.insert(acc.id.clone()) {
                    resolved_ids.push(acc.id);
                }
            }
            let views = state.reorder_accounts(&resolved_ids)?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(views)?, Some(sync)))
        }
        AgentRequest::Insights(params) => {
            let params = params.unwrap_or_default();
            if params.sync {
                let _ = state.sync_local_usage(true).await;
                let _ = state.sync_remote_hosts(true).await;
            } else if source == "direct" {
                // Headless CLI, MCP, and standalone `burnrate serve` without a
                // running GUI still keep local transcripts fresh (never SSH).
                state.ensure_local_usage_fresh().await;
            }
            let report: LocalUsageReport = state.read_local_usage(params.hosts).await;
            Ok((serde_json::to_value(report)?, None))
        }
        AgentRequest::AwsBudget => {
            let usage: AwsBudgetResponse = state.aws_api_usage().into();
            Ok((serde_json::to_value(usage)?, None))
        }
        AgentRequest::AwsProfiles => {
            let resp = AwsProfilesResponse {
                profiles: aws_provider::discover_aws_profiles(),
            };
            Ok((serde_json::to_value(resp)?, None))
        }
        AgentRequest::SettingsGet => {
            let settings = state.settings();
            Ok((serde_json::to_value(settings)?, None))
        }
        AgentRequest::SettingsUpdate(patch) => {
            let open_at_login = patch.open_at_login;
            let prev = state.settings();
            let mut next = prev.clone();
            apply_settings_patch(&mut next, patch)?;
            let saved = state.save_settings(next)?;
            if let Some(enabled) = open_at_login {
                let autostart_res =
                    tokio::task::spawn_blocking(move || autostart::set_enabled(enabled))
                        .await
                        .map_err(|err| anyhow!("autostart task panicked: {err}"))
                        .and_then(|res| res);
                if let Err(err) = autostart_res {
                    let _ = state.save_settings(prev);
                    return Err(err);
                }
            }
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(saved)?, Some(sync)))
        }
        AgentRequest::UpdateCheck(_) | AgentRequest::UpdateInstall(_) => {
            unreachable!("handled in execute_with_effects")
        }
    }
}

async fn run_update_check(channel: UpdateChannel, source: &str) -> Result<UpdateCheckResponse> {
    #[cfg(feature = "updater")]
    {
        let capability = updater::self_update_capability();
        let (can_self_update, install_target, unsupported_reason) = match &capability {
            SelfUpdateCapability::Supported(target) => (
                true,
                Some(target.display_path().display().to_string()),
                None,
            ),
            SelfUpdateCapability::Unsupported { reason } => (false, None, Some(reason.clone())),
        };
        let update = updater::check_for_updates(channel).await?;
        let sha = updater::build_git_sha();
        Ok(UpdateCheckResponse {
            source: source.to_string(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            build_sha: (!sha.is_empty()).then(|| sha.to_string()),
            channel,
            can_self_update,
            install_target,
            unsupported_reason,
            update_available: update.is_some(),
            update,
        })
    }
    #[cfg(not(feature = "updater"))]
    {
        Ok(UpdateCheckResponse {
            source: source.to_string(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            build_sha: None,
            channel,
            can_self_update: false,
            install_target: None,
            unsupported_reason: Some(
                "Self-updater is disabled in this build (compiled without the `updater` feature)."
                    .to_string(),
            ),
            update_available: false,
            update: None,
        })
    }
}

async fn run_update_install(
    channel: UpdateChannel,
    relaunch: bool,
    source: &str,
) -> Result<ExecutionOutcome> {
    #[cfg(feature = "updater")]
    {
        if UPDATE_INSTALL_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            bail!("a Burnrate self-update is already in progress");
        }
        struct ResetGuard;
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                UPDATE_INSTALL_IN_PROGRESS.store(false, Ordering::Release);
            }
        }
        let _guard = ResetGuard;

        let target = match updater::self_update_capability() {
            SelfUpdateCapability::Supported(target) => target,
            SelfUpdateCapability::Unsupported { reason } => {
                bail!("self-update is not supported for this install: {reason}")
            }
        };
        let target_display = target.display_path().display().to_string();
        let current = env!("CARGO_PKG_VERSION").to_string();
        let Some(info) = updater::check_for_updates(channel).await? else {
            let resp = UpdateInstallResponse {
                source: source.to_string(),
                updated: false,
                from_version: current.clone(),
                to_version: current,
                channel,
                install_target: Some(target_display),
                relaunching: false,
                message: "Burnrate is already up to date.".to_string(),
            };
            return Ok(ExecutionOutcome {
                value: serde_json::to_value(resp)?,
                sync_dashboard: None,
                relaunch: None,
            });
        };

        let to_version = info.version.clone();
        let prepared = updater::download_and_install_update(&info, &target, |_| {}).await?;
        let pending_relaunch = if relaunch {
            Some(prepared)
        } else {
            updater::remove_backup_path(&prepared.backup_path);
            None
        };
        let message = if relaunch {
            format!("Installed Burnrate {to_version} at {target_display}; relaunching.")
        } else {
            format!(
                "Installed Burnrate {to_version} at {target_display} (--no-relaunch; restart Burnrate to activate)."
            )
        };
        let resp = UpdateInstallResponse {
            source: source.to_string(),
            updated: true,
            from_version: current,
            to_version,
            channel,
            install_target: Some(target_display),
            relaunching: relaunch,
            message,
        };
        Ok(ExecutionOutcome {
            value: serde_json::to_value(resp)?,
            sync_dashboard: None,
            relaunch: pending_relaunch,
        })
    }
    #[cfg(not(feature = "updater"))]
    {
        let _ = (channel, relaunch, source);
        bail!(
            "self-update is disabled in this build (compiled without the `updater` feature); update via your package manager."
        );
    }
}

fn validate_provider_refresh_policy(provider: ProviderKind, policy: RefreshPolicy) -> Result<()> {
    if provider.is_billable()
        && let RefreshPolicy::Interval { seconds } = policy
        && seconds < AWS_MIN_REFRESH_INTERVAL_SECS
    {
        bail!("AWS refresh interval must be at least {AWS_MIN_REFRESH_INTERVAL_SECS} seconds (5m)");
    }
    if let RefreshPolicy::Interval { seconds } = policy
        && seconds < 60
    {
        bail!("refresh interval must be at least 60 seconds");
    }
    Ok(())
}

fn validate_endpoint_override(raw: &str) -> Result<()> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|err| anyhow!("invalid endpoint URL `{raw}`: {err}"))?;
    match parsed.scheme() {
        "https" => {}
        "http" if matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "::1")) => {}
        _ => {
            bail!("endpoint override must use https:// (or http://localhost for local development)")
        }
    }
    if parsed.host_str().is_none() {
        bail!("endpoint override must include a host");
    }
    Ok(())
}

pub(crate) fn apply_settings_patch(settings: &mut AppSettings, patch: SettingsPatch) -> Result<()> {
    if let Some(v) = patch.hide_from_dock {
        settings.hide_from_dock = v;
    }
    if let Some(v) = patch.start_in_tray {
        settings.start_in_tray = v;
    }
    if let Some(v) = patch.theme {
        settings.theme = v;
    }
    if let Some(v) = patch.update_channel {
        settings.update_channel = v;
    }
    if let Some(v) = patch.local_insights {
        settings.local_insights = v;
    }
    if let Some(v) = patch.default_refresh_secs {
        if v < 60 {
            bail!("defaultRefreshSecs must be at least 60 seconds");
        }
        settings.default_refresh_secs = v;
    }
    if let Some(v) = patch.insights_refresh_secs {
        if v < 60 {
            bail!("insightsRefreshSecs must be at least 60 seconds");
        }
        settings.insights_refresh_secs = v;
    }
    if let Some(v) = patch.sync_remote_hosts {
        settings.sync_remote_hosts = v;
    }
    if let Some(policy) = patch.aws_default_policy {
        settings.aws_default_policy = match policy {
            RefreshPolicy::Interval { seconds } => {
                if seconds < AWS_MIN_REFRESH_INTERVAL_SECS {
                    bail!(
                        "AWS refresh interval must be at least {AWS_MIN_REFRESH_INTERVAL_SECS} seconds (5m)"
                    );
                }
                RefreshPolicy::Interval { seconds }
            }
            other => other,
        };
    }
    if let Some(v) = patch.aws_monthly_request_cap {
        settings.aws_monthly_request_cap = v;
    }
    if let Some(v) = patch.warning_threshold_pct {
        if !v.is_finite() || !(1.0..=99.0).contains(&v) {
            bail!("warningThresholdPct must be between 1 and 99 (remaining %)");
        }
        settings.warning_threshold_pct = v;
    }
    if let Some(v) = patch.critical_threshold_pct {
        if !v.is_finite() || !(0.0..=99.0).contains(&v) {
            bail!("criticalThresholdPct must be between 0 and 99 (remaining %)");
        }
        settings.critical_threshold_pct = v;
    }
    if settings.critical_threshold_pct > settings.warning_threshold_pct {
        settings.critical_threshold_pct = settings.warning_threshold_pct;
    }
    if let Some(v) = patch.notifications_enabled {
        settings.notifications_enabled = v;
    }
    if let Some(v) = patch.default_notification_threshold_pct {
        if !v.is_finite() || !(1.0..=100.0).contains(&v) {
            bail!("defaultNotificationThresholdPct must be between 1 and 100 (used %)");
        }
        settings.default_notification_threshold_pct = v;
    }
    if let Some(v) = patch.notify_on_errors {
        settings.notify_on_errors = v;
    }
    if let Some(v) = patch.notify_on_resets {
        settings.notify_on_resets = v;
    }
    if let Some(v) = patch.auto_check_updates {
        settings.auto_check_updates = v;
    }
    if let Some(v) = patch.auto_install_updates {
        settings.auto_install_updates = v;
    }
    if let Some(v) = patch.menubar_display {
        settings.menubar_display = v;
    }
    if let Some(v) = patch.web_server_enabled {
        settings.web_server_enabled = v;
    }
    if let Some(v) = patch.web_server_bind {
        let ip: std::net::IpAddr = v.trim().parse().map_err(|_| {
            anyhow!("webServerBind must be an IP address such as 127.0.0.1 or 0.0.0.0")
        })?;
        settings.web_server_bind = ip.to_string();
    }
    if let Some(v) = patch.web_server_port {
        if v == 0 {
            bail!("webServerPort must be between 1 and 65535");
        }
        settings.web_server_port = v;
    }
    if let Some(v) = patch.web_server_allow_refresh {
        settings.web_server_allow_refresh = v;
    }
    Ok(())
}

/// Parse a human-friendly refresh policy string (`inherit`, `manual`, `daily`, `weekly`,
/// `5m`, `30m`, `1h`, `24h`, `7d`, or raw seconds like `3600`).
pub(crate) fn parse_refresh_policy(raw: &str) -> Result<RefreshPolicy> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "inherit" | "default" => Ok(RefreshPolicy::Inherit),
        "manual" | "manual-only" | "manual_only" => Ok(RefreshPolicy::ManualOnly),
        "daily" => Ok(RefreshPolicy::Interval { seconds: 86_400 }),
        "weekly" => Ok(RefreshPolicy::Interval { seconds: 604_800 }),
        _ => {
            let seconds = parse_duration_secs(&trimmed)?;
            if seconds < 60 {
                bail!("refresh interval must be at least 60s (got `{raw}`)");
            }
            Ok(RefreshPolicy::Interval { seconds })
        }
    }
}

pub(crate) fn parse_duration_secs(raw: &str) -> Result<u64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(num) = s.strip_suffix('d') {
        let days: u64 = num
            .parse()
            .map_err(|_| anyhow!("invalid duration `{raw}`"))?;
        return days
            .checked_mul(86_400)
            .ok_or_else(|| anyhow!("duration overflow `{raw}`"));
    }
    if let Some(num) = s.strip_suffix('h') {
        let hours: u64 = num
            .parse()
            .map_err(|_| anyhow!("invalid duration `{raw}`"))?;
        return hours
            .checked_mul(3_600)
            .ok_or_else(|| anyhow!("duration overflow `{raw}`"));
    }
    if let Some(num) = s.strip_suffix('m') {
        let mins: u64 = num
            .parse()
            .map_err(|_| anyhow!("invalid duration `{raw}`"))?;
        return mins
            .checked_mul(60)
            .ok_or_else(|| anyhow!("duration overflow `{raw}`"));
    }
    let num = s.strip_suffix('s').unwrap_or(&s);
    num.parse::<u64>()
        .map_err(|_| anyhow!("invalid duration `{raw}` (use e.g. 5m, 1h, 24h, 7d, or seconds)"))
}

/// Parse a `ProviderKind` from kebab-case wire name or alias (e.g. `claude-code`, `openrouter`, `aws`).
pub(crate) fn parse_provider_kind(raw: &str) -> Result<ProviderKind> {
    let normalized = raw.trim().to_ascii_lowercase();
    serde_json::from_value::<ProviderKind>(json!(normalized)).map_err(|_| {
        let valid: Vec<&str> = ProviderKind::ALL.iter().map(|p| p.as_str()).collect();
        anyhow!(
            "unknown provider `{raw}`; valid providers: {}",
            valid.join(", ")
        )
    })
}

fn validate_bucket_rules(rules: &[BucketNotificationRule]) -> Result<()> {
    for rule in rules {
        if rule.bucket_key.trim().is_empty() {
            bail!("bucket rule `bucketKey` cannot be empty");
        }
        if !rule.threshold_used_pct.is_finite() || !(1.0..=100.0).contains(&rule.threshold_used_pct)
        {
            bail!(
                "bucket rule `{}` threshold must be between 1 and 100",
                rule.bucket_key
            );
        }
    }
    Ok(())
}

fn validate_aws_categories(categories: &[AwsCategoryConfig]) -> Result<()> {
    let mut seen_ids = std::collections::HashSet::new();
    for cat in categories {
        let id = cat.id.trim();
        if id.is_empty() {
            bail!("AWS category `id` cannot be empty");
        }
        if !seen_ids.insert(id.to_ascii_lowercase()) {
            bail!("duplicate AWS category id `{id}`");
        }
        if cat.label.trim().is_empty() {
            bail!("AWS category `{id}` label cannot be empty");
        }
        if !id.eq_ignore_ascii_case("all-aws") {
            let (key, values) = match &cat.filter {
                AwsCostFilter::Dimension { key, values }
                | AwsCostFilter::Tag { key, values }
                | AwsCostFilter::CostCategory { key, values } => (key, values),
            };
            if key.trim().is_empty() {
                bail!("AWS category `{id}` filter key cannot be empty");
            }
            if !values.iter().any(|v| !v.trim().is_empty()) {
                bail!("AWS category `{id}` must include at least one non-empty filter value");
            }
        }
    }
    Ok(())
}

fn normalize_and_dedup_bucket_rules(
    rules: &mut Vec<BucketNotificationRule>,
    provider: ProviderKind,
) {
    let mut deduped: Vec<BucketNotificationRule> = Vec::with_capacity(rules.len());
    for mut rule in std::mem::take(rules) {
        normalize_bucket_rule_for_provider(&mut rule, provider);
        if let Some(pos) = deduped
            .iter()
            .position(|existing| existing.bucket_key.eq_ignore_ascii_case(&rule.bucket_key))
        {
            deduped[pos] = rule;
        } else {
            deduped.push(rule);
        }
    }
    *rules = deduped;
}

fn merge_aws_categories(target: &mut Vec<AwsCategoryConfig>, incoming: Vec<AwsCategoryConfig>) {
    for cat in incoming {
        if let Some(pos) = target
            .iter()
            .position(|existing| existing.id.eq_ignore_ascii_case(&cat.id))
        {
            target[pos] = cat;
        } else {
            target.push(cat);
        }
    }
}

fn canonicalize_bucket_key(raw: &str, provider: Option<ProviderKind>) -> String {
    let trimmed = raw.trim();
    if let Some(p) = provider {
        // Direct match against known provider default bucket keys or labels
        for &(key, label) in p.default_notification_buckets() {
            if key.eq_ignore_ascii_case(trimmed) || label.eq_ignore_ascii_case(trimmed) {
                return key.to_string();
            }
        }
        // Ergonomic aliases like `5h` / `7d` / `weekly`
        let lower = trimmed.to_ascii_lowercase();
        match (p, lower.as_str()) {
            (ProviderKind::ClaudeCode, "5h" | "5-hour" | "session") => {
                return "session-5h".to_string();
            }
            (ProviderKind::ClaudeCode, "7d" | "7-day" | "weekly") => return "weekly".to_string(),
            (ProviderKind::Codex, "5h" | "5-hour" | "primary") => {
                return "codex-primary".to_string();
            }
            (ProviderKind::Codex, "7d" | "7-day" | "weekly" | "secondary") => {
                return "codex-secondary".to_string();
            }
            (ProviderKind::Aws, "mtd" | "month-to-date" | "aws") => return "aws-mtd".to_string(),
            (
                ProviderKind::Aws,
                "projected"
                | "forecast"
                | "aws-projected"
                | "projected month (est.)"
                | "month-end forecast"
                | "month-end estimate",
            ) => {
                return "aws-projected".to_string();
            }
            _ => {}
        }
    }
    trimmed.to_string()
}

fn normalize_bucket_rule_for_provider(rule: &mut BucketNotificationRule, provider: ProviderKind) {
    let original_key = rule.bucket_key.clone();
    let canonical = canonicalize_bucket_key(&original_key, Some(provider));
    rule.bucket_key = canonical.clone();
    if rule.label.trim().is_empty()
        || rule.label.eq_ignore_ascii_case(&original_key)
        || rule.label.eq_ignore_ascii_case(&canonical)
    {
        if let Some(&(_, default_label)) = provider
            .default_notification_buckets()
            .iter()
            .find(|&&(k, _)| k.eq_ignore_ascii_case(&canonical))
        {
            rule.label = default_label.to_string();
        } else if rule.label.trim().is_empty() {
            rule.label = canonical;
        }
    }
}

/// Parse an ergonomic CLI per-bucket rule spec into a partial upsert:
/// - `<key>:<pct>` (e.g. `session-5h:85`, `5h:80`, `weekly:90`)
/// - `<key>:off` or `<key>:on` (leaves `threshold_used_pct: None` so existing threshold is preserved)
/// - `<key>:on:<pct>` or `<key>:off:<pct>`
pub(crate) fn parse_bucket_rule_upsert_spec(spec: &str) -> Result<BucketRuleUpsert> {
    let parts: Vec<&str> = spec.split(':').map(str::trim).collect();
    if parts.len() < 2 || parts.len() > 3 || parts[0].is_empty() {
        bail!(
            "invalid --bucket-rule `{spec}`; expected `<bucket>:<pct|on|off>` or `<bucket>:<on|off>:<pct>` (e.g. `session-5h:85` or `weekly:off`)"
        );
    }
    let key = parts[0].to_string();

    let (enabled, threshold) = if parts.len() == 2 {
        match parts[1].to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" => (true, None),
            "off" | "false" | "no" => (false, None),
            raw_num => {
                let pct = raw_num.trim_end_matches('%').parse::<f64>().map_err(|_| {
                    anyhow!("invalid threshold `{raw_num}` in --bucket-rule `{spec}`")
                })?;
                (true, Some(pct))
            }
        }
    } else {
        let enabled = match parts[1].to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" => true,
            "off" | "false" | "no" => false,
            other => bail!("invalid state `{other}` in --bucket-rule `{spec}` (use `on` or `off`)"),
        };
        let pct = parts[2]
            .trim_end_matches('%')
            .parse::<f64>()
            .map_err(|_| anyhow!("invalid threshold `{}` in --bucket-rule `{spec}`", parts[2]))?;
        (enabled, Some(pct))
    };

    if let Some(pct) = threshold
        && (!pct.is_finite() || !(1.0..=100.0).contains(&pct))
    {
        bail!("bucket rule threshold must be between 1 and 100 (got `{spec}`)");
    }

    Ok(BucketRuleUpsert {
        bucket_key: key,
        label: None,
        enabled,
        threshold_used_pct: threshold,
    })
}

/// Parse an ergonomic CLI per-bucket rule spec into a full `BucketNotificationRule`
/// (used by `accounts add`, filling in `default_threshold_pct` when omitted).
pub(crate) fn parse_bucket_rule_spec(
    spec: &str,
    provider: Option<ProviderKind>,
    default_threshold_pct: f64,
) -> Result<BucketNotificationRule> {
    let upsert = parse_bucket_rule_upsert_spec(spec)?;
    let canonical_key = canonicalize_bucket_key(&upsert.bucket_key, provider);
    let threshold = upsert.threshold_used_pct.unwrap_or_else(|| {
        crate::models::default_bucket_threshold_pct(&canonical_key, default_threshold_pct)
    });
    let mut rule = BucketNotificationRule {
        bucket_key: upsert.bucket_key,
        label: String::new(),
        enabled: upsert.enabled,
        threshold_used_pct: threshold,
    };
    if let Some(p) = provider {
        normalize_bucket_rule_for_provider(&mut rule, p);
    } else {
        rule.label = rule.bucket_key.clone();
    }
    Ok(rule)
}

/// Parse an ergonomic CLI AWS `SERVICE` category spec:
/// - `"Bedrock=Amazon Bedrock"` → id `"bedrock"`, label `"Bedrock"`, SERVICE=`"Amazon Bedrock"`
/// - `"All AWS=*"` → id `"all-aws"`, label `"All AWS"`, unfiltered account total
/// - `"Amazon S3"` → id `"amazon-s3"`, label `"Amazon S3"`, SERVICE=`"Amazon S3"`
pub(crate) fn parse_aws_service_category_spec(spec: &str) -> Result<AwsCategoryConfig> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        bail!("AWS category cannot be empty");
    }
    let has_equals = trimmed.contains('=');
    let (label, service) = match trimmed.split_once('=') {
        Some((lbl, svc)) => (lbl.trim(), svc.trim()),
        None => (trimmed, trimmed),
    };
    if label.is_empty() || service.is_empty() {
        bail!(
            "invalid --aws-category `{spec}`; expected `Label=AWS Service Name` (e.g. `Bedrock=Amazon Bedrock`)"
        );
    }
    if service == "*"
        || (!has_equals
            && (label.eq_ignore_ascii_case("all aws") || label.eq_ignore_ascii_case("all")))
    {
        return Ok(AwsCategoryConfig {
            id: "all-aws".to_string(),
            label: label.to_string(),
            enabled: true,
            filter: AwsCostFilter::Dimension {
                key: "SERVICE".to_string(),
                values: Vec::new(),
            },
            group_by: None,
        });
    }
    let mut id: String = label
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while id.contains("--") {
        id = id.replace("--", "-");
    }
    let id = id.trim_matches('-').to_string();
    let id = if id.is_empty() {
        "category".to_string()
    } else if id.eq_ignore_ascii_case("all-aws") {
        // Reserve `all-aws` strictly for the unfiltered account-wide total.
        "all-aws-service".to_string()
    } else {
        id
    };
    let values: Vec<String> = service
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if values.is_empty() {
        bail!("AWS category `{spec}` must specify at least one AWS service name");
    }
    Ok(AwsCategoryConfig {
        id,
        label: label.to_string(),
        enabled: true,
        filter: AwsCostFilter::Dimension {
            key: "SERVICE".to_string(),
            values,
        },
        group_by: None,
    })
}

/// Parse a `CopilotPlan` from wire name (`free`, `pro`, `pro-plus`, `business`, `enterprise`, `custom`).
pub(crate) fn parse_copilot_plan(raw: &str) -> Result<CopilotPlan> {
    let normalized = raw.trim().to_ascii_lowercase().replace('+', "-plus");
    serde_json::from_value::<CopilotPlan>(json!(normalized)).map_err(|_| {
        anyhow!(
            "unknown copilot plan `{raw}`; valid: free, pro, pro-plus, business, enterprise, custom"
        )
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::storage::ConfigStore;

    #[test]
    fn account_patch_round_trips_clear_set_and_unchanged() {
        for (profile, budget) in [
            (None, None),
            (Some(None), Some(None)),
            (Some(Some("dev".to_string())), Some(Some(10.0))),
        ] {
            let update = AccountUpdateParams {
                id: "test".into(),
                aws_profile: profile.clone(),
                monthly_budget_usd: budget,
                ..Default::default()
            };
            let encoded = serde_json::to_vec(&AgentRequest::AccountUpdate(update)).unwrap();
            let AgentRequest::AccountUpdate(decoded) = serde_json::from_slice(&encoded).unwrap()
            else {
                unreachable!()
            };
            assert_eq!(decoded.aws_profile, profile);
            assert_eq!(decoded.monthly_budget_usd, budget);
        }
    }

    fn make_state() -> (tempfile::TempDir, Arc<AppState>) {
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

    #[tokio::test]
    async fn account_crud_and_aws_cost_safety_via_agent_api() {
        let (_dir, state) = make_state();

        // Add AWS account via AgentRequest
        let (created_val, sync) = execute(
            &state,
            AgentRequest::AccountAdd(AccountAddParams {
                provider: ProviderKind::Aws,
                label: "AWS Prod".to_string(),
                enabled: true,
                endpoint_override: None,
                secret_storage: SecretStorageMode::Plaintext,
                secret: None,
                aws_profile: Some("prod".to_string()),
                aws_region: Some("us-east-1".to_string()),
                aws_categories: Vec::new(),
                copy_aws_categories_from: None,
                monthly_budget_usd: Some(250.0),
                copilot_plan: None,
                copilot_custom_limit: None,
                refresh_policy: RefreshPolicy::ManualOnly,
                notifications: AccountNotificationConfig::default(),
            }),
            "test",
        )
        .await
        .unwrap();
        assert!(sync.is_some());
        let created: AccountView = serde_json::from_value(created_val).unwrap();
        assert_eq!(created.label, "AWS Prod");
        assert_eq!(created.aws_monthly_budget_usd, Some(250.0));

        // Force-refreshing billable AWS without force_billable MUST fail safely!
        let err = execute(
            &state,
            AgentRequest::Refresh(RefreshParams {
                account_id: Some(created.id.clone()),
                force_billable: false,
            }),
            "test",
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("--force-billable"));

        // Partial update by label works and updates budget cleanly
        let (updated_val, _) = execute(
            &state,
            AgentRequest::AccountUpdate(AccountUpdateParams {
                id: "AWS Prod".to_string(),
                monthly_budget_usd: Some(Some(500.0)),
                notification_threshold_used_pct: Some(Some(75.0)),
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let updated: AccountView = serde_json::from_value(updated_val).unwrap();
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.aws_monthly_budget_usd, Some(500.0));
        assert_eq!(updated.notifications.default_threshold_used_pct, Some(75.0));

        // Toggle off & remove
        let (toggled_val, _) = execute(
            &state,
            AgentRequest::AccountToggle(AccountToggleParams {
                id: created.id.clone(),
                enabled: false,
            }),
            "test",
        )
        .await
        .unwrap();
        let toggled: AccountView = serde_json::from_value(toggled_val).unwrap();
        assert!(!toggled.enabled);

        let (removed_val, _) = execute(
            &state,
            AgentRequest::AccountRemove(AccountIdParams {
                id: created.id.clone(),
            }),
            "test",
        )
        .await
        .unwrap();
        let removed: RemoveResponse = serde_json::from_value(removed_val).unwrap();
        assert!(removed.removed);
        assert_eq!(removed.remaining_accounts, 0);
    }

    #[tokio::test]
    async fn settings_patch_validates_and_persists() {
        let (_dir, state) = make_state();

        // Rejects sub-minute default refresh
        let err = execute(
            &state,
            AgentRequest::SettingsUpdate(SettingsPatch {
                default_refresh_secs: Some(30),
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("60"));

        // Rejects sub-5m AWS default interval
        let err = execute(
            &state,
            AgentRequest::SettingsUpdate(SettingsPatch {
                aws_default_policy: Some(RefreshPolicy::Interval { seconds: 120 }),
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("300"));

        // Valid patch updates cleanly
        let (val, _) = execute(
            &state,
            AgentRequest::SettingsUpdate(SettingsPatch {
                default_refresh_secs: Some(600),
                aws_monthly_request_cap: Some(40),
                notifications_enabled: Some(false),
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let saved: AppSettings = serde_json::from_value(val).unwrap();
        assert_eq!(saved.default_refresh_secs, 600);
        assert_eq!(saved.aws_monthly_request_cap, 40);
        assert!(!saved.notifications_enabled);
    }

    #[test]
    fn parses_refresh_policies_and_providers() {
        assert_eq!(
            parse_refresh_policy("inherit").unwrap(),
            RefreshPolicy::Inherit
        );
        assert_eq!(
            parse_refresh_policy("manual").unwrap(),
            RefreshPolicy::ManualOnly
        );
        assert_eq!(
            parse_refresh_policy("daily").unwrap(),
            RefreshPolicy::Interval { seconds: 86_400 }
        );
        assert_eq!(
            parse_refresh_policy("30m").unwrap(),
            RefreshPolicy::Interval { seconds: 1800 }
        );
        assert!(parse_refresh_policy("10s").is_err());

        assert_eq!(
            parse_provider_kind("claude-code").unwrap(),
            ProviderKind::ClaudeCode
        );
        assert_eq!(
            parse_provider_kind("openrouter").unwrap(),
            ProviderKind::OpenRouter
        );
        assert!(parse_provider_kind("nope").is_err());
    }

    #[tokio::test]
    async fn reorder_resolves_labels_and_bucket_rules_and_aws_categories_copy() {
        let (_dir, state) = make_state();

        let (aws1_val, _) = execute(
            &state,
            AgentRequest::AccountAdd(AccountAddParams {
                provider: ProviderKind::Aws,
                label: "AWS Personal".to_string(),
                enabled: true,
                endpoint_override: None,
                secret_storage: SecretStorageMode::Plaintext,
                secret: None,
                aws_profile: Some("personal".to_string()),
                aws_region: Some("us-west-1".to_string()),
                aws_categories: vec![
                    parse_aws_service_category_spec("All AWS=*").unwrap(),
                    parse_aws_service_category_spec("Bedrock=Amazon Bedrock").unwrap(),
                ],
                copy_aws_categories_from: None,
                monthly_budget_usd: Some(150.0),
                copilot_plan: None,
                copilot_custom_limit: None,
                refresh_policy: RefreshPolicy::Interval { seconds: 86_400 },
                notifications: AccountNotificationConfig::default(),
            }),
            "test",
        )
        .await
        .unwrap();
        let aws1: AccountView = serde_json::from_value(aws1_val).unwrap();
        assert_eq!(aws1.aws_categories.len(), 2);

        let (aws2_val, _) = execute(
            &state,
            AgentRequest::AccountAdd(AccountAddParams {
                provider: ProviderKind::Aws,
                label: "AWS Work".to_string(),
                enabled: true,
                endpoint_override: None,
                secret_storage: SecretStorageMode::Plaintext,
                secret: None,
                aws_profile: Some("work".to_string()),
                aws_region: None,
                aws_categories: Vec::new(),
                copy_aws_categories_from: Some("AWS Personal".to_string()),
                monthly_budget_usd: None,
                copilot_plan: None,
                copilot_custom_limit: None,
                refresh_policy: RefreshPolicy::Interval { seconds: 86_400 },
                notifications: AccountNotificationConfig::default(),
            }),
            "test",
        )
        .await
        .unwrap();
        let aws2: AccountView = serde_json::from_value(aws2_val).unwrap();
        assert_eq!(aws2.aws_categories.len(), 2);
        assert_eq!(aws2.aws_categories[1].label, "Bedrock");

        let (claude_val, _) = execute(
            &state,
            AgentRequest::AccountAdd(AccountAddParams {
                provider: ProviderKind::ClaudeCode,
                label: "Claude Work".to_string(),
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
            "test",
        )
        .await
        .unwrap();
        let claude: AccountView = serde_json::from_value(claude_val).unwrap();

        // Update per-bucket notification rules by label & shorthand key (`5h:85`, `weekly:75`)
        let rule_5h = parse_bucket_rule_upsert_spec("5h:85").unwrap();
        let rule_wk = parse_bucket_rule_upsert_spec("weekly:75").unwrap();
        let (updated_val, _) = execute(
            &state,
            AgentRequest::AccountUpdate(AccountUpdateParams {
                id: "Claude Work".to_string(),
                bucket_rule_upserts: vec![rule_5h, rule_wk],
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let updated: AccountView = serde_json::from_value(updated_val).unwrap();
        assert_eq!(updated.notifications.bucket_rules.len(), 2);
        assert_eq!(
            updated.notifications.bucket_rules[0].bucket_key,
            "session-5h"
        );
        assert_eq!(updated.notifications.bucket_rules[0].label, "5-hour");
        assert!((updated.notifications.bucket_rules[0].threshold_used_pct - 85.0).abs() < 0.01);
        assert!((updated.notifications.bucket_rules[1].threshold_used_pct - 75.0).abs() < 0.01);

        // Toggling `weekly:off` without a threshold preserves the existing 75% threshold!
        let (toggled_wk_val, _) = execute(
            &state,
            AgentRequest::AccountUpdate(AccountUpdateParams {
                id: "Claude Work".to_string(),
                bucket_rule_upserts: vec![parse_bucket_rule_upsert_spec("weekly:off").unwrap()],
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let toggled_wk: AccountView = serde_json::from_value(toggled_wk_val).unwrap();
        assert!(!toggled_wk.notifications.bucket_rules[1].enabled);
        assert!((toggled_wk.notifications.bucket_rules[1].threshold_used_pct - 75.0).abs() < 0.01);

        // Remove one bucket rule
        let (cleared_val, _) = execute(
            &state,
            AgentRequest::AccountUpdate(AccountUpdateParams {
                id: claude.id.clone(),
                bucket_rule_removals: vec!["weekly".to_string()],
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let cleared: AccountView = serde_json::from_value(cleared_val).unwrap();
        assert_eq!(cleared.notifications.bucket_rules.len(), 1);

        // Empty reorder list is rejected directly by agent_api
        assert!(
            execute(
                &state,
                AgentRequest::AccountsReorder(AccountsReorderParams { ids: vec![] }),
                "test",
            )
            .await
            .is_err()
        );

        // Invalid AWS category specs & non-AWS category updates are rejected
        assert!(parse_aws_service_category_spec("Empty=,,,").is_err());
        assert_ne!(
            parse_aws_service_category_spec("All AWS=Amazon Bedrock")
                .unwrap()
                .id,
            "all-aws"
        );
        assert!(
            execute(
                &state,
                AgentRequest::AccountUpdate(AccountUpdateParams {
                    id: claude.id.clone(),
                    copy_aws_categories_from: Some("AWS Personal".to_string()),
                    ..Default::default()
                }),
                "test",
            )
            .await
            .is_err()
        );

        // Reorder by human labels instead of raw IDs (with duplicates collapsed)!
        let (reordered_val, _) = execute(
            &state,
            AgentRequest::AccountsReorder(AccountsReorderParams {
                ids: vec![
                    "Claude Work".to_string(),
                    "Claude Work".to_string(),
                    "AWS Work".to_string(),
                ],
            }),
            "test",
        )
        .await
        .unwrap();
        let reordered: Vec<AccountView> = serde_json::from_value(reordered_val).unwrap();
        assert_eq!(reordered[0].id, claude.id);
        assert_eq!(reordered[1].id, aws2.id);
        assert_eq!(reordered[2].id, aws1.id);

        // AWS `projected` / `forecast` bucket aliases canonicalize to `aws-projected`
        // and preserve its 100% default threshold when toggled without an explicit percentage.
        assert_eq!(
            canonicalize_bucket_key("projected", Some(ProviderKind::Aws)),
            "aws-projected"
        );
        assert_eq!(
            canonicalize_bucket_key("forecast", Some(ProviderKind::Aws)),
            "aws-projected"
        );
        assert_eq!(
            canonicalize_bucket_key("Projected month (est.)", Some(ProviderKind::Aws)),
            "aws-projected"
        );
        assert_eq!(
            canonicalize_bucket_key("month-end forecast", Some(ProviderKind::Aws)),
            "aws-projected"
        );
        let add_rule =
            parse_bucket_rule_spec("forecast:off", Some(ProviderKind::Aws), 80.0).unwrap();
        assert_eq!(add_rule.bucket_key, "aws-projected");
        assert!(!add_rule.enabled);
        assert!((add_rule.threshold_used_pct - 100.0).abs() < 0.01);
        let (aws_rule_val, _) = execute(
            &state,
            AgentRequest::AccountUpdate(AccountUpdateParams {
                id: aws2.id.clone(),
                bucket_rule_upserts: vec![parse_bucket_rule_upsert_spec("forecast:off").unwrap()],
                ..Default::default()
            }),
            "test",
        )
        .await
        .unwrap();
        let aws_updated: AccountView = serde_json::from_value(aws_rule_val).unwrap();
        assert_eq!(aws_updated.notifications.bucket_rules.len(), 1);
        assert_eq!(
            aws_updated.notifications.bucket_rules[0].bucket_key,
            "aws-projected"
        );
        assert!(!aws_updated.notifications.bucket_rules[0].enabled);
        assert!(
            (aws_updated.notifications.bucket_rules[0].threshold_used_pct - 100.0).abs() < 0.01
        );
    }

    #[test]
    fn insights_request_serde_preserves_legacy_and_filtered_wire_shapes() {
        let legacy: AgentRequest = serde_json::from_str(r#"{"method":"insights"}"#).unwrap();
        assert!(matches!(legacy, AgentRequest::Insights(None)));

        let explicit_null: AgentRequest =
            serde_json::from_str(r#"{"method":"insights","params":null}"#).unwrap();
        assert!(matches!(explicit_null, AgentRequest::Insights(None)));

        let filtered: AgentRequest = serde_json::from_str(
            r#"{"method":"insights","params":{"hosts":["hal9000"],"sync":true}}"#,
        )
        .unwrap();
        match filtered {
            AgentRequest::Insights(Some(params)) => {
                assert_eq!(params.hosts, vec!["hal9000".to_string()]);
                assert!(params.sync);
            }
            other => panic!("expected filtered Insights request, got {other:?}"),
        }
    }
}
