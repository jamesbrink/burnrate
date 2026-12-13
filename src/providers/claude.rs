use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, TimeZone, Utc};
use reqwest::header::HeaderMap;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{process::Command as TokioCommand, time::timeout};

use crate::{
    config::default_auto_account,
    models::{
        AccountConfig, ProviderKind, QuotaSnapshot, SnapshotStatus, SubscriptionSnapshot,
        UsageBucketSnapshot, UsageSnapshot,
    },
};

use super::{bucket_from_parts, endpoint, overall_status, primary_quota, subscription_from_json};

const DEFAULT_USAGE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
const DEFAULT_PROFILE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/profile";
const DEFAULT_MESSAGES_ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const DEFAULT_TOKEN_ENDPOINT: &str = "https://platform.claude.com/v1/oauth/token";
/// Claude Code's public OAuth client (PKCE, no secret) — the same client the CLI
/// itself presents when refreshing.
const CLAUDE_OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const ANTHROPIC_BETA: &str = "oauth-2025-04-20";
const ANTHROPIC_MESSAGES_BETA: &str = "claude-code-20250219,oauth-2025-04-20";
const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Cheapest Haiku model for minimal 1-token unified rate-limit header probes
/// when a long-lived `claude setup-token` (`sk-ant-oat01-...`) lacks the
/// `user:profile` scope required by `/api/oauth/usage`.
const MESSAGES_PROBE_MODEL: &str = "claude-haiku-4-5-20251001";
const FALLBACK_CLAUDE_CLI_VERSION: &str = "2.1.321";
const INFERENCE_SCOPE: &str = "user:inference";
const PROFILE_SCOPE: &str = "user:profile";
const USAGE_CACHE_TTL_MS: u64 = 5 * 60 * 1000;
const PROFILE_CACHE_TTL_MS: u64 = 15 * 60 * 1000;
const USAGE_ERROR_BACKOFF_MS: u64 = 2 * 60 * 1000;
/// Refresh when the access token is within this margin of expiry (tokens live
/// 8 hours; the background poll runs every 5 minutes, so a 10-minute margin
/// guarantees a refresh attempt lands before expiry).
const TOKEN_REFRESH_MARGIN_MS: u64 = 10 * 60 * 1000;
const AUTH_STATUS_TIMEOUT_MS: u64 = 1_500;
const AUTH_LOGIN_HELP_TIMEOUT_MS: u64 = 1_500;
const REAUTH_HINT: &str = "Run `claude auth login` to refresh Claude Code authentication.";

#[derive(Debug, Clone)]
struct ClaudeUsageCacheEntry {
    snapshot: Option<UsageSnapshot>,
    last_attempt_at: u64,
    last_error: Option<String>,
}

/// Live subscription & identity metadata resolved from `/api/oauth/profile`.
/// Anthropic's CLI caches `subscriptionType` / `rateLimitTier` in Keychain only
/// at initial sign-in (`subscriptionTypeSource: "sign_in"`), so downgrades or
/// upgrades (e.g. Max 20x → Pro) go stale locally unless refreshed from `/profile`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClaudeOAuthProfile {
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
    email: Option<String>,
}

#[derive(Debug, Clone)]
struct ClaudeProfileCacheEntry {
    token_fingerprint: String,
    profile: ClaudeOAuthProfile,
    fetched_at: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CredentialFile {
    claude_ai_oauth: OAuthCredentials,
}

/// Where a credential blob was read from, so a refreshed token can be written
/// back to the same place.
#[derive(Debug, Clone)]
enum CredentialSource {
    File(PathBuf),
    #[cfg(target_os = "macos")]
    Keychain {
        service: String,
        user: String,
    },
}

/// A parsed credential plus its raw JSON and backing store. The raw text is
/// kept so a token refresh can patch only the rotated fields and preserve any
/// keys the CLI stores that Burnrate does not model.
#[derive(Debug, Clone)]
struct LoadedCredentials {
    parsed: CredentialFile,
    raw: String,
    source: CredentialSource,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAuthStatus {
    #[serde(default)]
    logged_in: bool,
    auth_method: Option<String>,
    api_provider: Option<String>,
    subscription_type: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OAuthCredentials {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    #[serde(default)]
    scopes: Vec<String>,
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaudeUsageLimit {
    utilization: f64,
    resets_at: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaudeExtraUsage {
    is_enabled: bool,
    #[serde(default)]
    monthly_limit: Option<f64>,
    #[serde(default)]
    used_credits: Option<f64>,
    #[serde(default)]
    utilization: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaudeApiLimitModelScope {
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaudeApiLimitScope {
    #[serde(default)]
    model: Option<ClaudeApiLimitModelScope>,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaudeApiLimitEntry {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    percent: Option<f64>,
    #[serde(default)]
    resets_at: serde_json::Value,
    #[serde(default)]
    scope: Option<ClaudeApiLimitScope>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ClaudeUsageData {
    #[serde(default)]
    five_hour: Option<ClaudeUsageLimit>,
    #[serde(default)]
    seven_day: Option<ClaudeUsageLimit>,
    #[serde(default)]
    seven_day_oauth_apps: Option<ClaudeUsageLimit>,
    #[serde(default)]
    seven_day_sonnet: Option<ClaudeUsageLimit>,
    #[serde(default)]
    seven_day_opus: Option<ClaudeUsageLimit>,
    #[serde(default)]
    limits: Option<Vec<ClaudeApiLimitEntry>>,
    #[serde(default)]
    extra_usage: Option<ClaudeExtraUsage>,
}

#[derive(Debug, Clone)]
struct ClaudeOAuthUsage {
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
    usage: ClaudeUsageData,
    email: Option<String>,
}

pub(crate) fn detect() -> Option<AccountConfig> {
    let base = std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .ok()
        .or_else(|| {
            let home_claude = dirs::home_dir().map(|home| home.join(".claude"));
            if home_claude.as_ref().is_some_and(|p| p.exists()) {
                return home_claude;
            }
            let xdg_claude = std::env::var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .ok()
                .map(|xdg| xdg.join("claude"));
            if xdg_claude.as_ref().is_some_and(|p| p.exists()) {
                return xdg_claude;
            }
            home_claude
        })?;

    if env_present("CLAUDE_CODE_OAUTH_TOKEN") && !base.exists() {
        return Some(default_auto_account(
            "claude-code-local",
            ProviderKind::ClaudeCode,
            "Claude Code",
            PathBuf::from("env:CLAUDE_CODE_OAUTH_TOKEN"),
        ));
    }

    #[cfg(target_os = "macos")]
    {
        if base.exists()
            || env_present("CLAUDE_CODE_OAUTH_TOKEN")
            || has_macos_keychain_claude_credentials()
        {
            return Some(default_auto_account(
                "claude-code-local",
                ProviderKind::ClaudeCode,
                "Claude Code",
                base,
            ));
        }
        None
    }

    #[cfg(not(target_os = "macos"))]
    {
        let credential_path = if base.join(".credentials.json").exists() {
            base.join(".credentials.json")
        } else if base.join("credentials.json").exists() {
            base.join("credentials.json")
        } else if base.exists() {
            base
        } else {
            return None;
        };

        Some(default_auto_account(
            "claude-code-local",
            ProviderKind::ClaudeCode,
            "Claude Code",
            credential_path,
        ))
    }
}

/// Metadata-only check (no `-w`, so macOS Keychain never prompts for a password)
/// to see whether the user has a system-default (or `CLAUDE_CONFIG_DIR`) Claude Code
/// OAuth entry in Keychain.
#[cfg(target_os = "macos")]
fn has_macos_keychain_claude_credentials() -> bool {
    let env_dir = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let service_name = keychain_service_name_for(env_dir.as_deref(), oauth_file_suffix());
    Command::new("security")
        .args(["find-generic-password", "-s", &service_name])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub(crate) fn invalidate_cache(account_id: &str) {
    let mut cache = usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned");
    cache.remove(account_id);
    inference_only_tokens()
        .lock()
        .expect("Claude inference-only token map should not be poisoned")
        .remove(account_id);
    profile_cache()
        .lock()
        .expect("Claude profile cache should not be poisoned")
        .remove(account_id);
}

#[cfg(test)]
pub(crate) async fn fetch(http: &Client, account: &AccountConfig) -> Result<UsageSnapshot> {
    fetch_with_force(http, account, false).await
}

pub(crate) async fn fetch_with_force(
    http: &Client,
    account: &AccountConfig,
    force: bool,
) -> Result<UsageSnapshot> {
    let now = now_millis();
    if !force && let Some(cached) = cached_before_fetch(account, now)? {
        return Ok(cached);
    }

    match fetch_oauth_usage(http, account, force).await {
        Ok(usage) => {
            let snapshot = parse_claude_oauth_usage(account, usage);
            remember_success(account, snapshot.clone(), now);
            Ok(snapshot)
        }
        Err(error) => {
            let message = error.to_string();
            if !force && let Some(snapshot) = remember_failure_and_stale(account, now, &message) {
                return Ok(snapshot);
            }
            remember_failure_only(account, now, &message);
            Err(anyhow!(message))
        }
    }
}

async fn fetch_oauth_usage(
    http: &Client,
    account: &AccountConfig,
    force: bool,
) -> Result<ClaudeOAuthUsage> {
    // 1. Direct manual long-lived setup token (`claude setup-token` / sk-ant-oat01-...)
    // stored explicitly by the user in Burnrate's keyring or plaintext storage.
    if let Some(manual_token) = crate::key_store::get_secret(account)? {
        return fetch_usage_with_bearer(
            http,
            account,
            &manual_token,
            None,
            None,
            account.email.clone(),
            true,
            force,
        )
        .await;
    }

    // 2. Auto-detected or managed CLI credentials (Keychain / `.credentials.json`),
    // falling back cleanly to `CLAUDE_CODE_OAUTH_TOKEN` if present in the environment.
    let mut email = None;
    let loaded = match read_credentials(account).await {
        Ok(loaded) => {
            if should_check_claude_auth(account) {
                email = ensure_claude_code_auth(account.cli_config_dir()).await?;
            }
            loaded
        }
        Err(cred_err) => {
            if let Ok(env_token) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN")
                && !env_token.trim().is_empty()
            {
                return fetch_usage_with_bearer(
                    http,
                    account,
                    env_token.trim(),
                    None,
                    None,
                    account.email.clone(),
                    true,
                    force,
                )
                .await;
            }
            return Err(cred_err);
        }
    };

    let mut loaded = loaded;
    let now = now_millis();
    validate_oauth_credentials(&loaded.parsed.claude_ai_oauth)?;
    match refresh_decision(account, &loaded.parsed.claude_ai_oauth, now) {
        RefreshDecision::NotNeeded | RefreshDecision::NearExpiryUnmanaged => {}
        RefreshDecision::ExpiredUnmanaged => {
            return Err(anyhow!("Claude Code OAuth token is expired. {REAUTH_HINT}"));
        }
        RefreshDecision::Refresh => {
            match refresh_oauth_credentials(http, &oauth_token_endpoint()?, &loaded).await {
                Ok(refreshed) => loaded = refreshed,
                Err(failure)
                    if !failure.token_consumed
                        && loaded.parsed.claude_ai_oauth.expires_at > now => {}
                Err(failure) => {
                    return Err(anyhow!(
                        "Claude Code OAuth token refresh failed: {}. {REAUTH_HINT}",
                        failure.error
                    ));
                }
            }
        }
    }
    let oauth = loaded.parsed.claude_ai_oauth;

    fetch_usage_with_bearer(
        http,
        account,
        &oauth.access_token,
        oauth.subscription_type,
        oauth.rate_limit_tier,
        email.or_else(|| account.email.clone()),
        false,
        force,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_usage_with_bearer(
    http: &Client,
    account: &AccountConfig,
    bearer_token: &str,
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
    email: Option<String>,
    allow_messages_fallback: bool,
    force: bool,
) -> Result<ClaudeOAuthUsage> {
    let fingerprint = token_fingerprint(bearer_token);
    if allow_messages_fallback && is_known_inference_only(&account.id, &fingerprint) {
        return fetch_usage_via_messages_probe(
            http,
            account,
            bearer_token,
            subscription_type,
            rate_limit_tier,
            email,
        )
        .await;
    }

    let resp = http
        .get(endpoint(
            account,
            "BURNRATE_CLAUDE_USAGE_URL",
            DEFAULT_USAGE_ENDPOINT,
        )?)
        .bearer_auth(bearer_token)
        .header("anthropic-beta", ANTHROPIC_BETA)
        .header("Accept", "application/json, text/plain, */*")
        .header("Content-Type", "application/json")
        .header("User-Agent", claude_code_user_agent())
        .send()
        .await
        .context("failed to fetch Claude Code usage")?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status == StatusCode::UNAUTHORIZED {
            forget_cached_usage(account);
        }
        // Long-lived `claude setup-token` (`sk-ant-oat01-...`) tokens only carry the
        // `user:inference` scope, so `/api/oauth/usage` rejects them with 403
        // (`user:profile` scope required) — or IP-throttles with 429 when multiple
        // accounts refresh together. Probe `/v1/messages` with a 1-token Haiku call
        // and read Anthropic's `anthropic-ratelimit-unified-*` response headers directly.
        let is_scope_error = status == StatusCode::FORBIDDEN && is_missing_profile_scope(&body);
        if allow_messages_fallback && (is_scope_error || status == StatusCode::TOO_MANY_REQUESTS) {
            if is_scope_error {
                mark_inference_only(&account.id, fingerprint);
            }
            return fetch_usage_via_messages_probe(
                http,
                account,
                bearer_token,
                subscription_type,
                rate_limit_tier,
                email,
            )
            .await;
        }
        return Err(anyhow!(format_usage_http_error(
            "Claude Code usage API error",
            status,
            &body
        )));
    }

    let value: serde_json::Value = resp
        .json()
        .await
        .context("failed to decode Claude Code usage")?;

    let usage = parse_usage_data(&value)?;

    // Resolve live subscription plan & tier from `/api/oauth/profile` (best-effort,
    // 15-minute TTL) so upgrades/downgrades (e.g. Max 20x → Pro) reflect accurately
    // instead of remaining stuck on stale Keychain sign-in metadata.
    let (subscription_type, rate_limit_tier, email) = if let Some(profile) =
        fetch_oauth_profile_cached(http, account, bearer_token, &fingerprint, force).await
    {
        let next_tier = if profile.subscription_type.is_some() {
            profile.rate_limit_tier
        } else {
            profile.rate_limit_tier.or(rate_limit_tier)
        };
        let next_sub = profile.subscription_type.or(subscription_type);
        let next_email = profile.email.or(email);
        (next_sub, next_tier, next_email)
    } else {
        (subscription_type, rate_limit_tier, email)
    };

    Ok(ClaudeOAuthUsage {
        subscription_type,
        rate_limit_tier,
        usage,
        email,
    })
}

fn profile_cache() -> &'static Mutex<HashMap<String, ClaudeProfileCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, ClaudeProfileCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn profile_endpoint(account: &AccountConfig) -> Result<Option<String>> {
    if let Ok(env_url) = std::env::var("BURNRATE_CLAUDE_PROFILE_URL")
        && !env_url.trim().is_empty()
    {
        let trimmed = env_url.trim().to_string();
        super::validate_endpoint(&trimmed)?;
        return Ok(Some(trimmed));
    }
    let usage_url = endpoint(account, "BURNRATE_CLAUDE_USAGE_URL", DEFAULT_USAGE_ENDPOINT)?;
    derive_profile_url_from_usage(&usage_url)
}

fn derive_profile_url_from_usage(usage_url: &str) -> Result<Option<String>> {
    if usage_url == DEFAULT_USAGE_ENDPOINT {
        return Ok(Some(DEFAULT_PROFILE_ENDPOINT.to_string()));
    }
    let mut parsed =
        url::Url::parse(usage_url).with_context(|| format!("invalid Claude URL `{usage_url}`"))?;
    let trimmed_path = parsed.path().trim_end_matches('/');
    let Some(base_path) = trimmed_path.strip_suffix("/usage") else {
        return Ok(None);
    };
    let next_path = format!("{base_path}/profile");
    parsed.set_path(&next_path);
    parsed.set_query(None);
    parsed.set_fragment(None);
    let derived = parsed.to_string();
    super::validate_endpoint(&derived)?;
    Ok(Some(derived))
}

async fn fetch_oauth_profile_cached(
    http: &Client,
    account: &AccountConfig,
    bearer_token: &str,
    fingerprint: &str,
    force: bool,
) -> Option<ClaudeOAuthProfile> {
    let now = now_millis();
    let cached_match = {
        let cache = profile_cache()
            .lock()
            .expect("Claude profile cache should not be poisoned");
        cache
            .get(&account.id)
            .filter(|entry| entry.token_fingerprint == fingerprint)
            .cloned()
    };
    if !force
        && let Some(entry) = cached_match.as_ref()
        && now.saturating_sub(entry.fetched_at) < PROFILE_CACHE_TTL_MS
    {
        return Some(entry.profile.clone());
    }

    let url = profile_endpoint(account).ok().flatten()?;
    let resp = match http
        .get(&url)
        .bearer_auth(bearer_token)
        .header("anthropic-beta", ANTHROPIC_BETA)
        .header("Accept", "application/json, text/plain, */*")
        .header("User-Agent", claude_code_user_agent())
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(_) => return cached_match.map(|e| e.profile),
    };

    if matches!(
        resp.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        profile_cache()
            .lock()
            .expect("Claude profile cache should not be poisoned")
            .remove(&account.id);
        return None;
    }

    if !resp.status().is_success() {
        return cached_match.map(|e| e.profile);
    }

    let value: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return cached_match.map(|e| e.profile),
    };
    let parsed = parse_claude_oauth_profile(&value)?;
    profile_cache()
        .lock()
        .expect("Claude profile cache should not be poisoned")
        .insert(
            account.id.clone(),
            ClaudeProfileCacheEntry {
                token_fingerprint: fingerprint.to_string(),
                profile: parsed.clone(),
                fetched_at: now,
            },
        );
    Some(parsed)
}

fn parse_claude_oauth_profile(value: &serde_json::Value) -> Option<ClaudeOAuthProfile> {
    let org_type = value
        .pointer("/organization/organization_type")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_max = value
        .pointer("/account/has_claude_max")
        .and_then(serde_json::Value::as_bool);
    let has_pro = value
        .pointer("/account/has_claude_pro")
        .and_then(serde_json::Value::as_bool);

    let subscription_type = org_type
        .and_then(|raw| {
            let lower = raw.to_ascii_lowercase();
            if lower.contains("max") {
                Some("max")
            } else if lower.contains("pro") {
                Some("pro")
            } else if lower.contains("enterprise") {
                Some("enterprise")
            } else if lower.contains("team") {
                Some("team")
            } else if lower.contains("free") {
                Some("free")
            } else {
                None
            }
        })
        .or(match (has_max, has_pro) {
            (Some(true), _) => Some("max"),
            (_, Some(true)) => Some("pro"),
            (Some(false), Some(false)) => Some("free"),
            _ => None,
        })
        .map(ToString::to_string);

    let rate_limit_tier = value
        .pointer("/organization/rate_limit_tier")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let email = value
        .pointer("/account/email")
        .or_else(|| value.pointer("/email"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if subscription_type.is_none() && rate_limit_tier.is_none() && email.is_none() {
        return None;
    }

    Some(ClaudeOAuthProfile {
        subscription_type,
        rate_limit_tier,
        email,
    })
}

fn is_missing_profile_scope(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("user:profile")
        || lower.contains("scope requirement")
        || (lower.contains("permission_error") && lower.contains("scope"))
}

/// Derive the Anthropic `/v1/messages` endpoint for unified rate-limit header probes.
/// Mirrors `endpoint(account, "BURNRATE_CLAUDE_USAGE_URL", DEFAULT_USAGE_ENDPOINT)` so
/// custom proxies or test mocks configured via either `account.endpoint_override` or
/// `BURNRATE_CLAUDE_USAGE_URL` never leak bearer tokens to production `api.anthropic.com`.
fn messages_probe_endpoint(account: &AccountConfig) -> Result<String> {
    if let Ok(env_url) = std::env::var("BURNRATE_CLAUDE_MESSAGES_URL")
        && !env_url.trim().is_empty()
    {
        let trimmed = env_url.trim().to_string();
        super::validate_endpoint(&trimmed)?;
        return Ok(trimmed);
    }
    let usage_url = endpoint(account, "BURNRATE_CLAUDE_USAGE_URL", DEFAULT_USAGE_ENDPOINT)?;
    derive_messages_url_from_usage(&usage_url)
}

fn derive_messages_url_from_usage(usage_url: &str) -> Result<String> {
    if usage_url == DEFAULT_USAGE_ENDPOINT {
        return Ok(DEFAULT_MESSAGES_ENDPOINT.to_string());
    }
    let mut parsed =
        url::Url::parse(usage_url).with_context(|| format!("invalid Claude URL `{usage_url}`"))?;
    let trimmed_path = parsed.path().trim_end_matches('/');
    let base_path = trimmed_path
        .strip_suffix("/api/oauth/usage")
        .or_else(|| trimmed_path.strip_suffix("/api/oauth"))
        .or_else(|| trimmed_path.strip_suffix("/v1/messages"))
        .or_else(|| trimmed_path.strip_suffix("/v1"))
        .unwrap_or(trimmed_path);
    let next_path = if base_path.is_empty() {
        "/v1/messages".to_string()
    } else {
        format!("{base_path}/v1/messages")
    };
    parsed.set_path(&next_path);
    parsed.set_query(None);
    parsed.set_fragment(None);
    let derived = parsed.to_string();
    super::validate_endpoint(&derived)?;
    Ok(derived)
}

/// Fetch live 5-hour and 7-day subscription quota directly from Anthropic's
/// `anthropic-ratelimit-unified-*` HTTP response headers via a minimal 1-token
/// Haiku request. Works natively for `claude setup-token` (`sk-ant-oat01-...`)
/// credentials without shelling out to the `claude` CLI.
async fn fetch_usage_via_messages_probe(
    http: &Client,
    account: &AccountConfig,
    bearer_token: &str,
    subscription_type: Option<String>,
    rate_limit_tier: Option<String>,
    email: Option<String>,
) -> Result<ClaudeOAuthUsage> {
    let url = messages_probe_endpoint(account)?;
    let resp = http
        .post(&url)
        .bearer_auth(bearer_token)
        .header("anthropic-beta", ANTHROPIC_MESSAGES_BETA)
        .header("anthropic-version", ANTHROPIC_VERSION)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .header("User-Agent", claude_cli_user_agent())
        .header("x-app", "cli")
        .json(&json!({
            "model": MESSAGES_PROBE_MODEL,
            "max_tokens": 1,
            "messages": [{ "role": "user", "content": "." }]
        }))
        .send()
        .await
        .context("failed to probe Claude unified rate-limit headers")?;

    let status = resp.status();
    let headers = resp.headers().clone();

    if status.is_success() || status == StatusCode::TOO_MANY_REQUESTS {
        if let Some(usage) = parse_unified_ratelimit_headers(&headers) {
            return Ok(ClaudeOAuthUsage {
                subscription_type,
                rate_limit_tier,
                usage,
                email,
            });
        }
        if status.is_success() {
            return Err(anyhow!(
                "Claude token authenticated against `/v1/messages` but returned no subscription rate-limit headers (ensure this is a claude.ai OAuth `sk-ant-oat01-...` token, not a console API key)."
            ));
        }
    }

    let body = resp.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED {
        forget_cached_usage(account);
    }
    Err(anyhow!(format_usage_http_error(
        "Claude Code setup-token usage probe error",
        status,
        &body
    )))
}

fn parse_unified_ratelimit_headers(headers: &HeaderMap) -> Option<ClaudeUsageData> {
    let mut five_hour = parse_unified_window_header(headers, "5h");
    let mut seven_day = parse_unified_window_header(headers, "7d");

    // If a 429 response only carries the top-level representative claim + reset
    // without the per-window utilization header, synthesize the exhausted window.
    if five_hour.is_none() && seven_day.is_none() {
        let status = header_str(headers, "anthropic-ratelimit-unified-status");
        let claim = header_str(headers, "anthropic-ratelimit-unified-representative-claim");
        let reset = header_str(headers, "anthropic-ratelimit-unified-reset")
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&secs| secs > 0)
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Null);
        if status.is_some_and(|s| s.eq_ignore_ascii_case("rejected")) {
            let exhausted = ClaudeUsageLimit {
                utilization: 100.0,
                resets_at: reset,
            };
            match claim.map(str::to_ascii_lowercase).as_deref() {
                Some("five_hour" | "5h") => five_hour = Some(exhausted),
                Some("seven_day" | "7d") => seven_day = Some(exhausted),
                _ => {}
            }
        }
    }

    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }

    Some(ClaudeUsageData {
        five_hour,
        seven_day,
        ..Default::default()
    })
}

fn parse_unified_window_header(headers: &HeaderMap, window: &str) -> Option<ClaudeUsageLimit> {
    let util_key = format!("anthropic-ratelimit-unified-{window}-utilization");
    let reset_key = format!("anthropic-ratelimit-unified-{window}-reset");
    let status_key = format!("anthropic-ratelimit-unified-{window}-status");

    let status = header_str(headers, &status_key);
    let util_fraction = header_str(headers, &util_key).and_then(|s| s.parse::<f64>().ok());
    let utilization = match util_fraction {
        Some(f) if f.is_finite() => Some((f * 100.0).clamp(0.0, 100.0)),
        _ if status.is_some_and(|s| s.eq_ignore_ascii_case("rejected")) => Some(100.0),
        _ => None,
    }?;
    let resets_at = header_str(headers, &reset_key)
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&secs| secs > 0)
        .map(serde_json::Value::from)
        .unwrap_or(serde_json::Value::Null);

    Some(ClaudeUsageLimit {
        utilization,
        resets_at,
    })
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn token_fingerprint(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    format!("{digest:x}")
}

fn inference_only_tokens() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_known_inference_only(account_id: &str, fingerprint: &str) -> bool {
    inference_only_tokens()
        .lock()
        .expect("Claude inference-only token map should not be poisoned")
        .get(account_id)
        .is_some_and(|fp| fp == fingerprint)
}

fn mark_inference_only(account_id: &str, fingerprint: String) {
    inference_only_tokens()
        .lock()
        .expect("Claude inference-only token map should not be poisoned")
        .insert(account_id.to_string(), fingerprint);
}

fn is_claude_ai_subscriber(oauth: &OAuthCredentials) -> bool {
    oauth.scopes.iter().any(|scope| scope == INFERENCE_SCOPE)
}

fn has_profile_scope(oauth: &OAuthCredentials) -> bool {
    oauth.scopes.iter().any(|scope| scope == PROFILE_SCOPE)
}

fn validate_oauth_credentials(oauth: &OAuthCredentials) -> Result<()> {
    if !is_claude_ai_subscriber(oauth) || !has_profile_scope(oauth) {
        return Err(anyhow!(
            "Claude Code is signed in with an inference-only token, not a full claude.ai OAuth login. {REAUTH_HINT}"
        ));
    }
    Ok(())
}

fn usage_cache() -> &'static Mutex<HashMap<String, ClaudeUsageCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, ClaudeUsageCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_before_fetch(account: &AccountConfig, now: u64) -> Result<Option<UsageSnapshot>> {
    let cache = usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned");
    let Some(entry) = cache.get(&account.id) else {
        return Ok(None);
    };
    let age = now.saturating_sub(entry.last_attempt_at);
    if let Some(snapshot) = entry.snapshot.as_ref()
        && age < USAGE_CACHE_TTL_MS
    {
        return Ok(Some(snapshot.clone()));
    }
    if entry.snapshot.is_none() && age < USAGE_ERROR_BACKOFF_MS {
        return Err(anyhow!(entry.last_error.clone().unwrap_or_else(|| {
            "Claude Code usage data temporarily unavailable. Try again later.".to_string()
        })));
    }
    Ok(None)
}

fn remember_success(account: &AccountConfig, snapshot: UsageSnapshot, now: u64) {
    let mut cache = usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned");
    cache.insert(
        account.id.clone(),
        ClaudeUsageCacheEntry {
            snapshot: Some(snapshot),
            last_attempt_at: now,
            last_error: None,
        },
    );
}

fn forget_cached_usage(account: &AccountConfig) {
    usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned")
        .remove(&account.id);
    inference_only_tokens()
        .lock()
        .expect("Claude inference-only token map should not be poisoned")
        .remove(&account.id);
    profile_cache()
        .lock()
        .expect("Claude profile cache should not be poisoned")
        .remove(&account.id);
}

fn remember_failure_and_stale(
    account: &AccountConfig,
    now: u64,
    message: &str,
) -> Option<UsageSnapshot> {
    let mut cache = usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned");
    let entry = cache
        .entry(account.id.clone())
        .or_insert_with(|| ClaudeUsageCacheEntry {
            snapshot: None,
            last_attempt_at: 0,
            last_error: None,
        });
    entry.last_attempt_at = now;
    entry.last_error = Some(message.to_string());
    let mut snapshot = entry.snapshot.clone()?;
    snapshot.status = SnapshotStatus::Stale;
    snapshot.message = Some(format!("Using cached Claude Code usage; {message}"));
    entry.snapshot = Some(snapshot.clone());
    Some(snapshot)
}

fn remember_failure_only(account: &AccountConfig, now: u64, message: &str) {
    let mut cache = usage_cache()
        .lock()
        .expect("Claude usage cache should not be poisoned");
    cache.insert(
        account.id.clone(),
        ClaudeUsageCacheEntry {
            snapshot: None,
            last_attempt_at: now,
            last_error: Some(message.to_string()),
        },
    );
}

fn format_http_error(prefix: &str, status: StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.pointer("/message"))
                .and_then(|value| value.as_str())
                .map(ToString::to_string)
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| body.trim().to_string());
    if detail.is_empty() {
        format!("{prefix} ({status})")
    } else {
        format!("{prefix} ({status}): {detail}")
    }
}

fn format_usage_http_error(prefix: &str, status: StatusCode, body: &str) -> String {
    let message = format_http_error(prefix, status, body);
    if matches!(
        status,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) {
        format!("{message}. {REAUTH_HINT}")
    } else {
        message
    }
}

async fn read_credentials(account: &AccountConfig) -> Result<LoadedCredentials> {
    #[cfg(target_os = "macos")]
    {
        if account
            .credential_path
            .as_ref()
            .map(PathBuf::from)
            .is_some_and(|path| path.is_file())
            && let Some(creds) = read_credentials_file(account)?
        {
            return Ok(creds);
        }

        let account_for_keychain = account.clone();
        match tokio::task::spawn_blocking(move || {
            read_macos_keychain_credentials(&account_for_keychain)
        })
        .await
        .context("Claude Code credential reader panicked")?
        {
            Ok(creds) => Ok(creds),
            Err(keychain_error) => {
                if let Some(creds) = read_credentials_file(account)? {
                    return Ok(creds);
                }
                Err(keychain_error)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        read_credentials_file(account)?.ok_or_else(|| {
            if env_present("CLAUDE_CODE_OAUTH_TOKEN") {
                anyhow!(
                    "Claude Code is using environment variable authentication. Usage tracking requires a standard login. Run `claude auth login` to enable."
                )
            } else {
                anyhow!("Claude Code credentials not found. Sign in with `claude auth login`.")
            }
        })
    }
}

/// Best-effort deletion of the macOS Keychain credential for an account. Used as
/// a fallback during sign-out/removal: Claude stores its OAuth token in the
/// Keychain (keyed by the per-account config dir), which a failed
/// `claude auth logout` would otherwise leave orphaned after the dir is deleted.
#[cfg(target_os = "macos")]
pub(crate) fn delete_keychain_credentials(account: &AccountConfig) {
    delete_keychain_credentials_for_dir(account.cli_config_dir());
}

/// Like [`delete_keychain_credentials`] but keyed directly by a config dir, for
/// clearing the credential of a *stale* dir that is about to be discarded (e.g.
/// when the reuse policy adopts a freshly authenticated dir into an account).
///
/// Fails closed: a `None`/empty/unmanaged dir derives the *system-default*
/// service name (`Claude Code-credentials`) — the user's terminal session —
/// which Burnrate never creates and must never delete, so such calls are no-ops.
#[cfg(target_os = "macos")]
pub(crate) fn delete_keychain_credentials_for_dir(config_dir: Option<&str>) {
    let Some(dir) = config_dir.filter(|dir| !dir.trim().is_empty()) else {
        return;
    };
    if !crate::config::is_managed_cli_dir(std::path::Path::new(dir)) {
        return;
    }
    let user = keychain_username();
    let service_name = keychain_service_name_for(Some(dir), oauth_file_suffix());
    let _ = Command::new("security")
        .args(["delete-generic-password", "-s", &service_name, "-a", &user])
        .output();
}

#[cfg(target_os = "macos")]
fn read_macos_keychain_credentials(account: &AccountConfig) -> Result<LoadedCredentials> {
    let user = keychain_username();
    let env_dir = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let effective_dir = account.cli_config_dir().or(env_dir.as_deref());
    let service_name = keychain_service_name_for(effective_dir, oauth_file_suffix());
    let mut output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            &service_name,
            "-a",
            &user,
            "-w",
        ])
        .output()
        .context("failed to run macOS security command")?;

    // If the Keychain item was stored under a different account label than $USER/$LOGNAME,
    // retry once matching by service name only.
    if !output.status.success() {
        let fallback = Command::new("security")
            .args(["find-generic-password", "-s", &service_name, "-w"])
            .output()
            .context("failed to run macOS security command")?;
        if fallback.status.success() {
            output = fallback;
        }
    }

    if !output.status.success() {
        if env_present("CLAUDE_CODE_OAUTH_TOKEN") {
            return Err(anyhow!(
                "Claude Code is using environment variable authentication. Usage tracking requires a standard login. Run `claude auth login` to enable."
            ));
        }
        return Err(anyhow!(
            "Claude Code credentials not found in Keychain service `{service_name}` for account `{user}`. {REAUTH_HINT}"
        ));
    }

    let json = String::from_utf8(output.stdout).context("invalid UTF-8 in Claude credentials")?;
    let parsed = parse_credential_json(&json)?;
    Ok(LoadedCredentials {
        parsed,
        raw: json,
        source: CredentialSource::Keychain {
            service: service_name,
            user,
        },
    })
}

#[cfg(target_os = "macos")]
fn keychain_username() -> String {
    std::env::var("USER")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("LOGNAME")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "claude-code-user".to_string())
}

#[cfg(target_os = "macos")]
fn keychain_service_name_for(config_dir: Option<&str>, oauth_suffix: &str) -> String {
    let dir_suffix = config_dir
        .filter(|value| !value.trim().is_empty())
        .map(|dir| {
            let digest = Sha256::digest(dir.as_bytes());
            let hex = format!("{digest:x}");
            format!("-{}", &hex[..8])
        })
        .unwrap_or_default();
    format!("Claude Code{oauth_suffix}-credentials{dir_suffix}")
}

#[cfg(target_os = "macos")]
fn oauth_file_suffix() -> &'static str {
    if env_present("CLAUDE_CODE_CUSTOM_OAUTH_URL") {
        "-custom-oauth"
    } else if std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
        && env_present("USE_LOCAL_OAUTH")
    {
        "-local-oauth"
    } else if std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
        && env_present("USE_STAGING_OAUTH")
    {
        "-staging-oauth"
    } else {
        ""
    }
}

fn read_credentials_file(account: &AccountConfig) -> Result<Option<LoadedCredentials>> {
    let Some(path) = account.credential_path.as_ref().map(PathBuf::from) else {
        return Ok(None);
    };
    let path = if path.is_dir() {
        if path.join(".credentials.json").exists() {
            path.join(".credentials.json")
        } else if path.join("credentials.json").exists() {
            path.join("credentials.json")
        } else {
            return Ok(None);
        }
    } else if path.exists() {
        path
    } else {
        return Ok(None);
    };

    let contents = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let parsed = parse_credential_json(&contents)?;
    Ok(Some(LoadedCredentials {
        parsed,
        raw: contents,
        source: CredentialSource::File(path),
    }))
}

fn parse_credential_json(contents: &str) -> Result<CredentialFile> {
    serde_json::from_str(contents).context("failed to parse Claude Code credentials")
}

#[derive(Debug, PartialEq, Eq)]
enum RefreshDecision {
    /// Token is comfortably valid — nothing to do.
    NotNeeded,
    /// Token is expired or near expiry and lives in a Burnrate-managed CLI dir,
    /// where Burnrate is the credential's only client — refresh it ourselves.
    Refresh,
    /// Expired, but backed by the system-default store (`~/.claude`). Refresh
    /// tokens are single-use (rotation): refreshing here would race the user's
    /// own terminal CLI and sign it out, so only a real `claude` login may fix it.
    ExpiredUnmanaged,
    /// Near expiry in the system-default store: the token is still valid, and
    /// the user's own CLI sessions are responsible for refreshing it.
    NearExpiryUnmanaged,
}

fn refresh_decision(
    account: &AccountConfig,
    oauth: &OAuthCredentials,
    now: u64,
) -> RefreshDecision {
    if oauth.expires_at > now + TOKEN_REFRESH_MARGIN_MS {
        return RefreshDecision::NotNeeded;
    }
    let managed = account
        .cli_config_dir()
        .filter(|dir| !dir.trim().is_empty())
        .is_some_and(|dir| crate::config::is_managed_cli_dir(Path::new(dir)));
    if managed {
        RefreshDecision::Refresh
    } else if oauth.expires_at <= now {
        RefreshDecision::ExpiredUnmanaged
    } else {
        RefreshDecision::NearExpiryUnmanaged
    }
}

fn oauth_token_endpoint() -> Result<String> {
    let value = std::env::var("BURNRATE_CLAUDE_TOKEN_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TOKEN_ENDPOINT.to_string());
    super::validate_endpoint(&value)?;
    Ok(value)
}

#[derive(Debug, Deserialize)]
struct TokenRefreshResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    expires_in: u64,
}

/// A failed token refresh, distinguishing failures that left the stored
/// credential untouched from failures after the exchange went through. Refresh
/// tokens are single-use: once the endpoint accepts the exchange, the stored
/// refresh token is dead, and any subsequent failure (persistence included)
/// strands the account — such errors must surface, never be retried away.
#[derive(Debug)]
struct RefreshFailure {
    token_consumed: bool,
    error: anyhow::Error,
}

impl RefreshFailure {
    fn safe(error: anyhow::Error) -> Self {
        Self {
            token_consumed: false,
            error,
        }
    }

    fn consumed(error: anyhow::Error) -> Self {
        Self {
            token_consumed: true,
            error,
        }
    }
}

/// Exchange the stored refresh token for a new access token and persist the
/// rotated credential back to its source. Refresh tokens are single-use, so the
/// patched JSON is written out **before** the new access token is used — a
/// successful exchange that isn't persisted would strand the account until the
/// next browser sign-in.
async fn refresh_oauth_credentials(
    http: &Client,
    token_url: &str,
    loaded: &LoadedCredentials,
) -> Result<LoadedCredentials, RefreshFailure> {
    let request = json!({
        "grant_type": "refresh_token",
        "refresh_token": loaded.parsed.claude_ai_oauth.refresh_token,
        "client_id": CLAUDE_OAUTH_CLIENT_ID,
    });
    let resp = http
        .post(token_url)
        .header("anthropic-beta", ANTHROPIC_BETA)
        // The token endpoint rate-limits generic agents; mirror the CLI's own
        // refresh User-Agent.
        .header("User-Agent", claude_cli_user_agent())
        .json(&request)
        .send()
        .await
        .map_err(|error| {
            RefreshFailure::safe(
                anyhow!(error).context("failed to reach the Claude OAuth token endpoint"),
            )
        })?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(RefreshFailure::safe(anyhow!(format_http_error(
            "Claude OAuth token refresh error",
            status,
            &body
        ))));
    }

    // From here on the exchange has succeeded and the old refresh token is
    // consumed — every failure is a stranded credential.
    let tokens: TokenRefreshResponse = resp.json().await.map_err(|error| {
        RefreshFailure::consumed(
            anyhow!(error).context("failed to decode the Claude OAuth token response"),
        )
    })?;

    let raw = patch_credential_json(&loaded.raw, &tokens, now_millis())
        .map_err(RefreshFailure::consumed)?;
    persist_credentials(&loaded.source, &raw)
        .await
        .map_err(RefreshFailure::consumed)?;
    let parsed = parse_credential_json(&raw).map_err(RefreshFailure::consumed)?;
    Ok(LoadedCredentials {
        parsed,
        raw,
        source: loaded.source.clone(),
    })
}

/// Patch only the rotated fields into the raw credential JSON, preserving any
/// keys the CLI stores that Burnrate does not model.
fn patch_credential_json(raw: &str, tokens: &TokenRefreshResponse, now: u64) -> Result<String> {
    let mut value: serde_json::Value =
        serde_json::from_str(raw).context("failed to parse Claude Code credentials")?;
    let oauth = value
        .pointer_mut("/claudeAiOauth")
        .and_then(|value| value.as_object_mut())
        .ok_or_else(|| anyhow!("Claude Code credentials are missing the claudeAiOauth object"))?;
    oauth.insert("accessToken".to_string(), json!(tokens.access_token));
    if let Some(refresh_token) = &tokens.refresh_token {
        oauth.insert("refreshToken".to_string(), json!(refresh_token));
    }
    oauth.insert(
        "expiresAt".to_string(),
        json!(now + tokens.expires_in.saturating_mul(1000)),
    );
    serde_json::to_string(&value).context("failed to serialize refreshed Claude Code credentials")
}

async fn persist_credentials(source: &CredentialSource, raw: &str) -> Result<()> {
    match source {
        CredentialSource::File(path) => write_private_file(path, raw),
        #[cfg(target_os = "macos")]
        CredentialSource::Keychain { service, user } => {
            let service = service.clone();
            let user = user.clone();
            let payload = raw.to_string();
            tokio::task::spawn_blocking(move || {
                write_keychain_credentials(&service, &user, &payload)
            })
            .await
            .context("Claude Code credential writer panicked")?
        }
    }
}

/// `security -i`'s command tokenizer rejects lines past ~4KB; real credential
/// payloads are ~2-3KB, so anything larger falls back to argv (the same
/// compromise the CLI's own persistence makes).
#[cfg(target_os = "macos")]
const SECURITY_STDIN_LINE_LIMIT: usize = 3500;

/// Update the keychain item without exposing the secret in process arguments:
/// the command (payload included) is fed to `security -i` over stdin, which is
/// how the Claude CLI itself persists refreshed credentials.
#[cfg(target_os = "macos")]
fn write_keychain_credentials(service: &str, user: &str, payload: &str) -> Result<()> {
    use std::io::Write;
    use std::process::Stdio;

    let command_line = format!(
        "add-generic-password -U -a {} -s {} -w {}\n",
        security_quote(user),
        security_quote(service),
        security_quote(payload),
    );
    let output = if command_line.len() <= SECURITY_STDIN_LINE_LIMIT {
        let mut child = Command::new("security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to run macOS security command")?;
        child
            .stdin
            .take()
            .context("failed to open security stdin")?
            .write_all(command_line.as_bytes())
            .context("failed to write to security stdin")?;
        child
            .wait_with_output()
            .context("failed to run macOS security command")?
    } else {
        Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                service,
                "-a",
                user,
                "-w",
                payload,
            ])
            .output()
            .context("failed to run macOS security command")?
    };
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "failed to update Claude Code credentials in Keychain service `{service}`"
        ))
    }
}

/// Quote a value for `security -i`'s tokenizer (double quotes with backslash
/// escapes). The payload is compact `serde_json` output, so it never contains
/// raw control characters or newlines.
#[cfg(target_os = "macos")]
fn security_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

/// Write-then-rename with owner-only permissions, mirroring how the CLI itself
/// rewrites `.credentials.json`. The temp file is created `0600` from the first
/// byte (never umask-widened) and removed if any step fails.
fn write_private_file(path: &Path, contents: &str) -> Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "credentials".to_string());
    let tmp = path.with_file_name(format!("{file_name}.tmp"));
    let result = write_private_file_at(&tmp, contents).and_then(|()| {
        std::fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn write_private_file_at(tmp: &Path, contents: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(tmp)
        .with_context(|| format!("failed to create {}", tmp.display()))?;
    file.write_all(contents.as_bytes())
        .with_context(|| format!("failed to write {}", tmp.display()))?;
    file.sync_all()
        .with_context(|| format!("failed to flush {}", tmp.display()))?;
    Ok(())
}

/// Best-effort auth check used during `fetch`. Returns the signed-in email when
/// available. A failed `claude auth status` call does not block usage fetching
/// (returns `Ok(None)`), but an invalid login (wrong provider, no subscription)
/// propagates as an error.
async fn ensure_claude_code_auth(config_dir: Option<&str>) -> Result<Option<String>> {
    let status = match claude_auth_status(config_dir).await {
        Ok(status) => status,
        Err(_) => return Ok(None),
    };
    validate_auth_status(&status)?;
    Ok(status.email.clone())
}

/// Verify a freshly completed login for `config_dir`, returning the account
/// email. Unlike [`ensure_claude_code_auth`], a failed status call is an error
/// here because we are confirming a just-finished sign-in.
pub(crate) async fn login_verify(config_dir: Option<&str>) -> Result<Option<String>> {
    let status = claude_auth_status(config_dir).await?;
    validate_auth_status(&status)?;
    Ok(status.email.clone())
}

/// `claude auth login` argument vector. Claude Code's subscription flow is the
/// default; `--email` pre-fills the login page when known.
pub(crate) fn claude_login_args(email: Option<&str>) -> Vec<String> {
    let mut args = vec!["auth".to_string(), "login".to_string()];
    if let Some(email) = email.map(str::trim).filter(|value| !value.is_empty()) {
        args.push("--email".to_string());
        args.push(email.to_string());
    }
    args
}

/// `claude auth logout` argument vector.
pub(crate) fn claude_logout_args() -> Vec<String> {
    vec!["auth".to_string(), "logout".to_string()]
}

fn validate_auth_status(status: &ClaudeAuthStatus) -> Result<()> {
    if !status.logged_in {
        return Err(anyhow!("Claude Code is not signed in. {REAUTH_HINT}"));
    }

    if status
        .api_provider
        .as_deref()
        .is_some_and(|provider| !provider.eq_ignore_ascii_case("firstParty"))
    {
        return Err(anyhow!(
            "Claude Code is signed in with a third-party provider. Usage tracking requires claude.ai first-party OAuth. {REAUTH_HINT}"
        ));
    }

    let auth_method = status.auth_method.as_deref().unwrap_or_default();
    if !auth_method.eq_ignore_ascii_case("claude.ai")
        && !auth_method.eq_ignore_ascii_case("oauth_token")
    {
        return Err(anyhow!(
            "Claude Code auth method is `{auth_method}`. Usage tracking requires claude.ai OAuth. {REAUTH_HINT}"
        ));
    }

    if status.subscription_type.is_none() {
        return Err(anyhow!(
            "Claude Code is signed in, but no Claude subscription was detected. {REAUTH_HINT}"
        ));
    }

    Ok(())
}

pub(crate) fn claude_binary() -> String {
    std::env::var("BURNRATE_CLAUDE_BIN")
        .or_else(|_| std::env::var("CLAUDE_BIN"))
        .unwrap_or_else(|_| "claude".to_string())
}

pub(crate) async fn ensure_login_supported() -> Result<()> {
    let binary = super::resolve_cli(&claude_binary());
    ensure_login_supported_for(&binary).await
}

async fn ensure_login_supported_for(binary: &Path) -> Result<()> {
    let help = timeout(
        std::time::Duration::from_millis(AUTH_LOGIN_HELP_TIMEOUT_MS),
        TokioCommand::new(binary)
            .args(["auth", "login", "--help"])
            .env("PATH", super::augmented_path())
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .context("Claude Code login capability check timed out")?
    .with_context(|| format!("failed to run `{}` auth login --help", binary.display()))?;

    let stdout = String::from_utf8_lossy(&help.stdout);
    let stderr = String::from_utf8_lossy(&help.stderr);
    let combined = format!("{stdout}\n{stderr}");
    if help.status.success() && supports_auth_login_help(&combined) {
        return Ok(());
    }

    let version = claude_cli_version(binary).await;
    let detected = version
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(|value| format!(" detected {value}."))
        .unwrap_or_default();
    Err(anyhow!(
        "Claude Code CLI at `{}` does not support `claude auth login`.{} Update Claude Code or set BURNRATE_CLAUDE_BIN to a newer `claude` binary.",
        binary.display(),
        detected
    ))
}

fn supports_auth_login_help(help: &str) -> bool {
    help.contains("Sign in to your Anthropic account") && help.contains("--email")
}

async fn claude_cli_version(binary: &Path) -> Option<String> {
    let output = timeout(
        std::time::Duration::from_millis(AUTH_LOGIN_HELP_TIMEOUT_MS),
        TokioCommand::new(binary)
            .arg("--version")
            .env("PATH", super::augmented_path())
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn claude_auth_status(config_dir: Option<&str>) -> Result<ClaudeAuthStatus> {
    let binary = super::resolve_cli(&claude_binary());
    let mut command = TokioCommand::new(&binary);
    command
        .args(["auth", "status", "--json"])
        .env("PATH", super::augmented_path())
        .stdin(std::process::Stdio::null());
    // An inherited CLAUDE_CODE_OAUTH_TOKEN/ANTHROPIC_API_KEY would make the CLI
    // report env auth (loggedIn with no subscription/email) instead of the
    // account's own credential store.
    super::strip_credential_env(&mut command);
    if let Some(dir) = config_dir.filter(|value| !value.trim().is_empty()) {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    let output = timeout(
        std::time::Duration::from_millis(AUTH_STATUS_TIMEOUT_MS),
        command.output(),
    )
    .await
    .context("Claude Code auth status check timed out")?
    .context("failed to run `claude auth status --json`")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = [stderr.trim(), stdout.trim()]
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or("Claude Code auth status check failed.");
        return Err(anyhow!("{detail}"));
    }

    let stdout =
        String::from_utf8(output.stdout).context("invalid UTF-8 from Claude auth status")?;
    serde_json::from_str(stdout.trim()).context("failed to parse Claude Code auth status")
}

fn env_present(key: &str) -> bool {
    std::env::var(key)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
}

fn parse_usage_data(value: &serde_json::Value) -> Result<ClaudeUsageData> {
    if has_oauth_usage_keys(value) {
        return serde_json::from_value(value.clone()).context("failed to parse Claude Code usage");
    }
    if let Some(usage) = value.get("usage") {
        return serde_json::from_value(usage.clone()).context("failed to parse Claude Code usage");
    }
    serde_json::from_value(value.clone()).context("failed to parse Claude Code usage")
}

fn has_oauth_usage_keys(value: &serde_json::Value) -> bool {
    [
        "five_hour",
        "seven_day",
        "seven_day_oauth_apps",
        "seven_day_sonnet",
        "seven_day_opus",
        "limits",
        "extra_usage",
    ]
    .iter()
    .any(|key| value.get(key).is_some())
}

fn api_limit_by_kind(entries: &[ClaudeApiLimitEntry], kind: &str) -> Option<ClaudeUsageLimit> {
    entries.iter().find_map(|entry| {
        if entry.kind.as_deref() != Some(kind) {
            return None;
        }
        let utilization = entry.percent?;
        Some(ClaudeUsageLimit {
            utilization,
            resets_at: entry.resets_at.clone(),
        })
    })
}

fn parse_claude_oauth_usage(account: &AccountConfig, usage: ClaudeOAuthUsage) -> UsageSnapshot {
    let mut buckets = Vec::new();
    let api_limits = usage.usage.limits.as_deref().unwrap_or(&[]);
    let five_hour = usage
        .usage
        .five_hour
        .clone()
        .or_else(|| api_limit_by_kind(api_limits, "session"));
    if let Some(limit) = five_hour.as_ref() {
        buckets.push(bucket_from_oauth_limit("session-5h", "5-hour", limit));
    }
    let seven_day = usage
        .usage
        .seven_day
        .clone()
        .or_else(|| api_limit_by_kind(api_limits, "weekly_all"));
    if let Some(limit) = seven_day.as_ref() {
        buckets.push(bucket_from_oauth_limit("weekly", "Weekly", limit));
    }
    if let Some(limit) = usage.usage.seven_day_oauth_apps.as_ref() {
        buckets.push(bucket_from_oauth_limit(
            "weekly-oauth-apps",
            "Weekly OAuth Apps",
            limit,
        ));
    }
    if let Some(limit) = usage.usage.seven_day_sonnet.as_ref() {
        buckets.push(bucket_from_oauth_limit(
            "weekly-sonnet",
            "Weekly Sonnet",
            limit,
        ));
    }
    if let Some(limit) = usage.usage.seven_day_opus.as_ref() {
        buckets.push(bucket_from_oauth_limit("weekly-opus", "Weekly Opus", limit));
    }
    let mut seen_scoped = std::collections::HashSet::new();
    for entry in api_limits {
        if entry.kind.as_deref() != Some("weekly_scoped") {
            continue;
        }
        let Some(utilization) = entry.percent else {
            continue;
        };
        let Some(display_name) = entry
            .scope
            .as_ref()
            .and_then(|s| s.model.as_ref())
            .and_then(|m| m.display_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut slug: String = display_name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        while slug.contains("--") {
            slug = slug.replace("--", "-");
        }
        let slug = slug.trim_matches('-').to_string();
        if slug.is_empty() || !seen_scoped.insert(slug.clone()) {
            continue;
        }
        // Skip duplicates already populated by legacy seven_day_sonnet / seven_day_opus.
        let id = format!("weekly-{slug}");
        if buckets.iter().any(|b| b.id == id) {
            continue;
        }
        buckets.push(bucket_from_oauth_limit(
            id,
            format!("Weekly {display_name}"),
            &ClaudeUsageLimit {
                utilization,
                resets_at: entry.resets_at.clone(),
            },
        ));
    }
    if let Some(extra) = usage
        .usage
        .extra_usage
        .as_ref()
        .filter(|extra| extra.is_enabled)
        && let Some(bucket) = bucket_from_extra_usage(extra)
    {
        buckets.push(bucket);
    }

    let subscription = subscription_from_oauth(
        usage.subscription_type.as_deref(),
        usage.rate_limit_tier.as_deref(),
        usage
            .usage
            .extra_usage
            .as_ref()
            .map(|extra| extra.is_enabled),
    );
    let quota = primary_quota(&buckets);
    let status = overall_status(&buckets);

    UsageSnapshot {
        account_id: account.id.clone(),
        provider: account.provider,
        label: account.label.clone(),
        status,
        subscription,
        usage_buckets: buckets,
        quota,
        email: usage.email,
        message: None,
        fetched_at: Utc::now(),
    }
}

fn bucket_from_oauth_limit(
    id: impl Into<String>,
    label: impl Into<String>,
    limit: &ClaudeUsageLimit,
) -> UsageBucketSnapshot {
    let used = limit.utilization.clamp(0.0, 100.0);
    bucket_from_parts(
        id,
        label,
        None,
        QuotaSnapshot {
            used,
            limit: Some(100.0),
            remaining: Some((100.0 - used).max(0.0)),
            unit: "%".to_string(),
            reset_at: reset_from_value(&limit.resets_at),
        },
    )
}

fn bucket_from_extra_usage(extra: &ClaudeExtraUsage) -> Option<UsageBucketSnapshot> {
    let used = extra
        .used_credits
        .or(extra.utilization)
        .or_else(|| extra.monthly_limit.map(|_| 0.0))?;
    Some(bucket_from_parts(
        "extra-usage",
        "Extra usage",
        None,
        QuotaSnapshot {
            used,
            limit: extra.monthly_limit,
            remaining: extra.monthly_limit.map(|limit| (limit - used).max(0.0)),
            unit: if extra.used_credits.is_some() {
                "credits".to_string()
            } else {
                "%".to_string()
            },
            reset_at: None,
        },
    ))
}

fn subscription_from_oauth(
    subscription_type: Option<&str>,
    rate_limit_tier: Option<&str>,
    extra_usage_enabled: Option<bool>,
) -> Option<SubscriptionSnapshot> {
    subscription_from_json(
        &json!({
            "subscriptionType": subscription_type,
            "rateLimitTier": rate_limit_tier,
            "extraUsageEnabled": extra_usage_enabled,
        }),
        "claude-code-oauth",
        &["/subscriptionType", "/plan"],
    )
}

fn reset_from_value(value: &serde_json::Value) -> Option<DateTime<Utc>> {
    if let Some(text) = value.as_str() {
        return chrono::DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|value| value.with_timezone(&Utc));
    }
    let millis = value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|value| i64::try_from(value).ok()))?;
    let millis = if millis < 10_000_000_000 {
        millis * 1000
    } else {
        millis
    };
    Utc.timestamp_millis_opt(millis).single()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn claude_code_user_agent() -> String {
    format!("claude-code/{}", claude_cli_version_cached())
}

/// The User-Agent the CLI itself sends to the OAuth token endpoint
/// (`claude-cli/<version> (external, cli)`).
fn claude_cli_user_agent() -> String {
    format!("claude-cli/{} (external, cli)", claude_cli_version_cached())
}

fn claude_cli_version_cached() -> String {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(detect_claude_cli_version).clone()
}

fn detect_claude_cli_version() -> String {
    let mut command = Command::new(super::resolve_cli(&claude_binary()));
    command
        .arg("--version")
        .env("PATH", super::augmented_path());
    super::strip_credential_env_std(&mut command);
    let output = command.output();
    match output {
        Ok(output) if output.status.success() => {
            let raw = String::from_utf8_lossy(&output.stdout);
            raw.split_whitespace()
                .next()
                .unwrap_or(FALLBACK_CLAUDE_CLI_VERSION)
                .to_string()
        }
        _ => FALLBACK_CLAUDE_CLI_VERSION.to_string(),
    }
}

fn should_check_claude_auth(account: &AccountConfig) -> bool {
    account.endpoint_override.is_none() && !env_present("BURNRATE_CLAUDE_USAGE_URL")
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, header, method, path},
    };

    use super::*;
    use crate::models::{SecretStorageMode, SnapshotStatus, SubscriptionPlan};

    fn account() -> AccountConfig {
        AccountConfig {
            id: "claude-code-local".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude Code".to_string(),
            enabled: true,
            auto_detected: true,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Plaintext,
            keyring_account: None,
            plaintext_secret: None,
            email: None,
            config_dir: None,
            aws_profile: None,
            aws_region: None,
            aws_monthly_budget_usd: None,
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: crate::models::RefreshPolicy::Inherit,
            monthly_budget_usd: None,
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn auth_status(
        logged_in: bool,
        auth_method: Option<&str>,
        api_provider: Option<&str>,
        subscription_type: Option<&str>,
    ) -> ClaudeAuthStatus {
        ClaudeAuthStatus {
            logged_in,
            auth_method: auth_method.map(ToString::to_string),
            api_provider: api_provider.map(ToString::to_string),
            subscription_type: subscription_type.map(ToString::to_string),
            email: None,
        }
    }

    #[test]
    fn parses_claude_code_credentials() {
        let creds = parse_credential_json(
            r#"{
                "claudeAiOauth": {
                    "accessToken": "sk-ant-oat01-test",
                    "refreshToken": "sk-ant-ort01-test",
                    "expiresAt": 1769163729172,
                    "scopes": [
                        "user:file_upload",
                        "user:inference",
                        "user:mcp_servers",
                        "user:profile",
                        "user:sessions:claude_code"
                    ],
                    "subscriptionType": "max",
                    "rateLimitTier": "default_claude_max_20x"
                }
            }"#,
        )
        .unwrap();

        assert_eq!(creds.claude_ai_oauth.access_token, "sk-ant-oat01-test");
        assert_eq!(
            creds.claude_ai_oauth.subscription_type.as_deref(),
            Some("max")
        );
        assert_eq!(
            creds.claude_ai_oauth.rate_limit_tier.as_deref(),
            Some("default_claude_max_20x")
        );
        assert!(
            creds
                .claude_ai_oauth
                .scopes
                .iter()
                .any(|scope| scope == PROFILE_SCOPE)
        );
    }

    #[test]
    fn rejects_inference_only_credentials() {
        let creds = parse_credential_json(
            r#"{
                "claudeAiOauth": {
                    "accessToken": "sk-ant-oat01-test",
                    "refreshToken": "sk-ant-ort01-test",
                    "expiresAt": 1769163729172,
                    "scopes": ["user:inference"],
                    "subscriptionType": "max"
                }
            }"#,
        )
        .unwrap();

        let error = validate_oauth_credentials(&creds.claude_ai_oauth)
            .unwrap_err()
            .to_string();

        assert!(error.contains("inference-only token"));
        assert!(error.contains("claude auth login"));
    }

    #[test]
    fn validates_claude_ai_auth_status() {
        let status = auth_status(true, Some("claude.ai"), Some("firstParty"), Some("max"));

        validate_auth_status(&status).unwrap();
    }

    #[test]
    fn accepts_legacy_oauth_token_auth_status() {
        let status = auth_status(true, Some("oauth_token"), Some("firstParty"), Some("pro"));

        validate_auth_status(&status).unwrap();
    }

    #[test]
    fn rejects_signed_out_auth_status() {
        let status = auth_status(false, None, Some("firstParty"), None);
        let error = validate_auth_status(&status).unwrap_err().to_string();

        assert!(error.contains("not signed in"));
        assert!(error.contains("claude auth login"));
    }

    #[test]
    fn rejects_third_party_auth_status() {
        let status = auth_status(true, Some("claude.ai"), Some("bedrock"), Some("max"));
        let error = validate_auth_status(&status).unwrap_err().to_string();

        assert!(error.contains("third-party provider"));
        assert!(error.contains("first-party OAuth"));
    }

    #[test]
    fn rejects_auth_status_without_subscription() {
        let status = auth_status(true, Some("claude.ai"), Some("firstParty"), None);
        let error = validate_auth_status(&status).unwrap_err().to_string();

        assert!(error.contains("no Claude subscription"));
        assert!(error.contains("claude auth login"));
    }

    #[test]
    fn formats_usage_auth_errors_with_reauth_hint() {
        let message = format_usage_http_error(
            "Claude Code usage API error",
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"message":"Rate limited. Please try again later."}}"#,
        );

        assert!(message.contains("429 Too Many Requests"));
        assert!(message.contains("Rate limited"));
        assert!(message.contains("claude auth login"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn derives_current_claude_code_keychain_service_names() {
        assert_eq!(
            keychain_service_name_for(None, ""),
            "Claude Code-credentials"
        );
        assert_eq!(
            keychain_service_name_for(Some("abc"), ""),
            "Claude Code-credentials-ba7816bf"
        );
        assert_eq!(
            keychain_service_name_for(Some("abc"), "-staging-oauth"),
            "Claude Code-staging-oauth-credentials-ba7816bf"
        );
        assert_eq!(
            keychain_service_name_for(Some(""), ""),
            "Claude Code-credentials"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_service_name_isolates_per_account_dirs() {
        // The default account (no per-account dir) keeps the legacy service name,
        // so existing single-account installs read unchanged.
        assert_eq!(
            keychain_service_name_for(None, ""),
            "Claude Code-credentials"
        );
        // Two managed accounts in distinct config dirs get distinct, stable
        // service names — the basis for multi-account Keychain isolation.
        let a = keychain_service_name_for(Some("/cfg/claude-code/acct-a"), "");
        let b = keychain_service_name_for(Some("/cfg/claude-code/acct-b"), "");
        assert_ne!(a, b);
        assert_ne!(a, "Claude Code-credentials");
        assert_eq!(
            a,
            keychain_service_name_for(Some("/cfg/claude-code/acct-a"), "")
        );
    }

    #[test]
    fn maps_claude_oauth_usage_buckets_and_max_plan() {
        let snapshot = parse_claude_oauth_usage(
            &account(),
            ClaudeOAuthUsage {
                subscription_type: Some("max".to_string()),
                rate_limit_tier: Some("default_claude_max_20x".to_string()),
                email: Some("dev@example.com".to_string()),
                usage: serde_json::from_value(json!({
                    "five_hour": {
                        "utilization": 96,
                        "resets_at": "2026-06-01T17:00:00Z"
                    },
                    "seven_day": {
                        "utilization": 40,
                        "resets_at": 1780000000000_i64
                    },
                    "seven_day_oauth_apps": {
                        "utilization": 8,
                        "resets_at": "2026-06-02T18:00:00Z"
                    },
                    "seven_day_sonnet": {
                        "utilization": 12,
                        "resets_at": "2026-06-02T17:00:00Z"
                    },
                    "extra_usage": {
                        "is_enabled": true,
                        "monthly_limit": 100,
                        "used_credits": 25
                    }
                }))
                .unwrap(),
            },
        );

        let subscription = snapshot.subscription.unwrap();
        assert_eq!(subscription.plan, SubscriptionPlan::Max);
        assert_eq!(subscription.plan_label, "Max 20x");
        assert_eq!(subscription.extra_usage_enabled, Some(true));
        assert_eq!(snapshot.status, SnapshotStatus::Exhausted);
        assert_eq!(snapshot.usage_buckets[0].label, "5-hour");
        assert_eq!(snapshot.usage_buckets[1].label, "Weekly");
        assert_eq!(snapshot.usage_buckets[2].label, "Weekly OAuth Apps");
        assert_eq!(snapshot.usage_buckets[3].label, "Weekly Sonnet");
        assert_eq!(snapshot.usage_buckets[4].label, "Extra usage");
        assert_eq!(snapshot.email.as_deref(), Some("dev@example.com"));
    }

    #[test]
    fn claude_auth_status_parses_email_and_subscription() {
        let status: ClaudeAuthStatus = serde_json::from_str(
            r#"{
                "loggedIn": true,
                "authMethod": "claude.ai",
                "apiProvider": "firstParty",
                "email": "dev.urandom.io@gmail.com",
                "orgName": "dev.urandom.io@gmail.com's Organization",
                "subscriptionType": "max"
            }"#,
        )
        .unwrap();

        assert!(status.logged_in);
        assert_eq!(status.email.as_deref(), Some("dev.urandom.io@gmail.com"));
        assert_eq!(status.subscription_type.as_deref(), Some("max"));
        validate_auth_status(&status).unwrap();
    }

    #[test]
    fn claude_login_args_select_subscription_flow() {
        assert_eq!(claude_login_args(None), vec!["auth", "login"]);
        assert_eq!(
            claude_login_args(Some("a@b.com")),
            vec!["auth", "login", "--email", "a@b.com"]
        );
        // Blank emails are ignored.
        assert_eq!(claude_login_args(Some("   ")), vec!["auth", "login"]);
        assert_eq!(claude_logout_args(), vec!["auth", "logout"]);
    }

    #[test]
    fn detects_auth_login_help_surface() {
        assert!(supports_auth_login_help(
            "Usage: claude auth login [options]\n\nSign in to your Anthropic account\n\nOptions:\n  --email <email>"
        ));
        assert!(!supports_auth_login_help(
            "Usage: claude [options] [command] [prompt]\n\nCommands:\n  setup-token"
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn login_support_check_rejects_old_top_level_help() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("claude-fixture");
        std::fs::write(
            &binary,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "2.0.31 (Claude Code)"
  exit 0
fi
cat <<'EOF'
Usage: claude [options] [command] [prompt]

Commands:
  setup-token
EOF
exit 0
"#,
        )
        .unwrap();
        let mut perms = std::fs::metadata(&binary).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&binary, perms).unwrap();

        let error = ensure_login_supported_for(&binary)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("does not support `claude auth login`"));
        assert!(error.contains("2.0.31"));
    }

    #[tokio::test]
    async fn fetches_oauth_usage_with_local_credentials() {
        usage_cache()
            .lock()
            .expect("Claude usage cache should not be poisoned")
            .clear();
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(
            &credentials,
            serde_json::to_string(&json!({
                "claudeAiOauth": {
                    "accessToken": "token",
                    "refreshToken": "refresh",
                    "expiresAt": now_millis() + 120_000,
                    "scopes": [
                        "user:file_upload",
                        "user:inference",
                        "user:mcp_servers",
                        "user:profile",
                        "user:sessions:claude_code"
                    ],
                    "subscriptionType": "pro"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .and(header("authorization", "Bearer token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "five_hour": {
                    "utilization": 20,
                    "resets_at": "2026-06-01T17:00:00Z"
                }
            })))
            .mount(&server)
            .await;

        let mut account = account();
        account.credential_path = Some(credentials.to_string_lossy().to_string());
        account.endpoint_override = Some(server.uri());
        let snapshot = fetch(&Client::new(), &account).await.unwrap();

        assert_eq!(snapshot.status, SnapshotStatus::Healthy);
        assert_eq!(snapshot.subscription.unwrap().plan, SubscriptionPlan::Pro);
        assert_eq!(snapshot.quota.unwrap().used, 20.0);

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let headers = &requests[0].headers;
        assert_eq!(
            headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer token")
        );
        assert_eq!(
            headers
                .get("anthropic-beta")
                .and_then(|value| value.to_str().ok()),
            Some(ANTHROPIC_BETA)
        );
        assert_eq!(
            headers.get("accept").and_then(|value| value.to_str().ok()),
            Some("application/json, text/plain, */*")
        );
        assert_eq!(
            headers
                .get("content-type")
                .and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        assert!(
            headers
                .get("user-agent")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with("claude-code/"))
        );
        assert!(headers.get("x-api-key").is_none());
        assert!(headers.get("anthropic-version").is_none());
    }

    #[tokio::test]
    async fn uses_cached_claude_usage_when_api_is_temporarily_limited() {
        usage_cache()
            .lock()
            .expect("Claude usage cache should not be poisoned")
            .clear();
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(
            &credentials,
            serde_json::to_string(&json!({
                "claudeAiOauth": {
                    "accessToken": "token",
                    "refreshToken": "refresh",
                    "expiresAt": now_millis() + 120_000,
                    "scopes": [
                        "user:file_upload",
                        "user:inference",
                        "user:mcp_servers",
                        "user:profile",
                        "user:sessions:claude_code"
                    ],
                    "subscriptionType": "max",
                    "rateLimitTier": "default_claude_max_20x"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let ok_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "five_hour": {
                    "utilization": 40,
                    "resets_at": "2026-06-01T17:00:00Z"
                }
            })))
            .mount(&ok_server)
            .await;

        let mut account = account();
        account.id = "claude-code-stale".to_string();
        account.credential_path = Some(credentials.to_string_lossy().to_string());
        account.endpoint_override = Some(ok_server.uri());

        let snapshot = fetch(&Client::new(), &account).await.unwrap();
        assert_eq!(snapshot.status, SnapshotStatus::Healthy);
        assert_eq!(snapshot.quota.unwrap().used, 40.0);

        {
            let mut cache = usage_cache()
                .lock()
                .expect("Claude usage cache should not be poisoned");
            cache.get_mut(&account.id).unwrap().last_attempt_at =
                now_millis().saturating_sub(USAGE_CACHE_TTL_MS + 1);
        }

        let limited_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "error": {
                    "type": "rate_limit_error",
                    "message": "Rate limited. Please try again later."
                }
            })))
            .mount(&limited_server)
            .await;
        account.endpoint_override = Some(limited_server.uri());

        let snapshot = fetch(&Client::new(), &account).await.unwrap();
        assert_eq!(snapshot.status, SnapshotStatus::Stale);
        assert_eq!(snapshot.quota.unwrap().used, 40.0);
        assert!(
            snapshot
                .message
                .unwrap()
                .contains("Rate limited. Please try again later.")
        );
    }

    fn loaded_from_file(path: &Path) -> LoadedCredentials {
        let raw = std::fs::read_to_string(path).unwrap();
        LoadedCredentials {
            parsed: parse_credential_json(&raw).unwrap(),
            raw: raw.clone(),
            source: CredentialSource::File(path.to_path_buf()),
        }
    }

    fn expired_credential_json(expires_at: u64) -> String {
        serde_json::to_string(&json!({
            "claudeAiOauth": {
                "accessToken": "old-access",
                "refreshToken": "old-refresh",
                "expiresAt": expires_at,
                "scopes": ["user:inference", "user:profile"],
                "subscriptionType": "max",
                "unknownOauthKey": "keep-me"
            },
            "unknownTopLevelKey": true
        }))
        .unwrap()
    }

    #[test]
    fn refresh_decision_gates_on_managed_dir_and_expiry() {
        let now: u64 = 1_750_000_000_000;
        let oauth = |expires_at: u64| OAuthCredentials {
            access_token: "token".to_string(),
            refresh_token: "refresh".to_string(),
            expires_at,
            scopes: vec![INFERENCE_SCOPE.to_string(), PROFILE_SCOPE.to_string()],
            subscription_type: Some("max".to_string()),
            rate_limit_tier: None,
        };

        // System-default store (no managed dir): never refresh.
        let unmanaged = account();
        assert_eq!(
            refresh_decision(&unmanaged, &oauth(now + TOKEN_REFRESH_MARGIN_MS + 1), now),
            RefreshDecision::NotNeeded
        );
        assert_eq!(
            refresh_decision(&unmanaged, &oauth(now + 1), now),
            RefreshDecision::NearExpiryUnmanaged
        );
        assert_eq!(
            refresh_decision(&unmanaged, &oauth(now), now),
            RefreshDecision::ExpiredUnmanaged
        );

        // Burnrate-managed CLI dir: refresh when expired or near expiry.
        let managed_dir = crate::config::config_dir()
            .unwrap()
            .join("cli")
            .join("claude-code")
            .join("refresh-test");
        let mut managed = account();
        managed.config_dir = Some(managed_dir.to_string_lossy().to_string());
        assert_eq!(
            refresh_decision(&managed, &oauth(now + TOKEN_REFRESH_MARGIN_MS + 1), now),
            RefreshDecision::NotNeeded
        );
        assert_eq!(
            refresh_decision(&managed, &oauth(now + 1), now),
            RefreshDecision::Refresh
        );
        assert_eq!(
            refresh_decision(&managed, &oauth(now), now),
            RefreshDecision::Refresh
        );

        // A managed-looking dir outside the config root never qualifies.
        let mut outside = account();
        outside.config_dir = Some("/tmp/not-burnrate/cli/claude-code/x".to_string());
        assert_eq!(
            refresh_decision(&outside, &oauth(now), now),
            RefreshDecision::ExpiredUnmanaged
        );
    }

    #[tokio::test]
    async fn refresh_rotates_tokens_and_preserves_unknown_fields() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(&credentials, expired_credential_json(1)).unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/"))
            .and(header("anthropic-beta", ANTHROPIC_BETA))
            .and(body_partial_json(json!({
                "grant_type": "refresh_token",
                "refresh_token": "old-refresh",
                "client_id": CLAUDE_OAUTH_CLIENT_ID,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new-access",
                "refresh_token": "new-refresh",
                "expires_in": 28_800,
                "token_type": "Bearer"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let loaded = loaded_from_file(&credentials);
        let before = now_millis();
        let refreshed = refresh_oauth_credentials(&Client::new(), &server.uri(), &loaded)
            .await
            .unwrap();

        assert_eq!(refreshed.parsed.claude_ai_oauth.access_token, "new-access");
        assert_eq!(
            refreshed.parsed.claude_ai_oauth.refresh_token,
            "new-refresh"
        );
        assert!(refreshed.parsed.claude_ai_oauth.expires_at >= before + 28_800_000);

        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&credentials).unwrap()).unwrap();
        assert_eq!(
            persisted.pointer("/claudeAiOauth/accessToken"),
            Some(&json!("new-access"))
        );
        assert_eq!(
            persisted.pointer("/claudeAiOauth/refreshToken"),
            Some(&json!("new-refresh"))
        );
        assert_eq!(
            persisted.pointer("/claudeAiOauth/unknownOauthKey"),
            Some(&json!("keep-me"))
        );
        assert_eq!(persisted.pointer("/unknownTopLevelKey"), Some(&json!(true)));
        assert_eq!(
            persisted.pointer("/claudeAiOauth/subscriptionType"),
            Some(&json!("max"))
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&credentials)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .headers
                .get("user-agent")
                .and_then(|value| value.to_str().ok())
                .is_some_and(
                    |value| value.starts_with("claude-cli/") && value.ends_with("(external, cli)")
                )
        );
    }

    #[tokio::test]
    async fn refresh_keeps_existing_refresh_token_when_response_omits_it() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(&credentials, expired_credential_json(1)).unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new-access",
                "expires_in": 28_800
            })))
            .mount(&server)
            .await;

        let loaded = loaded_from_file(&credentials);
        let refreshed = refresh_oauth_credentials(&Client::new(), &server.uri(), &loaded)
            .await
            .unwrap();

        assert_eq!(
            refreshed.parsed.claude_ai_oauth.refresh_token,
            "old-refresh"
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&credentials).unwrap()).unwrap();
        assert_eq!(
            persisted.pointer("/claudeAiOauth/refreshToken"),
            Some(&json!("old-refresh"))
        );
    }

    #[tokio::test]
    async fn refresh_surfaces_http_errors_and_leaves_credentials_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        let original = expired_credential_json(1);
        std::fs::write(&credentials, &original).unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "error": { "type": "rate_limit_error", "message": "Rate limited." }
            })))
            .mount(&server)
            .await;

        let loaded = loaded_from_file(&credentials);
        let failure = refresh_oauth_credentials(&Client::new(), &server.uri(), &loaded)
            .await
            .unwrap_err();

        assert!(!failure.token_consumed);
        let error = failure.error.to_string();
        assert!(error.contains("Claude OAuth token refresh error"));
        assert!(error.contains("429"));
        assert!(error.contains("Rate limited."));
        assert_eq!(std::fs::read_to_string(&credentials).unwrap(), original);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refresh_persistence_failure_marks_token_consumed() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(&credentials, expired_credential_json(1)).unwrap();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "new-access",
                "expires_in": 28_800
            })))
            .mount(&server)
            .await;

        let loaded = loaded_from_file(&credentials);
        // Make the directory read-only so persistence fails after the exchange
        // has already succeeded (the rotated refresh token is consumed).
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let failure = refresh_oauth_credentials(&Client::new(), &server.uri(), &loaded)
            .await
            .unwrap_err();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(failure.token_consumed);
        assert!(failure.error.to_string().contains("failed to create"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn security_quote_escapes_quotes_and_backslashes() {
        assert_eq!(security_quote("plain"), r#""plain""#);
        assert_eq!(
            security_quote(r#"{"key":"va\lue"}"#),
            r#""{\"key\":\"va\\lue\"}""#
        );
    }

    #[tokio::test]
    async fn fetch_reports_expired_token_without_refreshing_unmanaged_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        std::fs::write(&credentials, expired_credential_json(1)).unwrap();

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(0)
            .mount(&server)
            .await;

        let mut account = account();
        account.id = "claude-code-refresh-unmanaged".to_string();
        account.credential_path = Some(credentials.to_string_lossy().to_string());
        account.endpoint_override = Some(server.uri());

        let error = fetch(&Client::new(), &account)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("Claude Code OAuth token is expired"));
        assert!(error.contains("claude auth login"));
    }

    #[tokio::test]
    async fn setup_token_falls_back_to_messages_unified_headers_and_caches_scope() {
        let server = MockServer::start().await;

        // First poll hits `/api/oauth/usage` once and receives 403 user:profile scope error.
        Mock::given(method("GET"))
            .and(path("/api/oauth/usage"))
            .and(header("authorization", "Bearer sk-ant-oat01-long-lived"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "type": "error",
                "error": {
                    "type": "permission_error",
                    "message": "OAuth token does not meet scope requirement user:profile"
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        // Probe hits `/v1/messages` and parses both 5h and 7d unified rate-limit headers.
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("authorization", "Bearer sk-ant-oat01-long-lived"))
            .and(header("anthropic-version", ANTHROPIC_VERSION))
            .and(header("x-app", "cli"))
            .and(body_partial_json(json!({
                "model": MESSAGES_PROBE_MODEL,
                "max_tokens": 1
            })))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("anthropic-ratelimit-unified-5h-utilization", "0.18")
                    .insert_header("anthropic-ratelimit-unified-5h-reset", "1797197400")
                    .insert_header("anthropic-ratelimit-unified-5h-status", "allowed")
                    .insert_header("anthropic-ratelimit-unified-7d-utilization", "0.81")
                    .insert_header("anthropic-ratelimit-unified-7d-reset", "1797260400")
                    .insert_header("anthropic-ratelimit-unified-7d-status", "allowed_warning")
                    .set_body_json(json!({ "id": "msg_test", "type": "message" })),
            )
            .expect(2)
            .mount(&server)
            .await;

        let mut account = account();
        account.id = "claude-setup-token-test".to_string();
        account.auto_detected = false;
        account.secret_storage = SecretStorageMode::Plaintext;
        account.plaintext_secret = Some("sk-ant-oat01-long-lived".to_string());
        account.endpoint_override = Some(format!("{}/api/oauth/usage", server.uri()));
        invalidate_cache(&account.id);

        // First fetch: /api/oauth/usage (403) -> /v1/messages (200).
        let snap1 = fetch_with_force(&Client::new(), &account, true)
            .await
            .unwrap();
        assert_eq!(snap1.usage_buckets.len(), 2);
        assert_eq!(snap1.usage_buckets[0].id, "session-5h");
        assert!((snap1.usage_buckets[0].used - 18.0).abs() < 0.01);
        assert_eq!(
            snap1.usage_buckets[0].reset_at,
            Utc.timestamp_opt(1_797_197_400, 0).single()
        );
        assert_eq!(snap1.usage_buckets[1].id, "weekly");
        assert!((snap1.usage_buckets[1].used - 81.0).abs() < 0.01);
        assert_eq!(snap1.status, SnapshotStatus::Warning);

        // Second forced fetch: remembers inference-only scope and goes directly to /v1/messages
        // (verified by `/api/oauth/usage` expect(1) and `/v1/messages` expect(2)).
        let snap2 = fetch_with_force(&Client::new(), &account, true)
            .await
            .unwrap();
        assert_eq!(snap2.usage_buckets.len(), 2);
        assert!((snap2.usage_buckets[1].used - 81.0).abs() < 0.01);

        invalidate_cache(&account.id);
    }

    #[tokio::test]
    async fn setup_token_handles_7d_only_and_429_exhausted_headers() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/api/oauth/usage"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "error": { "type": "permission_error", "message": "requires user:profile" }
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("anthropic-ratelimit-unified-7d-utilization", "1.0")
                    .insert_header("anthropic-ratelimit-unified-7d-reset", "1797264000")
                    .insert_header("anthropic-ratelimit-unified-7d-status", "rejected")
                    .insert_header("anthropic-ratelimit-unified-status", "rejected")
                    .set_body_json(json!({
                        "error": { "type": "rate_limit_error", "message": "Rate limit exceeded" }
                    })),
            )
            .mount(&server)
            .await;

        let mut account = account();
        account.id = "claude-setup-token-429-test".to_string();
        account.auto_detected = false;
        account.secret_storage = SecretStorageMode::Plaintext;
        account.plaintext_secret = Some("sk-ant-oat01-exhausted".to_string());
        account.endpoint_override = Some(format!("{}/api/oauth/usage", server.uri()));
        invalidate_cache(&account.id);

        let snap = fetch_with_force(&Client::new(), &account, true)
            .await
            .unwrap();
        assert_eq!(snap.status, SnapshotStatus::Exhausted);
        assert_eq!(snap.usage_buckets.len(), 1);
        assert_eq!(snap.usage_buckets[0].id, "weekly");
        assert!((snap.usage_buckets[0].used - 100.0).abs() < 0.01);

        invalidate_cache(&account.id);
    }

    #[test]
    fn parses_new_limits_array_when_legacy_fields_are_null() {
        let payload = json!({
            "five_hour": null,
            "seven_day": null,
            "seven_day_opus": null,
            "seven_day_sonnet": null,
            "limits": [
                {
                    "kind": "session",
                    "percent": 34.5,
                    "resets_at": "2026-12-13T20:00:00Z"
                },
                {
                    "kind": "weekly_all",
                    "percent": 62.0,
                    "resets_at": "2026-12-18T00:00:00Z"
                },
                {
                    "kind": "weekly_scoped",
                    "percent": 15.0,
                    "resets_at": "2026-12-18T00:00:00Z",
                    "scope": { "model": { "display_name": "Sonnet" } }
                }
            ]
        });
        let usage = parse_usage_data(&payload).unwrap();
        let snap = parse_claude_oauth_usage(
            &account(),
            ClaudeOAuthUsage {
                subscription_type: Some("max".to_string()),
                rate_limit_tier: None,
                usage,
                email: None,
            },
        );
        assert_eq!(snap.usage_buckets.len(), 3);
        assert_eq!(snap.usage_buckets[0].id, "session-5h");
        assert!((snap.usage_buckets[0].used - 34.5).abs() < 0.01);
        assert_eq!(snap.usage_buckets[1].id, "weekly");
        assert!((snap.usage_buckets[1].used - 62.0).abs() < 0.01);
        assert_eq!(snap.usage_buckets[2].id, "weekly-sonnet");
        assert_eq!(snap.usage_buckets[2].label, "Weekly Sonnet");
    }

    #[test]
    fn handles_explicit_null_limits_and_derives_messages_url_safely() {
        let payload = json!({
            "five_hour": { "utilization": 12.0, "resets_at": "2026-12-13T20:00:00Z" },
            "seven_day": null,
            "limits": null
        });
        let usage = parse_usage_data(&payload).unwrap();
        assert!(usage.limits.is_none());
        assert_eq!(usage.five_hour.as_ref().unwrap().utilization, 12.0);

        // Query strings and custom proxy prefixes rewrite cleanly without leaking to prod.
        assert_eq!(
            derive_messages_url_from_usage("https://proxy.example/claude/api/oauth/usage?v=1")
                .unwrap(),
            "https://proxy.example/claude/v1/messages"
        );
        assert_eq!(
            derive_messages_url_from_usage(DEFAULT_USAGE_ENDPOINT).unwrap(),
            DEFAULT_MESSAGES_ENDPOINT
        );

        // Non-scope permission_error must NOT be misclassified as missing user:profile.
        assert!(!is_missing_profile_scope(
            r#"{"error":{"type":"permission_error","message":"Organization suspended"}}"#
        ));
        assert!(is_missing_profile_scope(
            r#"{"error":{"type":"permission_error","message":"OAuth token does not meet scope requirement user:profile"}}"#
        ));

        // Representative-claim-only 429 headers with zero reset clamp reset to None.
        let mut headers = HeaderMap::new();
        headers.insert(
            "anthropic-ratelimit-unified-status",
            "rejected".parse().unwrap(),
        );
        headers.insert(
            "anthropic-ratelimit-unified-representative-claim",
            "FIVE_HOUR".parse().unwrap(),
        );
        headers.insert("anthropic-ratelimit-unified-reset", "0".parse().unwrap());
        let parsed = parse_unified_ratelimit_headers(&headers).unwrap();
        let fh = parsed.five_hour.unwrap();
        assert_eq!(fh.utilization, 100.0);
        assert!(fh.resets_at.is_null());
    }

    #[tokio::test]
    async fn live_oauth_profile_overrides_stale_keychain_subscription_after_downgrade() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = dir.path().join(".credentials.json");
        // Simulates a user who originally logged in on Max 20x (stale Keychain metadata)
        // and later downgraded to Claude Pro ($20/mo).
        std::fs::write(
            &credentials,
            serde_json::to_string(&json!({
                "claudeAiOauth": {
                    "accessToken": "sk-ant-oat01-downgraded",
                    "refreshToken": "refresh",
                    "expiresAt": now_millis() + 120_000,
                    "scopes": ["user:inference", "user:profile"],
                    "subscriptionType": "max",
                    "rateLimitTier": "default_claude_max_20x"
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/oauth/usage"))
            .and(header("authorization", "Bearer sk-ant-oat01-downgraded"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "five_hour": { "utilization": 1.0, "resets_at": "2026-12-13T23:30:00Z" },
                "seven_day": { "utilization": 2.0, "resets_at": "2026-12-18T08:00:00Z" }
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/oauth/profile"))
            .and(header("authorization", "Bearer sk-ant-oat01-downgraded"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "account": {
                    "email": "brink.james@gmail.com",
                    "has_claude_max": false,
                    "has_claude_pro": true
                },
                "organization": {
                    "organization_type": "claude_pro",
                    "rate_limit_tier": "default_claude_ai"
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let mut account = account();
        account.id = "claude-downgrade-test".to_string();
        account.credential_path = Some(credentials.to_string_lossy().to_string());
        account.endpoint_override = Some(format!("{}/api/oauth/usage", server.uri()));
        invalidate_cache(&account.id);

        let snap = fetch_with_force(&Client::new(), &account, true)
            .await
            .unwrap();
        let sub = snap.subscription.unwrap();
        assert_eq!(sub.plan, SubscriptionPlan::Pro);
        assert_eq!(sub.plan_label, "Pro");
        assert_eq!(sub.rate_limit_tier.as_deref(), Some("default_claude_ai"));
        assert_eq!(snap.email.as_deref(), Some("brink.james@gmail.com"));

        // Verify URL derivation for custom proxies and non-/usage single-endpoint mocks
        assert_eq!(
            derive_profile_url_from_usage("https://proxy.example/claude/api/oauth/usage?v=1")
                .unwrap()
                .as_deref(),
            Some("https://proxy.example/claude/api/oauth/profile")
        );
        assert_eq!(
            derive_profile_url_from_usage("http://127.0.0.1:9999").unwrap(),
            None
        );

        invalidate_cache(&account.id);
    }
}
