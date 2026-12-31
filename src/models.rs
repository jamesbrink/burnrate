use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Cost Explorer API price per paginated request (USD).
pub const AWS_COST_PER_REQUEST_USD: f64 = 0.01;

/// Hard minimum automatic polling interval for billable AWS Cost Explorer accounts
/// (5 minutes), allowing power users to configure 15m/30m/1h/daily/weekly intervals
/// with live monthly cost estimates while preventing sub-minute polling loops.
pub const AWS_MIN_REFRESH_INTERVAL_SECS: u64 = 300;

/// Default automatic polling interval for AWS Cost Explorer accounts (Daily / 24h).
pub const AWS_DEFAULT_REFRESH_SECS: u64 = 86_400;

/// Estimate monthly AWS Cost Explorer API requests and USD cost for a given
/// refresh policy and per-fetch request count (assuming a 30-day month).
pub fn estimate_aws_monthly_cost(policy: RefreshPolicy, requests_per_fetch: u32) -> (u32, f64) {
    match policy {
        RefreshPolicy::Interval { seconds } => {
            let effective_secs = seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS) as f64;
            let fetches_per_month = (30.0 * 86_400.0) / effective_secs;
            let reqs = (fetches_per_month * f64::from(requests_per_fetch.max(1))).round() as u32;
            let usd = f64::from(reqs) * AWS_COST_PER_REQUEST_USD;
            (reqs, usd)
        }
        RefreshPolicy::ManualOnly | RefreshPolicy::Inherit => (0, 0.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    ClaudeCode,
    Codex,
    Antigravity,
    Copilot,
    Nous,
    #[serde(rename = "openrouter", alias = "open-router")]
    OpenRouter,
    Runpod,
    Aws,
    #[serde(rename = "deepseek", alias = "deep-seek")]
    DeepSeek,
    AnthropicApi,
    #[serde(rename = "openai-api", alias = "open-ai-api")]
    OpenAiApi,
    GeminiCli,
    Pi,
    Omp,
    #[serde(rename = "opencode", alias = "open-code")]
    OpenCode,
    Cline,
    RooCode,
    #[serde(rename = "openclaw", alias = "open-claw")]
    OpenClaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderCategory {
    QuotaHarness,
    CloudAndApi,
    LocalHarness,
}

impl ProviderKind {
    pub const ALL: &'static [Self] = &[
        Self::ClaudeCode,
        Self::Codex,
        Self::Antigravity,
        Self::Copilot,
        Self::Nous,
        Self::OpenRouter,
        Self::Runpod,
        Self::DeepSeek,
        Self::AnthropicApi,
        Self::OpenAiApi,
        Self::Aws,
        Self::GeminiCli,
        Self::Pi,
        Self::Omp,
        Self::OpenCode,
        Self::Cline,
        Self::RooCode,
        Self::OpenClaw,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Copilot => "copilot",
            Self::Nous => "nous",
            Self::OpenRouter => "openrouter",
            Self::Runpod => "runpod",
            Self::Aws => "aws",
            Self::DeepSeek => "deepseek",
            Self::AnthropicApi => "anthropic-api",
            Self::OpenAiApi => "openai-api",
            Self::GeminiCli => "gemini-cli",
            Self::Pi => "pi",
            Self::Omp => "omp",
            Self::OpenCode => "opencode",
            Self::Cline => "cline",
            Self::RooCode => "roo-code",
            Self::OpenClaw => "openclaw",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Copilot => "GitHub Copilot",
            Self::Nous => "Nous Portal",
            Self::OpenRouter => "OpenRouter",
            Self::Runpod => "Runpod",
            Self::Aws => "AWS Cost Explorer",
            Self::DeepSeek => "DeepSeek",
            Self::AnthropicApi => "Anthropic API",
            Self::OpenAiApi => "OpenAI API",
            Self::GeminiCli => "Gemini CLI",
            Self::Pi => "Pi",
            Self::Omp => "OMP",
            Self::OpenCode => "OpenCode",
            Self::Cline => "Cline",
            Self::RooCode => "Roo Code",
            Self::OpenClaw => "OpenClaw",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            Self::ClaudeCode => "CC",
            Self::Codex => "CX",
            Self::Antigravity => "AG",
            Self::Copilot => "GH",
            Self::Nous => "NS",
            Self::OpenRouter => "OR",
            Self::Runpod => "RP",
            Self::Aws => "AWS",
            Self::DeepSeek => "DS",
            Self::AnthropicApi => "AN",
            Self::OpenAiApi => "OA",
            Self::GeminiCli => "GM",
            Self::Pi => "PI",
            Self::Omp => "OMP",
            Self::OpenCode => "OC",
            Self::Cline => "CL",
            Self::RooCode => "ROO",
            Self::OpenClaw => "CLW",
        }
    }

    pub fn category(self) -> ProviderCategory {
        match self {
            Self::ClaudeCode | Self::Codex | Self::Antigravity | Self::Copilot | Self::Nous => {
                ProviderCategory::QuotaHarness
            }
            Self::OpenRouter
            | Self::Runpod
            | Self::Aws
            | Self::DeepSeek
            | Self::AnthropicApi
            | Self::OpenAiApi => ProviderCategory::CloudAndApi,
            Self::GeminiCli
            | Self::Pi
            | Self::Omp
            | Self::OpenCode
            | Self::Cline
            | Self::RooCode
            | Self::OpenClaw => ProviderCategory::LocalHarness,
        }
    }

    /// True for providers whose usage API charges money per request (AWS Cost Explorer).
    pub fn is_billable(self) -> bool {
        matches!(self, Self::Aws)
    }

    pub fn is_local_harness(self) -> bool {
        self.category() == ProviderCategory::LocalHarness
    }

    pub fn supports_browser_login(self) -> bool {
        matches!(self, Self::ClaudeCode | Self::Codex | Self::Antigravity)
    }

    pub fn supports_device_login(self) -> bool {
        matches!(self, Self::Codex)
    }

    pub fn supports_manual_secret(self) -> bool {
        matches!(
            self,
            Self::ClaudeCode
                | Self::Codex
                | Self::Copilot
                | Self::OpenRouter
                | Self::Runpod
                | Self::DeepSeek
                | Self::AnthropicApi
                | Self::OpenAiApi
        )
    }

    pub fn supports_monthly_budget(self) -> bool {
        matches!(self, Self::Aws | Self::AnthropicApi | Self::OpenAiApi) || self.is_local_harness()
    }

    pub fn default_notification_buckets(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::ClaudeCode => &[("session-5h", "5-hour"), ("weekly", "Weekly")],
            Self::Codex => &[("codex-primary", "5-hour"), ("codex-secondary", "Weekly")],
            Self::Antigravity => &[
                ("gemini-5h", "Gemini · 5-hour"),
                ("gemini-weekly", "Gemini · Weekly"),
                ("3p-weekly", "Claude / GPT · Weekly"),
            ],
            Self::Copilot => &[("copilot-premium-mtd", "Premium requests")],
            Self::Nous => &[("subscription-credits", "Subscription credits")],
            Self::OpenRouter => &[("credits", "Credits")],
            Self::Aws => &[
                ("aws-mtd", "AWS month-to-date"),
                ("aws-projected", "Projected month"),
            ],
            // Unbounded balance-only providers only get per-bucket rules when a
            // live bounded limit bucket (e.g. Runpod spend limit) is present.
            Self::Runpod | Self::DeepSeek => &[],
            Self::AnthropicApi => &[("anthropic-mtd", "API month-to-date")],
            Self::OpenAiApi => &[("openai-mtd", "API month-to-date")],
            Self::GeminiCli
            | Self::Pi
            | Self::Omp
            | Self::OpenCode
            | Self::Cline
            | Self::RooCode
            | Self::OpenClaw => &[("local-mtd", "Month-to-date (local)")],
        }
    }

    pub fn secret_hint(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Long-lived token (`claude setup-token` / sk-ant-oat01-...)",
            Self::Codex => "Codex access token or API key (optional if CLI signed in)",
            Self::Copilot => "GitHub classic PAT with user/billing scope (optional)",
            Self::OpenRouter => "OpenRouter API key (sk-or-...)",
            Self::Runpod => "Runpod API key",
            Self::DeepSeek => "DeepSeek API key (sk-...)",
            Self::AnthropicApi => "Anthropic Admin API key (sk-ant-admin-...)",
            Self::OpenAiApi => "OpenAI Admin API key (sk-admin-...)",
            _ => "Not used",
        }
    }

    pub fn effective_refresh_policy(
        self,
        account_policy: RefreshPolicy,
        settings: &AppSettings,
    ) -> RefreshPolicy {
        let resolved = match account_policy {
            RefreshPolicy::Inherit => {
                if self.is_billable() {
                    match settings.aws_default_policy {
                        RefreshPolicy::Inherit => default_aws_policy(),
                        other => other,
                    }
                } else if self.is_local_harness() {
                    RefreshPolicy::Interval {
                        seconds: settings.insights_refresh_secs.max(60),
                    }
                } else {
                    RefreshPolicy::Interval {
                        seconds: settings.default_refresh_secs.max(60),
                    }
                }
            }
            other => other,
        };
        if self.is_billable() {
            match resolved {
                RefreshPolicy::Interval { seconds } => RefreshPolicy::Interval {
                    seconds: seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS),
                },
                other => other,
            }
        } else {
            resolved
        }
    }
}

/// Controls when an account is allowed to poll its provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum RefreshPolicy {
    /// Use the global default for this provider class (Daily 24h for AWS, default interval otherwise).
    #[default]
    Inherit,
    /// Never poll automatically in the background or on startup; only fetch when the user clicks Fetch.
    ManualOnly,
    /// Poll at most once every `seconds`.
    Interval { seconds: u64 },
}

impl RefreshPolicy {
    pub fn label(self) -> String {
        match self {
            Self::Inherit => "Default".to_string(),
            Self::ManualOnly => "Manual only".to_string(),
            Self::Interval { seconds: 86_400 } => "Daily (24h)".to_string(),
            Self::Interval { seconds: 604_800 } => "Weekly (7d)".to_string(),
            Self::Interval { seconds } => format!("Every {}", format_duration_short(seconds)),
        }
    }
}

pub fn format_duration_short(seconds: u64) -> String {
    if seconds.is_multiple_of(86_400) && seconds >= 86_400 {
        let d = seconds / 86_400;
        if d == 1 {
            "24h".to_string()
        } else {
            format!("{d}d")
        }
    } else if seconds.is_multiple_of(3_600) && seconds >= 3_600 {
        format!("{}h", seconds / 3_600)
    } else if seconds.is_multiple_of(60) && seconds >= 60 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

impl ThemePreference {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// GitHub Copilot subscription tier, which determines the monthly premium
/// request allowance. `Custom` defers to the account's `copilot_custom_limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopilotPlan {
    Free,
    Pro,
    ProPlus,
    Business,
    Enterprise,
    Custom,
}

impl CopilotPlan {
    pub const ALL: &'static [Self] = &[
        Self::Free,
        Self::Pro,
        Self::ProPlus,
        Self::Business,
        Self::Enterprise,
        Self::Custom,
    ];

    pub fn monthly_limit(self) -> Option<f64> {
        match self {
            Self::Free => Some(50.0),
            Self::Pro | Self::Business => Some(300.0),
            Self::ProPlus => Some(1500.0),
            Self::Enterprise => Some(1000.0),
            Self::Custom => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Pro => "Pro",
            Self::ProPlus => "Pro+",
            Self::Business => "Business",
            Self::Enterprise => "Enterprise",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretStorageMode {
    Keyring,
    Plaintext,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MenuBarDisplay {
    IconOnly,
    #[default]
    StatusBadge,
    WorstQuota,
}

impl MenuBarDisplay {
    pub fn label(self) -> &'static str {
        match self {
            Self::IconOnly => "Icon only",
            Self::StatusBadge => "Status alerts",
            Self::WorstQuota => "Worst quota",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

impl UpdateChannel {
    #[cfg_attr(not(feature = "updater"), allow(dead_code))]
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default = "default_true")]
    pub hide_from_dock: bool,
    #[serde(default = "default_true")]
    pub start_in_tray: bool,
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub update_channel: UpdateChannel,
    #[serde(default = "default_tray_scale")]
    pub tray_scale: f64,
    #[serde(default = "default_true")]
    pub local_insights: bool,
    /// Global refresh interval (seconds) for free/quota providers. Default: 5 min.
    #[serde(default = "default_refresh_secs")]
    pub default_refresh_secs: u64,
    /// Refresh interval (seconds) for scriber local usage insights. Default: 10 min.
    #[serde(default = "default_insights_refresh_secs")]
    pub insights_refresh_secs: u64,
    /// Also sync `auto_sync: true` SSH remotes configured in `~/.scriber/remotes.json`. Default: true.
    #[serde(default = "default_true")]
    pub sync_remote_hosts: bool,
    /// Default refresh policy for billable AWS Cost Explorer accounts. Default: Daily (24h).
    #[serde(default = "default_aws_policy")]
    pub aws_default_policy: RefreshPolicy,
    /// Hard monthly cap on billable AWS Cost Explorer API requests across all AWS accounts.
    /// Default: 60 requests/month ($0.60 max). Set to 0 to disable the cap.
    #[serde(default = "default_aws_monthly_cap")]
    pub aws_monthly_request_cap: u32,
    /// Remaining-quota percentage at or below which status becomes Warning. Default: 20%.
    #[serde(default = "default_warning_threshold")]
    pub warning_threshold_pct: f64,
    /// Remaining-quota percentage at or below which status becomes Exhausted/Critical. Default: 5%.
    #[serde(default = "default_critical_threshold")]
    pub critical_threshold_pct: f64,
    /// Master global switch for desktop threshold & error notifications. Default: true.
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    /// Default usage percentage (`1..=100`, e.g. 80% used) that triggers a notification.
    #[serde(default = "default_notification_threshold_pct")]
    pub default_notification_threshold_pct: f64,
    /// Global switch for notifying when an account session expires or errors. Default: true.
    #[serde(default = "default_true")]
    pub notify_on_errors: bool,
    /// Global switch for notifying when a quota window resets (scheduled or early). Default: true.
    #[serde(default = "default_true")]
    pub notify_on_resets: bool,
    /// Whether to automatically check GitHub Releases for updates on launch. Default: true.
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Whether to automatically download, install, and relaunch when an update is available. Default: true.
    #[serde(default = "default_true")]
    pub auto_install_updates: bool,
    /// What to display next to the menu-bar icon (macOS). Default: StatusBadge.
    #[serde(default)]
    pub menubar_display: MenuBarDisplay,
    /// Whether the menu-bar popover opens in its compact layout. Default: false.
    #[serde(default)]
    pub compact_hud: bool,
    /// Serve the lightweight mobile web view from inside the app. Default: off.
    #[serde(default)]
    pub web_server_enabled: bool,
    /// IP address the web view listens on. `127.0.0.1` is this device only.
    #[serde(default = "default_web_server_bind")]
    pub web_server_bind: String,
    #[serde(default = "default_web_server_port")]
    pub web_server_port: u16,
    /// Let the web view refresh free providers (billable AWS is never polled).
    #[serde(default = "default_true")]
    pub web_server_allow_refresh: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hide_from_dock: true,
            start_in_tray: true,
            theme: ThemePreference::System,
            update_channel: UpdateChannel::Stable,
            tray_scale: default_tray_scale(),
            local_insights: true,
            default_refresh_secs: default_refresh_secs(),
            insights_refresh_secs: default_insights_refresh_secs(),
            sync_remote_hosts: true,
            aws_default_policy: default_aws_policy(),
            aws_monthly_request_cap: default_aws_monthly_cap(),
            warning_threshold_pct: default_warning_threshold(),
            critical_threshold_pct: default_critical_threshold(),
            notifications_enabled: true,
            default_notification_threshold_pct: default_notification_threshold_pct(),
            notify_on_errors: true,
            notify_on_resets: true,
            auto_check_updates: true,
            auto_install_updates: true,
            menubar_display: MenuBarDisplay::default(),
            compact_hud: false,
            web_server_enabled: false,
            web_server_bind: default_web_server_bind(),
            web_server_port: default_web_server_port(),
            web_server_allow_refresh: true,
        }
    }
}

/// Per-quota-type (bucket/window) notification threshold override for an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BucketNotificationRule {
    /// Matches `UsageBucketSnapshot.id`, `window`, or `label` (case-insensitive).
    pub bucket_key: String,
    /// Display label shown in the Accounts UI (e.g., `"5-hour"`, `"Weekly"`).
    pub label: String,
    /// Whether notifications are enabled for this specific quota type.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Usage percentage (`1..=100`, e.g., `80.0`) at or above which to notify.
    #[serde(default = "default_notification_threshold_pct")]
    pub threshold_used_pct: f64,
}

/// Per-account notification preferences (account toggle, optional threshold override,
/// error toggle, and per-quota-type rules such as 5-hour vs Weekly).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountNotificationConfig {
    /// Per-account master switch (effective when global notifications are enabled).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional per-account default usage % threshold (`None` inherits Settings default).
    #[serde(default)]
    pub default_threshold_used_pct: Option<f64>,
    /// Notify when this account enters an Error state (e.g. session expired).
    #[serde(default = "default_true")]
    pub notify_on_error: bool,
    /// Notify when a quota window on this account resets (scheduled or early).
    #[serde(default = "default_true")]
    pub notify_on_reset: bool,
    /// Per-bucket / per-window rules (e.g., 5-hour, Weekly, Credits, model buckets).
    #[serde(default)]
    pub bucket_rules: Vec<BucketNotificationRule>,
}

impl Default for AccountNotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_threshold_used_pct: None,
            notify_on_error: true,
            notify_on_reset: true,
            bucket_rules: Vec::new(),
        }
    }
}

/// Returns the default usage-percentage notification threshold for a given
/// bucket key. `aws-projected` defaults to `100%` (alert only when month-end
/// spend is projected to reach or exceed the configured budget), while other
/// buckets inherit the account/global default threshold.
pub fn default_bucket_threshold_pct(bucket_key: &str, fallback_pct: f64) -> f64 {
    if bucket_key.eq_ignore_ascii_case("aws-projected") {
        100.0
    } else {
        fallback_pct.clamp(1.0, 100.0)
    }
}

impl AccountNotificationConfig {
    /// Resolves `(enabled, threshold_used_pct)` for a specific usage bucket.
    /// Returns `(false, ...)` if account-level notifications are disabled.
    pub fn effective_rule_for_bucket(
        &self,
        bucket: &UsageBucketSnapshot,
        global_default_pct: f64,
    ) -> (bool, f64) {
        let fallback = self
            .default_threshold_used_pct
            .unwrap_or(global_default_pct)
            .clamp(1.0, 100.0);
        let default_for_bucket = default_bucket_threshold_pct(&bucket.id, fallback);
        if !self.enabled {
            return (false, default_for_bucket);
        }
        let found = self.bucket_rules.iter().find(|r| {
            r.bucket_key.eq_ignore_ascii_case(&bucket.id)
                || bucket
                    .window
                    .as_deref()
                    .is_some_and(|w| r.bucket_key.eq_ignore_ascii_case(w))
                || r.label.eq_ignore_ascii_case(&bucket.label)
        });
        if let Some(rule) = found {
            (rule.enabled, rule.threshold_used_pct.clamp(1.0, 100.0))
        } else {
            (true, default_for_bucket)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountConfig {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub auto_detected: bool,
    pub credential_path: Option<String>,
    pub endpoint_override: Option<String>,
    pub secret_storage: SecretStorageMode,
    pub keyring_account: Option<String>,
    pub plaintext_secret: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// Per-account CLI home (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`). `None` means system default.
    #[serde(default)]
    pub config_dir: Option<String>,
    #[serde(default)]
    pub aws_profile: Option<String>,
    #[serde(default)]
    pub aws_region: Option<String>,
    #[serde(default)]
    pub aws_monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub aws_categories: Vec<AwsCategoryConfig>,
    #[serde(default)]
    pub copilot_plan: Option<CopilotPlan>,
    #[serde(default)]
    pub copilot_custom_limit: Option<f64>,
    /// Per-account refresh schedule override (defaults to Inherit).
    #[serde(default)]
    pub refresh_policy: RefreshPolicy,
    /// Optional monthly USD budget for spend-based providers (Anthropic API, OpenAI API, local harnesses).
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    /// Per-account and per-quota-type threshold notification preferences.
    #[serde(default)]
    pub notifications: AccountNotificationConfig,
    #[serde(default)]
    pub order_index: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AccountConfig {
    pub fn cli_config_dir(&self) -> Option<&str> {
        self.config_dir.as_deref()
    }

    pub fn effective_budget_usd(&self) -> Option<f64> {
        if self.provider == ProviderKind::Aws {
            self.aws_monthly_budget_usd.or(self.monthly_budget_usd)
        } else {
            self.monthly_budget_usd.or(self.aws_monthly_budget_usd)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub id: Option<String>,
    pub provider: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub endpoint_override: Option<String>,
    pub secret_storage: SecretStorageMode,
    pub secret: Option<String>,
    #[serde(default)]
    pub aws_profile: Option<String>,
    #[serde(default)]
    pub aws_region: Option<String>,
    #[serde(default)]
    pub aws_monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub aws_categories: Vec<AwsCategoryConfig>,
    #[serde(default)]
    pub copilot_plan: Option<CopilotPlan>,
    #[serde(default)]
    pub copilot_custom_limit: Option<f64>,
    #[serde(default)]
    pub refresh_policy: RefreshPolicy,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub notifications: AccountNotificationConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub auto_detected: bool,
    pub credential_path: Option<String>,
    pub endpoint_override: Option<String>,
    pub secret_storage: SecretStorageMode,
    pub has_secret: bool,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub config_dir: Option<String>,
    #[serde(default)]
    pub aws_profile: Option<String>,
    #[serde(default)]
    pub aws_region: Option<String>,
    #[serde(default)]
    pub aws_monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub aws_categories: Vec<AwsCategoryConfig>,
    #[serde(default)]
    pub copilot_plan: Option<CopilotPlan>,
    #[serde(default)]
    pub copilot_custom_limit: Option<f64>,
    #[serde(default)]
    pub refresh_policy: RefreshPolicy,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub notifications: AccountNotificationConfig,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AccountView {
    pub fn can_reauth(&self) -> bool {
        self.provider.supports_browser_login() && (self.auto_detected || self.config_dir.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsCategoryConfig {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub filter: AwsCostFilter,
    #[serde(default)]
    pub group_by: Option<AwsGroupBy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AwsCostFilter {
    Dimension { key: String, values: Vec<String> },
    Tag { key: String, values: Vec<String> },
    CostCategory { key: String, values: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsGroupBy {
    pub kind: AwsGroupByKind,
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AwsGroupByKind {
    Dimension,
    Tag,
    CostCategory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwsApiUsageStats {
    pub month_key: String,
    pub requests_used: u32,
    pub monthly_cap: u32,
}

impl AwsApiUsageStats {
    pub fn estimated_cost_usd(&self) -> f64 {
        f64::from(self.requests_used) * AWS_COST_PER_REQUEST_USD
    }

    pub fn cap_reached(&self) -> bool {
        self.monthly_cap > 0 && self.requests_used >= self.monthly_cap
    }
}

pub const DEFAULT_WEB_SERVER_BIND: &str = "127.0.0.1";
pub const DEFAULT_WEB_SERVER_PORT: u16 = 8765;

fn default_web_server_bind() -> String {
    DEFAULT_WEB_SERVER_BIND.to_string()
}

fn default_web_server_port() -> u16 {
    DEFAULT_WEB_SERVER_PORT
}

fn default_true() -> bool {
    true
}

fn default_notification_threshold_pct() -> f64 {
    80.0
}

fn default_tray_scale() -> f64 {
    1.0
}

fn default_refresh_secs() -> u64 {
    5 * 60
}

fn default_insights_refresh_secs() -> u64 {
    10 * 60
}

fn default_aws_policy() -> RefreshPolicy {
    RefreshPolicy::Interval {
        seconds: AWS_DEFAULT_REFRESH_SECS,
    }
}

fn default_aws_monthly_cap() -> u32 {
    60
}

fn default_warning_threshold() -> f64 {
    20.0
}

fn default_critical_threshold() -> f64 {
    5.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub account_id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub status: SnapshotStatus,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription: Option<SubscriptionSnapshot>,
    #[serde(default)]
    pub usage_buckets: Vec<UsageBucketSnapshot>,
    pub quota: Option<QuotaSnapshot>,
    pub message: Option<String>,
    pub fetched_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapshotStatus {
    Healthy,
    Warning,
    Exhausted,
    Error,
    Stale,
    NotConfigured,
    ManualPending,
}

impl SnapshotStatus {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Healthy => "OK",
            Self::Warning => "Low",
            Self::Exhausted => "Critical",
            Self::Error => "Error",
            Self::Stale => "Stale",
            Self::NotConfigured => "Setup",
            Self::ManualPending => "Manual",
        }
    }

    pub fn long_label(self) -> &'static str {
        match self {
            Self::Healthy => "Healthy",
            Self::Warning => "Warning",
            Self::Exhausted => "Critical",
            Self::Error => "Error",
            Self::Stale => "Stale",
            Self::NotConfigured => "Not configured",
            Self::ManualPending => "Manual fetch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubscriptionPlan {
    Free,
    Pro,
    Max,
    Team,
    Enterprise,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionSnapshot {
    /// Provider-reported reset inventory. Missing is different from zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banked_resets: Option<u64>,
    pub plan: SubscriptionPlan,
    pub plan_label: String,
    pub rate_limit_tier: Option<String>,
    pub extra_usage_enabled: Option<bool>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucketSnapshot {
    pub id: String,
    pub label: String,
    pub window: Option<String>,
    pub used: f64,
    pub limit: Option<f64>,
    pub remaining: Option<f64>,
    pub unit: String,
    pub reset_at: Option<DateTime<Utc>>,
    pub status: SnapshotStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSnapshot {
    pub used: f64,
    pub limit: Option<f64>,
    pub remaining: Option<f64>,
    pub unit: String,
    pub reset_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMethod {
    Browser,
    DeviceAuth,
}

#[derive(Debug, Clone)]
pub struct LoginProgress {
    pub id: String,
    pub line: String,
    pub url: Option<String>,
    pub device_code: Option<String>,
    pub needs_code: bool,
}

#[derive(Debug, Clone)]
pub struct LoginComplete {
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct LoginFailed {
    pub id: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardState {
    pub accounts: Vec<AccountView>,
    pub snapshots: Vec<UsageSnapshot>,
    pub tray_summary: TraySummary,
    pub settings: AppSettings,
    pub aws_api_usage: AwsApiUsageStats,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraySummary {
    pub label: String,
    pub status: SnapshotStatus,
    pub critical_count: usize,
    pub warning_count: usize,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default)]
    pub exhausted_count: usize,
    #[serde(default)]
    pub stale_count: usize,
    #[serde(default)]
    pub menubar_title: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// scriber-backed local usage metrics, aggregated per harness across all 24 local harnesses.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalUsageReport {
    pub available: bool,
    pub message: Option<String>,
    pub providers: Vec<ProviderLocalUsage>,
    pub total_today_cost_usd: f64,
    pub total_week_cost_usd: f64,
    pub total_month_cost_usd: f64,
    pub total_projected_month_cost_usd: Option<f64>,
    pub total_today_sessions: i64,
    pub total_month_input_tokens: i64,
    pub total_month_output_tokens: i64,
    #[serde(default)]
    pub total_month_cache_read_tokens: i64,
    #[serde(default)]
    pub total_month_cache_creation_tokens: i64,
    #[serde(default)]
    pub median_turn_duration_ms: Option<f64>,
    #[serde(default)]
    pub total_files_modified: i64,
    #[serde(default)]
    pub total_prs: i64,
    #[serde(default)]
    pub top_tools: Vec<LocalToolUsage>,
    #[serde(default)]
    pub top_projects: Vec<LocalProjectCost>,
    pub combined_daily: Vec<LocalDailyUsage>,
    #[serde(default)]
    pub local_host: Option<String>,
    #[serde(default)]
    pub hosts: Vec<LocalHostUsage>,
    pub generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHostUsage {
    pub host: String,
    pub is_local: bool,
    pub today_cost_usd: f64,
    pub today_sessions: i64,
    pub week_cost_usd: f64,
    pub month_cost_usd: f64,
    pub month_sessions: i64,
    pub month_input_tokens: i64,
    pub month_output_tokens: i64,
    #[serde(default)]
    pub month_cache_read_tokens: i64,
    #[serde(default)]
    pub month_cache_creation_tokens: i64,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub last_sync_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub ssh_target: Option<String>,
    #[serde(default)]
    pub sync_error: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl LocalUsageReport {
    pub fn cache_hit_rate_pct(&self) -> Option<f64> {
        cache_hit_rate_pct(
            self.total_month_input_tokens,
            self.total_month_cache_creation_tokens,
            self.total_month_cache_read_tokens,
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLocalUsage {
    /// Matching Burnrate `ProviderKind` when this harness is also a configured
    /// Burnrate provider (e.g. Claude Code, Codex, Antigravity, Copilot, Pi, OMP).
    /// `None` for additional scriber-only harnesses (Cursor, Goose, Zed, etc.).
    pub provider: Option<ProviderKind>,
    pub source_id: String,
    pub display_name: String,
    pub today_cost_usd: f64,
    pub today_sessions: i64,
    pub week_cost_usd: f64,
    pub month_cost_usd: f64,
    pub projected_month_cost_usd: Option<f64>,
    pub month_input_tokens: i64,
    pub month_output_tokens: i64,
    #[serde(default)]
    pub month_cache_read_tokens: i64,
    #[serde(default)]
    pub month_cache_creation_tokens: i64,
    #[serde(default)]
    pub median_turn_duration_ms: Option<f64>,
    #[serde(default)]
    pub files_modified_count: i64,
    #[serde(default)]
    pub pr_count: i64,
    #[serde(default)]
    pub top_tools: Vec<LocalToolUsage>,
    pub top_model: Option<String>,
    pub model_distribution: Vec<LocalModelUsage>,
    pub top_projects: Vec<LocalProjectCost>,
    pub daily: Vec<LocalDailyUsage>,
}

impl ProviderLocalUsage {
    pub fn cache_hit_rate_pct(&self) -> Option<f64> {
        cache_hit_rate_pct(
            self.month_input_tokens,
            self.month_cache_creation_tokens,
            self.month_cache_read_tokens,
        )
    }
}

/// Prompt-cache hit rate percentage: `cache_read / (input + cache_write + cache_read) * 100`.
/// Returns `None` when no cache token activity was recorded.
pub fn cache_hit_rate_pct(input: i64, cache_creation: i64, cache_read: i64) -> Option<f64> {
    let read = cache_read.max(0);
    let write = cache_creation.max(0);
    if read == 0 && write == 0 {
        return None;
    }
    let denom = (input.max(0) + write + read) as f64;
    if denom <= 0.0 {
        None
    } else {
        Some(((read as f64) / denom * 100.0).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDailyUsage {
    pub date: String,
    pub cost_usd: f64,
    pub sessions: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelUsage {
    pub model: String,
    pub sessions: i64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalProjectCost {
    pub project: String,
    pub sessions: i64,
    pub cost_usd: f64,
    #[serde(default)]
    pub worktree_count: usize,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalToolUsage {
    pub tool: String,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    #[serde(default)]
    pub release_id: String,
    pub current_version: String,
    pub body: Option<String>,
    pub date: Option<String>,
    pub release_url: String,
    pub download_url: Option<String>,
    #[serde(default)]
    pub asset_name: Option<String>,
    #[serde(default)]
    pub asset_size: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub sha256_url: Option<String>,
}

impl UpdateInfo {
    /// Human-readable version label (e.g. `"v0.2.3"` for semver, `"nightly (316b608)"` for nightly).
    #[cfg_attr(not(feature = "updater"), allow(dead_code))]
    pub fn display_version(&self) -> String {
        let trimmed = self.version.trim();
        if trimmed.starts_with('v')
            || trimmed.to_ascii_lowercase().starts_with("nightly")
            || trimmed.is_empty()
        {
            trimmed.to_string()
        } else {
            format!("v{trimmed}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_kind_uses_stable_config_names() {
        assert_eq!(ProviderKind::ClaudeCode.as_str(), "claude-code");
        assert_eq!(ProviderKind::Codex.as_str(), "codex");
        assert_eq!(ProviderKind::Antigravity.as_str(), "antigravity");
        assert_eq!(ProviderKind::OpenRouter.as_str(), "openrouter");
        assert_eq!(ProviderKind::Runpod.as_str(), "runpod");
        assert_eq!(ProviderKind::Aws.as_str(), "aws");
        assert_eq!(ProviderKind::Copilot.as_str(), "copilot");
        assert_eq!(ProviderKind::DeepSeek.as_str(), "deepseek");
        assert_eq!(ProviderKind::AnthropicApi.as_str(), "anthropic-api");
        assert_eq!(ProviderKind::OpenAiApi.as_str(), "openai-api");
        assert_eq!(ProviderKind::GeminiCli.as_str(), "gemini-cli");
        assert_eq!(ProviderKind::Omp.as_str(), "omp");
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"open-router\"").unwrap(),
            ProviderKind::OpenRouter
        );
    }

    #[test]
    fn aws_defaults_to_daily_and_60_request_cap() {
        let settings = AppSettings::default();
        let expected_default = RefreshPolicy::Interval {
            seconds: AWS_DEFAULT_REFRESH_SECS,
        };
        assert_eq!(settings.aws_default_policy, expected_default);
        assert_eq!(settings.aws_monthly_request_cap, 60);
        assert_eq!(
            ProviderKind::Aws.effective_refresh_policy(RefreshPolicy::Inherit, &settings),
            expected_default
        );
        assert_eq!(
            ProviderKind::ClaudeCode.effective_refresh_policy(RefreshPolicy::Inherit, &settings),
            RefreshPolicy::Interval { seconds: 300 }
        );
        // Sub-5m intervals for billable AWS accounts are clamped to the 5m floor.
        assert_eq!(
            ProviderKind::Aws
                .effective_refresh_policy(RefreshPolicy::Interval { seconds: 60 }, &settings),
            RefreshPolicy::Interval {
                seconds: AWS_MIN_REFRESH_INTERVAL_SECS
            }
        );
        // 30m and Daily (24h) pass through unchanged with accurate monthly cost estimates.
        assert_eq!(
            ProviderKind::Aws
                .effective_refresh_policy(RefreshPolicy::Interval { seconds: 1_800 }, &settings),
            RefreshPolicy::Interval { seconds: 1_800 }
        );
        assert_eq!(
            ProviderKind::Aws
                .effective_refresh_policy(RefreshPolicy::Interval { seconds: 86_400 }, &settings),
            RefreshPolicy::Interval { seconds: 86_400 }
        );
        let (reqs_30m, usd_30m) =
            estimate_aws_monthly_cost(RefreshPolicy::Interval { seconds: 1_800 }, 1);
        assert_eq!(reqs_30m, 1_440);
        assert!((usd_30m - 14.40).abs() < 0.01);
        let (reqs_daily, usd_daily) =
            estimate_aws_monthly_cost(RefreshPolicy::Interval { seconds: 86_400 }, 1);
        assert_eq!(reqs_daily, 30);
        assert!((usd_daily - 0.30).abs() < 0.01);
    }

    #[test]
    fn settings_deserialize_legacy_json_cleanly() {
        let settings: AppSettings = serde_json::from_str(r#"{"hideFromDock":false}"#).unwrap();
        assert!(!settings.hide_from_dock);
        assert!(settings.local_insights);
        assert_eq!(
            settings.aws_default_policy,
            RefreshPolicy::Interval {
                seconds: AWS_DEFAULT_REFRESH_SECS
            }
        );
        assert_eq!(settings.default_refresh_secs, 300);
        assert_eq!(settings.warning_threshold_pct, 20.0);
        assert_eq!(settings.critical_threshold_pct, 5.0);
    }

    #[test]
    fn format_duration_short_formats_cleanly() {
        assert_eq!(format_duration_short(60), "1m");
        assert_eq!(format_duration_short(300), "5m");
        assert_eq!(format_duration_short(3600), "1h");
        assert_eq!(format_duration_short(86400), "24h");
        assert_eq!(format_duration_short(7 * 86400), "7d");
    }
}
