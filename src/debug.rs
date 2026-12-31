//! Headless `burnrate debug <command>` CLI for diagnostics without launching the GUI.

use serde_json::json;

use crate::{
    insights,
    providers::{self, FetchMode},
    state::AppState,
};

pub(crate) fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("env") => env_report(),
        Some("detect") => detect(),
        Some("load") => load(),
        Some("snapshot") => snapshot(),
        Some("insights") => local_insights(),
        Some("aws-budget") => aws_budget(),
        #[cfg(feature = "updater")]
        Some("update-status") => update_status(),
        _ => {
            #[cfg(feature = "updater")]
            eprintln!(
                "usage: burnrate debug <env|detect|load|snapshot|insights|aws-budget|update-status>"
            );
            #[cfg(not(feature = "updater"))]
            eprintln!("usage: burnrate debug <env|detect|load|snapshot|insights|aws-budget>");
            eprintln!(
                "  env            report credential-override env vars and resolved provider CLIs"
            );
            eprintln!(
                "  detect         run provider auto-detection across macOS/Linux (read-only)"
            );
            eprintln!("  load           full startup load: detect + merge + orphan GC");
            eprintln!(
                "  snapshot       load, then fetch scheduled snapshots (respects AWS cache & cap)"
            );
            eprintln!(
                "  insights       collect scriber 0.20 local & multi-host usage across 21 harnesses"
            );
            eprintln!("  aws-budget     report this month's Cost Explorer API call count and cap");
            #[cfg(feature = "updater")]
            eprintln!(
                "  update-status  report current version, build SHA, and self-update capability"
            );
            2
        }
    }
}

fn env_report() -> i32 {
    let overrides: Vec<_> = providers::CREDENTIAL_ENV_OVERRIDES
        .iter()
        .map(|key| {
            json!({
                "var": key,
                "set": std::env::var_os(key).is_some(),
                "strippedFromCliSpawns": true,
            })
        })
        .collect();
    let homes: Vec<_> = [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "BURNRATE_CONFIG_DIR",
        "SCRIBER_DIR",
        "SCRIBER_COPILOT_DIR",
        "CLAUDEX_DIR",
        "HERMES_HOME",
    ]
    .iter()
    .map(|key| json!({ "var": key, "value": std::env::var(key).ok() }))
    .collect();
    let report = json!({
        "credentialOverrides": overrides,
        "homeOverrides": homes,
        "claudeBinary": providers::resolve_cli(&providers::claude_binary_name()).display().to_string(),
        "codexBinary": providers::resolve_cli(&providers::codex_binary_name()).display().to_string(),
        "agyBinary": providers::resolve_cli(&providers::agy_binary_name()).display().to_string(),
        "awsProfiles": providers::aws::discover_aws_profiles(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("serialize env report")
    );
    0
}

fn detect() -> i32 {
    let detected: Vec<_> = providers::detect_accounts()
        .into_iter()
        .map(|account| {
            json!({
                "id": account.id,
                "provider": account.provider,
                "label": account.label,
                "email": account.email,
                "credentialPath": account.credential_path,
                "configDir": account.config_dir,
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&detected).expect("serialize detection")
    );
    0
}

fn load() -> i32 {
    match AppState::load() {
        Ok(state) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&state.list_accounts())
                    .expect("serialize account views")
            );
            0
        }
        Err(error) => {
            eprintln!("error: {error:#}");
            1
        }
    }
}

fn snapshot() -> i32 {
    let state = match AppState::load() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("error: {error:#}");
            return 1;
        }
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    let snapshots = runtime.block_on(state.snapshots(FetchMode::Scheduled));
    println!(
        "{}",
        serde_json::to_string_pretty(&snapshots).expect("serialize snapshots")
    );
    0
}

fn local_insights() -> i32 {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    let report = runtime.block_on(insights::collect_local_usage(
        insights::ALL_LOCAL_INSIGHT_PROVIDERS.to_vec(),
    ));
    println!(
        "{}",
        serde_json::to_string_pretty(&report).expect("serialize insights report")
    );
    if report.available { 0 } else { 1 }
}

fn aws_budget() -> i32 {
    let state = match AppState::load() {
        Ok(state) => state,
        Err(error) => {
            eprintln!("error: {error:#}");
            return 1;
        }
    };
    let usage = state.aws_api_usage();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "monthKey": usage.month_key,
            "requestsUsed": usage.requests_used,
            "monthlyCap": usage.monthly_cap,
            "estimatedCostUsd": usage.estimated_cost_usd(),
            "capReached": usage.cap_reached(),
        }))
        .expect("serialize aws budget")
    );
    0
}

#[cfg(feature = "updater")]
fn update_status() -> i32 {
    let cap = crate::updater::self_update_capability();
    let (supported, target, reason) = match cap {
        crate::updater::SelfUpdateCapability::Supported(t) => {
            (true, Some(t.display_path().display().to_string()), None)
        }
        crate::updater::SelfUpdateCapability::Unsupported { reason } => (false, None, Some(reason)),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "version": env!("CARGO_PKG_VERSION"),
            "buildSha": crate::updater::build_git_sha(),
            "selfUpdateSupported": supported,
            "installTarget": target,
            "unsupportedReason": reason,
        }))
        .expect("serialize update status")
    );
    0
}
