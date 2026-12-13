//! Unified, GUI-independent command and JSON API layer shared by the
//! `burnrate` CLI, local Unix-socket IPC bridge, and optional `burnrate mcp` server.
//!
//! Enforces Burnrate's core invariants identically across all surfaces:
//! - Never exposes raw secrets (`AccountView` only reports `hasSecret: bool`).
//! - Never polls billable AWS Cost Explorer accounts without explicit opt-in
//!   (`forceBillable: true`), while still enforcing the hard monthly API cap.
//! - Supports partial account & settings patches without clobbering other fields.

use std::{fmt, sync::Arc};

use anyhow::{Result, anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    models::{
        AWS_MIN_REFRESH_INTERVAL_SECS, AccountConfig, AccountInput, AccountNotificationConfig,
        AccountView, AppSettings, AwsApiUsageStats, CopilotPlan, DashboardState, LocalUsageReport,
        MenuBarDisplay, ProviderKind, RefreshPolicy, SecretStorageMode, SnapshotStatus,
        ThemePreference, TraySummary, UpdateChannel, UsageBucketSnapshot, UsageSnapshot,
    },
    providers::FetchMode,
    state::AppState,
};

/// Wire-level request dispatched over local IPC or executed directly in-process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub(crate) enum AgentRequest {
    Status(StatusParams),
    Alerts(AlertsParams),
    Refresh(RefreshParams),
    AccountsList,
    AccountGet(AccountIdParams),
    AccountsDetect,
    AccountToggle(AccountToggleParams),
    AccountAdd(AccountAddParams),
    AccountUpdate(AccountUpdateParams),
    AccountRemove(AccountIdParams),
    AccountsReorder(AccountsReorderParams),
    Insights,
    AwsBudget,
    SettingsGet,
    SettingsUpdate(SettingsPatch),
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
            .field("monthly_budget_usd", &self.monthly_budget_usd)
            .field("copilot_plan", &self.copilot_plan)
            .field("copilot_custom_limit", &self.copilot_custom_limit)
            .field("refresh_policy", &self.refresh_policy)
            .field("notifications", &self.notifications)
            .finish()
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
    #[serde(default)]
    pub aws_profile: Option<Option<String>>,
    #[serde(default)]
    pub aws_region: Option<Option<String>>,
    #[serde(default)]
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
            && self.monthly_budget_usd.is_none()
            && self.copilot_plan.is_none()
            && self.copilot_custom_limit.is_none()
            && self.refresh_policy.is_none()
            && self.notifications_enabled.is_none()
            && self.notification_threshold_used_pct.is_none()
            && self.notify_on_error.is_none()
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
    pub auto_check_updates: Option<bool>,
    #[serde(default)]
    pub auto_install_updates: Option<bool>,
    #[serde(default)]
    pub menubar_display: Option<MenuBarDisplay>,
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

/// Execute an `AgentRequest` directly against `state`, returning JSON output and an
/// optional updated `DashboardState` when the GUI shell should sync immediately.
pub(crate) async fn execute(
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
            if let Some(pct) = params.notifications.default_threshold_used_pct
                && (!pct.is_finite() || !(1.0..=100.0).contains(&pct))
            {
                bail!("notification threshold must be between 1 and 100");
            }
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
                aws_categories: Vec::new(),
                copilot_plan: params.copilot_plan,
                copilot_custom_limit: params.copilot_custom_limit,
                refresh_policy: params.refresh_policy,
                monthly_budget_usd,
                notifications: params.notifications,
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
                aws_categories: existing.aws_categories.clone(),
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
            let views = state.reorder_accounts(&params.ids)?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(views)?, Some(sync)))
        }
        AgentRequest::Insights => {
            let report: LocalUsageReport = state.local_usage().await;
            Ok((serde_json::to_value(report)?, None))
        }
        AgentRequest::AwsBudget => {
            let usage: AwsBudgetResponse = state.aws_api_usage().into();
            Ok((serde_json::to_value(usage)?, None))
        }
        AgentRequest::SettingsGet => {
            let settings = state.settings();
            Ok((serde_json::to_value(settings)?, None))
        }
        AgentRequest::SettingsUpdate(patch) => {
            let mut next = state.settings();
            apply_settings_patch(&mut next, patch)?;
            let saved = state.save_settings(next)?;
            let sync = state.cached_dashboard();
            Ok((serde_json::to_value(saved)?, Some(sync)))
        }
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
    if let Some(v) = patch.auto_check_updates {
        settings.auto_check_updates = v;
    }
    if let Some(v) = patch.auto_install_updates {
        settings.auto_install_updates = v;
    }
    if let Some(v) = patch.menubar_display {
        settings.menubar_display = v;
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
}
