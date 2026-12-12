//! Local coding agent harnesses discovered from standard macOS & Linux paths
//! and metered locally via `scriber 0.17`: Gemini CLI, Pi, OMP (Oh My Pi),
//! OpenCode, Cline, Roo Code, and OpenClaw.

use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::Utc;

use crate::{
    config::default_auto_account,
    insights,
    models::{
        AccountConfig, ProviderKind, QuotaSnapshot, SnapshotStatus, UsageBucketSnapshot,
        UsageSnapshot,
    },
};

use super::{overall_status, primary_quota};

pub(crate) fn detect_all() -> Vec<AccountConfig> {
    let mut found = Vec::new();
    for kind in [
        ProviderKind::GeminiCli,
        ProviderKind::Pi,
        ProviderKind::Omp,
        ProviderKind::OpenCode,
        ProviderKind::Cline,
        ProviderKind::RooCode,
        ProviderKind::OpenClaw,
    ] {
        if let Some(account) = detect_provider(kind) {
            found.push(account);
        }
    }
    found
}

pub(crate) fn detect_provider(provider: ProviderKind) -> Option<AccountConfig> {
    let home = dirs::home_dir()?;
    let path = match provider {
        ProviderKind::GeminiCli => first_existing(&[
            home.join(".gemini/tmp"),
            home.join(".gemini/google_accounts.json"),
            home.join(".gemini/settings.json"),
        ])?,
        ProviderKind::Pi => first_nonempty_dir(&[home.join(".pi/agent/sessions")])?,
        ProviderKind::Omp => first_nonempty_dir(&[home.join(".omp/agent/sessions")])?,
        ProviderKind::OpenCode => {
            let xdg_data = std::env::var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| home.join(".local/share"));
            first_existing(&[
                xdg_data.join("opencode/opencode.db"),
                xdg_data.join("opencode/storage"),
                home.join(".local/share/opencode/opencode.db"),
                home.join(".local/share/opencode/storage"),
            ])?
        }
        ProviderKind::Cline => first_existing(&[home.join(".cline/data/sessions")])?,
        ProviderKind::RooCode => {
            let vscode_dirs = vscode_global_storage_dirs(&home);
            vscode_dirs
                .into_iter()
                .map(|d| d.join("rooveterinaryinc.roo-cline/tasks"))
                .find(|p| dir_has_entries(p))?
        }
        ProviderKind::OpenClaw => {
            let root = std::env::var("OPENCLAW_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| home.join(".openclaw"));
            first_nonempty_dir(&[root.join("agents")])?
        }
        _ => return None,
    };

    let mut account = default_auto_account(
        &format!("{}-local", provider.as_str()),
        provider,
        provider.display_name(),
        path,
    );
    if provider == ProviderKind::GeminiCli {
        account.email = read_gemini_active_email(&home);
    }
    Some(account)
}

fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.exists()).cloned()
}

fn first_nonempty_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| dir_has_entries(p)).cloned()
}

fn dir_has_entries(path: &Path) -> bool {
    std::fs::read_dir(path)
        .ok()
        .and_then(|mut it| it.next())
        .is_some()
}

fn vscode_global_storage_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(home.join("Library/Application Support/Code/User/globalStorage"));
        dirs.push(home.join("Library/Application Support/Code - Insiders/User/globalStorage"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let xdg = std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join(".config"));
        dirs.push(xdg.join("Code/User/globalStorage"));
        dirs.push(xdg.join("Code - Insiders/User/globalStorage"));
    }
    dirs
}

fn read_gemini_active_email(home: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(home.join(".gemini/google_accounts.json")).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    val.get("active")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub(crate) async fn fetch(account: &AccountConfig) -> Result<UsageSnapshot> {
    let usage = insights::collect_single_provider_usage(account.provider).await?;
    let budget = account.effective_budget_usd().filter(|b| *b > 0.0);

    let Some(usage) = usage else {
        return Ok(UsageSnapshot {
            account_id: account.id.clone(),
            provider: account.provider,
            label: account.label.clone(),
            status: SnapshotStatus::Healthy,
            email: account.email.clone(),
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "local-mtd".to_string(),
                label: "Month-to-date".to_string(),
                window: Some("month-to-date".to_string()),
                used: 0.0,
                limit: budget,
                remaining: budget,
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            }],
            quota: Some(QuotaSnapshot {
                used: 0.0,
                limit: budget,
                remaining: budget,
                unit: "USD".to_string(),
                reset_at: None,
            }),
            message: Some("No local sessions recorded this month yet.".to_string()),
            fetched_at: Utc::now(),
        });
    };

    let mtd_remaining = budget.map(|b| (b - usage.month_cost_usd).max(0.0));
    let mtd_status = super::status_from_remaining(budget, mtd_remaining);

    let mut buckets = vec![UsageBucketSnapshot {
        id: "local-mtd".to_string(),
        label: "Month-to-date (local)".to_string(),
        window: Some("month-to-date".to_string()),
        used: usage.month_cost_usd,
        limit: budget,
        remaining: mtd_remaining,
        unit: "USD".to_string(),
        reset_at: None,
        status: mtd_status,
    }];

    buckets.push(UsageBucketSnapshot {
        id: "local-today".to_string(),
        label: format!("Today ({} sessions)", usage.today_sessions),
        window: Some("daily".to_string()),
        used: usage.today_cost_usd,
        limit: None,
        remaining: None,
        unit: "USD".to_string(),
        reset_at: None,
        status: SnapshotStatus::Healthy,
    });

    if let Some(proj) = usage.projected_month_cost_usd {
        buckets.push(UsageBucketSnapshot {
            id: "local-projected".to_string(),
            label: "Projected month".to_string(),
            window: Some("monthly".to_string()),
            used: proj,
            limit: budget,
            remaining: budget.map(|b| (b - proj).max(0.0)),
            unit: "USD".to_string(),
            reset_at: None,
            status: SnapshotStatus::Healthy,
        });
    }

    let message = usage
        .top_model
        .as_deref()
        .map(|model| format!("Local scriber sessions · top model {model}"))
        .or_else(|| Some("Tracked locally from on-disk sessions via scriber.".to_string()));

    let status = overall_status(&buckets);
    let quota = primary_quota(&buckets);

    Ok(UsageSnapshot {
        account_id: account.id.clone(),
        provider: account.provider,
        label: account.label.clone(),
        status,
        email: account.email.clone(),
        subscription: None,
        usage_buckets: buckets,
        quota,
        message,
        fetched_at: Utc::now(),
    })
}
