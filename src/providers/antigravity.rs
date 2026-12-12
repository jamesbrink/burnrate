//! Google Antigravity (`agy`) quota provider.
//!
//! Reads live quota via the official `agy usage --json` CLI subcommand and
//! account identity via `agy login --status`. Supports macOS and Linux
//! auto-discovery across common install locations and `~/.gemini/antigravity*`.

use std::{path::PathBuf, process::Stdio, time::Duration};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use tokio::{process::Command, time::timeout};

use crate::{
    config::default_auto_account,
    models::{AccountConfig, ProviderKind, QuotaSnapshot, UsageBucketSnapshot, UsageSnapshot},
};

use super::{bucket_from_parts, overall_status, primary_quota};

const AGY_USAGE_TIMEOUT: Duration = Duration::from_secs(20);
const AGY_STATUS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct AgyUsageEnvelope {
    status: Option<String>,
    command: Option<AgyUsageCommand>,
}

#[derive(Debug, Deserialize)]
struct AgyUsageCommand {
    data: Option<AgyUsageData>,
}

#[derive(Debug, Deserialize)]
struct AgyUsageData {
    #[serde(default)]
    groups: Vec<AgyQuotaGroup>,
}

#[derive(Debug, Deserialize)]
struct AgyQuotaGroup {
    name: String,
    #[serde(default)]
    buckets: Vec<AgyQuotaBucket>,
}

#[derive(Debug, Deserialize)]
struct AgyQuotaBucket {
    id: String,
    name: String,
    #[serde(default)]
    window: Option<String>,
    remaining_fraction: f64,
    #[serde(default)]
    reset_time: Option<String>,
}

pub(crate) fn agy_binary_name() -> String {
    std::env::var("BURNRATE_AGY_BIN")
        .or_else(|_| std::env::var("AGY_BIN"))
        .unwrap_or_else(|_| "agy".to_string())
}

/// Auto-detect Google Antigravity on macOS / Linux when either the `agy` CLI is
/// discoverable on PATH / common dirs or `~/.gemini/antigravity-cli` exists.
pub(crate) fn detect() -> Option<AccountConfig> {
    let binary = super::resolve_cli(&agy_binary_name());
    let has_binary = binary.is_absolute() && binary.exists();

    let gemini_dir = dirs::home_dir().map(|h| h.join(".gemini"));
    let cli_dir = gemini_dir
        .as_ref()
        .map(|g| g.join("antigravity-cli"))
        .filter(|p| p.exists());
    let app_dir = gemini_dir
        .as_ref()
        .map(|g| g.join("antigravity"))
        .filter(|p| p.exists());

    let cred_path = cli_dir
        .or(app_dir)
        .or_else(|| has_binary.then(|| PathBuf::from(&binary)))?;

    if !has_binary && !cred_path.exists() {
        return None;
    }

    Some(default_auto_account(
        "antigravity-local",
        ProviderKind::Antigravity,
        "Antigravity",
        cred_path,
    ))
}

pub(crate) async fn fetch(account: &AccountConfig) -> Result<UsageSnapshot> {
    let binary = super::resolve_cli(&agy_binary_name());
    let (usage_out, status_email) = tokio::join!(run_agy_usage(&binary), read_agy_email(&binary),);

    let raw_json = usage_out?;
    let email = status_email.or_else(|| account.email.clone());
    parse_agy_usage_json(account, &raw_json, email)
}

async fn run_agy_usage(binary: &PathBuf) -> Result<String> {
    let mut cmd = Command::new(binary);
    cmd.args(["usage", "--json"])
        .env("PATH", super::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    super::strip_credential_env(&mut cmd);

    let output = timeout(AGY_USAGE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| anyhow!("`agy usage --json` timed out after 20s"))?
        .with_context(|| {
            format!(
                "failed to run `{}` — install Antigravity CLI or set BURNRATE_AGY_BIN",
                binary.display()
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(anyhow!(
            "Antigravity `agy usage --json` failed: {}",
            if detail.is_empty() {
                "not signed in — run `agy login`".to_string()
            } else {
                detail
            }
        ));
    }

    String::from_utf8(output.stdout).context("`agy usage --json` returned invalid UTF-8")
}

pub(crate) async fn read_agy_email(binary: &PathBuf) -> Option<String> {
    let mut cmd = Command::new(binary);
    cmd.args(["login", "--status"])
        .env("PATH", super::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    super::strip_credential_env(&mut cmd);

    let output = timeout(AGY_STATUS_TIMEOUT, cmd.output()).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_login_status_email(&text)
}

pub(crate) fn parse_login_status_email(output: &str) -> Option<String> {
    // Example: "Signed in as user@example.com (Google OAuth)."
    for token in output.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            !c.is_alphanumeric() && c != '@' && c != '.' && c != '-' && c != '_' && c != '+'
        });
        if cleaned.contains('@') && cleaned.contains('.') {
            return Some(cleaned.to_string());
        }
    }
    None
}

pub(crate) fn parse_agy_usage_json(
    account: &AccountConfig,
    raw: &str,
    email: Option<String>,
) -> Result<UsageSnapshot> {
    // Strip any leading spinner text before the first JSON object `{`.
    let json_slice = raw.find('{').map(|idx| &raw[idx..]).unwrap_or(raw).trim();
    let envelope: AgyUsageEnvelope =
        serde_json::from_str(json_slice).context("failed to decode `agy usage --json` payload")?;

    if let Some(status) = envelope.status.as_deref()
        && !status.eq_ignore_ascii_case("SUCCESS")
    {
        return Err(anyhow!("Antigravity usage returned status `{status}`"));
    }

    let groups = envelope
        .command
        .and_then(|c| c.data)
        .map(|d| d.groups)
        .unwrap_or_default();

    let mut buckets: Vec<UsageBucketSnapshot> = Vec::new();
    for group in groups {
        let short_group = shorten_group_name(&group.name);
        for bucket in group.buckets {
            let remaining_pct = (bucket.remaining_fraction.clamp(0.0, 1.0)) * 100.0;
            let used_pct = (100.0 - remaining_pct).clamp(0.0, 100.0);
            let reset_at = bucket
                .reset_time
                .as_deref()
                .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
                .map(|dt| dt.with_timezone(&Utc));
            let window_label = match bucket.window.as_deref() {
                Some("5h") => "5-hour",
                Some("weekly") => "Weekly",
                Some(other) if !other.is_empty() => other,
                _ => bucket.name.as_str(),
            };
            let label = format!("{short_group} · {window_label}");
            buckets.push(bucket_from_parts(
                bucket.id,
                label,
                bucket.window,
                QuotaSnapshot {
                    used: used_pct,
                    limit: Some(100.0),
                    remaining: Some(remaining_pct),
                    unit: "%".to_string(),
                    reset_at,
                },
            ));
        }
    }

    if buckets.is_empty() {
        return Err(anyhow!(
            "Antigravity returned no quota buckets. Run `agy login` to verify your session."
        ));
    }

    let status = overall_status(&buckets);
    let quota = primary_quota(&buckets);

    Ok(UsageSnapshot {
        account_id: account.id.clone(),
        provider: ProviderKind::Antigravity,
        label: account.label.clone(),
        status,
        email,
        subscription: None,
        usage_buckets: buckets,
        quota,
        message: None,
        fetched_at: Utc::now(),
    })
}

fn shorten_group_name(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    if lower.contains("gemini") {
        "Gemini"
    } else if lower.contains("claude") || lower.contains("gpt") {
        "Claude / GPT"
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{RefreshPolicy, SecretStorageMode, SnapshotStatus};

    fn test_account() -> AccountConfig {
        AccountConfig {
            id: "antigravity-local".to_string(),
            provider: ProviderKind::Antigravity,
            label: "Antigravity".to_string(),
            enabled: true,
            auto_detected: true,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Keyring,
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
            refresh_policy: RefreshPolicy::Inherit,
            monthly_budget_usd: None,
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn parses_real_agy_usage_json_with_multiple_groups() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.685,"reset_time":"2026-12-17T23:40:07Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.15,"reset_time":"2026-12-12T00:40:07Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1.0}]}]}}}"#;

        let snap = parse_agy_usage_json(&test_account(), raw, Some("user@example.com".to_string()))
            .unwrap();

        assert_eq!(snap.status, SnapshotStatus::Warning);
        assert_eq!(snap.email.as_deref(), Some("user@example.com"));
        assert_eq!(snap.usage_buckets.len(), 3);
        assert_eq!(snap.usage_buckets[0].label, "Gemini · Weekly");
        assert!((snap.usage_buckets[0].remaining.unwrap() - 68.5).abs() < 0.01);
        assert_eq!(snap.usage_buckets[1].status, SnapshotStatus::Warning);
        assert_eq!(snap.usage_buckets[2].label, "Claude / GPT · Weekly");
    }

    #[test]
    fn extracts_email_from_agy_login_status() {
        assert_eq!(
            parse_login_status_email("Signed in as dev.urandom.io@gmail.com (Google OAuth)."),
            Some("dev.urandom.io@gmail.com".to_string())
        );
        assert_eq!(parse_login_status_email("Not signed in."), None);
    }
}
