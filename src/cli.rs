//! First-class headless `burnrate` CLI for humans, scripts, and AI coding agents.
//!
//! Commands automatically route through the running Burnrate GUI app over a local
//! Unix socket (`<config_dir>/burnrate.sock`) when available, and fall back
//! transparently to direct SQLite access otherwise.

use std::io::Read;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::{
    agent_api::{
        AccountAddParams, AccountIdParams, AccountStatusItem, AccountToggleParams,
        AccountUpdateParams, AccountsReorderParams, AgentRequest, AlertsParams, AlertsResponse,
        AwsBudgetResponse, AwsProfilesResponse, DetectResponse, RefreshParams, RefreshResponse,
        RemoveResponse, SettingsPatch, StatusParams, StatusResponse, TestNotificationResponse,
        UpdateCheckParams, UpdateCheckResponse, UpdateInstallParams, UpdateInstallResponse,
        parse_aws_service_category_spec, parse_bucket_rule_spec, parse_bucket_rule_upsert_spec,
        parse_copilot_plan, parse_duration_secs, parse_provider_kind, parse_refresh_policy,
    },
    agent_skill::{self, SkillEnv, TargetInstallState},
    autostart, debug, ipc, mcp,
    models::{
        AccountNotificationConfig, AccountView, AppSettings, AwsCategoryConfig,
        BucketNotificationRule, LocalUsageReport, MenuBarDisplay, SecretStorageMode,
        SnapshotStatus, ThemePreference, UpdateChannel,
    },
};

/// Returns `Some(exit_code)` if `args` invoked a CLI subcommand/flag, or `None`
/// if Burnrate should launch the native desktop GUI.
pub(crate) fn maybe_run(args: &[String]) -> Option<i32> {
    let first = args.get(1).map(String::as_str)?;
    if is_gui_launch_arg(first) {
        return None;
    }
    match first {
        "--version" | "-V" => {
            println!("burnrate {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        "--help" | "-h" | "help" => {
            print_root_help();
            Some(0)
        }
        crate::insights::WORKER_COMMAND => Some(crate::insights::run_worker_main(&args[2..])),
        "debug" => Some(debug::run(&args[2..])),
        "mcp" => Some(mcp::run_stdio(&args[2..])),
        "serve" => Some(crate::web::run_cli(&args[2..])),
        "status" | "alerts" | "refresh" | "accounts" | "insights" | "aws-budget"
        | "aws-profiles" | "settings" | "update" | "skill" | "cli-link" => {
            let expanded = expand_long_equals(&args[2..]);
            Some(run_subcommand(first, &expanded))
        }
        other => {
            eprintln!("error: unknown command or flag `{other}`");
            eprintln!("Run `burnrate --help` for usage.");
            Some(2)
        }
    }
}

/// macOS LaunchServices, Finder, and AppKit pass flags like `-psn_0_12345`,
/// `-NSDocumentRevisionsDebugMode`, or `-AppleLanguages` when launching `.app` bundles.
fn is_gui_launch_arg(arg: &str) -> bool {
    arg == "--show"
        || arg.starts_with("-psn_")
        || arg.starts_with("-NS")
        || arg.starts_with("-Apple")
}

/// Split `--flag=value` into `["--flag", "value"]` so both `--flag value` and
/// `--flag=value` work cleanly across all subcommands.
fn expand_long_equals(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    for arg in args {
        if let Some(rest) = arg.strip_prefix("--")
            && let Some((key, val)) = rest.split_once('=')
            && !key.is_empty()
        {
            out.push(format!("--{key}"));
            out.push(val.to_string());
            continue;
        }
        out.push(arg.clone());
    }
    out
}

fn run_subcommand(cmd: &str, args: &[String]) -> i32 {
    if wants_help(args) {
        print_subcommand_help(cmd);
        return 0;
    }

    let result = match cmd {
        "skill" => run_skill_command(args),
        "cli-link" => run_cli_link_command(args),
        _ => run_async_command(cmd, args),
    };

    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("error: {err:#}");
            1
        }
    }
}

fn run_async_command(cmd: &str, args: &[String]) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .context("failed to build Tokio runtime")?;

    match cmd {
        "status" => {
            let mut json_out = false;
            let mut cached = false;
            let mut provider = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json_out = true,
                    "--cached" => cached = true,
                    "--provider" => {
                        let raw = next_arg(args, &mut i, "--provider")?;
                        provider = Some(parse_provider_kind(raw)?);
                    }
                    other => bail!("unknown flag `{other}` for `burnrate status`"),
                }
                i += 1;
            }
            let val =
                runtime.block_on(ipc::dispatch_request(AgentRequest::Status(StatusParams {
                    cached,
                    provider,
                })))?;
            if json_out {
                print_json(&val);
            } else {
                let status: StatusResponse = serde_json::from_value(val)?;
                print_status_table(&status);
            }
            Ok(())
        }
        "alerts" => {
            if args.first().map(String::as_str) == Some("test") {
                if wants_help(&args[1..]) {
                    print_subcommand_help("alerts");
                    return Ok(());
                }
                let json_out = parse_json_only_flag(&args[1..], "burnrate alerts test")?;
                let val =
                    runtime.block_on(ipc::dispatch_request(AgentRequest::SendTestNotification))?;
                if json_out {
                    print_json(&val);
                } else {
                    let resp: TestNotificationResponse = serde_json::from_value(val)?;
                    println!("{} (via {})", resp.detail, resp.source);
                }
                return Ok(());
            }
            let mut json_out = false;
            let mut cached = false;
            for arg in args {
                match arg.as_str() {
                    "--json" => json_out = true,
                    "--cached" => cached = true,
                    other => bail!("unknown flag `{other}` for `burnrate alerts`"),
                }
            }
            let val =
                runtime.block_on(ipc::dispatch_request(AgentRequest::Alerts(AlertsParams {
                    cached,
                })))?;
            if json_out {
                print_json(&val);
            } else {
                let alerts: AlertsResponse = serde_json::from_value(val)?;
                print_alerts_table(&alerts);
            }
            Ok(())
        }
        "refresh" => {
            let mut json_out = false;
            let mut force_billable = false;
            let mut account_id: Option<String> = None;
            for arg in args {
                match arg.as_str() {
                    "--json" => json_out = true,
                    "--force-billable" => force_billable = true,
                    s if s.starts_with('-') => {
                        bail!("unknown flag `{s}` for `burnrate refresh`")
                    }
                    s => {
                        if account_id.is_some() {
                            bail!("expected at most one account id/label for `burnrate refresh`");
                        }
                        account_id = Some(s.to_string());
                    }
                }
            }
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::Refresh(
                RefreshParams {
                    account_id,
                    force_billable,
                },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let refreshed: RefreshResponse = serde_json::from_value(val)?;
                println!(
                    "Refreshed {} account(s) [scope: {}, via: {}]",
                    refreshed.snapshots.len(),
                    refreshed.scope,
                    refreshed.source
                );
                for snap in &refreshed.snapshots {
                    println!(
                        "  {} ({}) — {} {}",
                        snap.label,
                        snap.provider.as_str(),
                        snap.status.long_label(),
                        snap.message.as_deref().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        "accounts" => run_accounts_command(&runtime, args),
        "insights" => {
            let mut json_out = false;
            let mut hosts = Vec::new();
            let mut sync = false;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json_out = true,
                    "--sync" => sync = true,
                    "--host" => {
                        let raw = next_arg(args, &mut i, "--host")?;
                        for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            hosts.push(part.to_string());
                        }
                    }
                    other => bail!("unknown flag `{other}` for `burnrate insights`"),
                }
                i += 1;
            }
            let req = if hosts.is_empty() && !sync {
                AgentRequest::Insights(None)
            } else {
                AgentRequest::Insights(Some(crate::agent_api::InsightsParams { hosts, sync }))
            };
            let val = runtime.block_on(ipc::dispatch_request(req))?;
            if json_out {
                print_json(&val);
            } else {
                let report: LocalUsageReport = serde_json::from_value(val)?;
                print_insights_summary(&report);
            }
            Ok(())
        }
        "aws-budget" => {
            let mut json_out = false;
            for arg in args {
                match arg.as_str() {
                    "--json" => json_out = true,
                    other => bail!("unknown flag `{other}` for `burnrate aws-budget`"),
                }
            }
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AwsBudget))?;
            if json_out {
                print_json(&val);
            } else {
                let budget: AwsBudgetResponse = serde_json::from_value(val)?;
                let cap_str = if budget.monthly_cap == 0 {
                    "uncapped".to_string()
                } else {
                    format!(
                        "{}/{} (${:.2} / ${:.2})",
                        budget.requests_used,
                        budget.monthly_cap,
                        budget.estimated_cost_usd,
                        f64::from(budget.monthly_cap) * 0.01
                    )
                };
                println!(
                    "AWS Cost Explorer API usage ({}): {}{}",
                    budget.month_key,
                    cap_str,
                    if budget.cap_reached {
                        " [CAP REACHED]"
                    } else {
                        ""
                    }
                );
            }
            Ok(())
        }
        "aws-profiles" => {
            let json_out = parse_json_only_flag(args, "burnrate aws-profiles")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AwsProfiles))?;
            if json_out {
                print_json(&val);
            } else {
                let resp: AwsProfilesResponse = serde_json::from_value(val)?;
                if resp.profiles.is_empty() {
                    println!("No AWS profiles discovered in ~/.aws/config or ~/.aws/credentials.");
                } else {
                    for profile in &resp.profiles {
                        println!("{profile}");
                    }
                }
            }
            Ok(())
        }
        "settings" => run_settings_command(&runtime, args),
        "update" => run_update_command(&runtime, args),
        other => bail!("unknown command `{other}`"),
    }
}

fn run_accounts_command(runtime: &tokio::runtime::Runtime, args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    if wants_help(rest) {
        print_subcommand_help("accounts");
        return Ok(());
    }

    match sub {
        "list" | "ls" => {
            let json_out = parse_json_only_flag(rest, "burnrate accounts list")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountsList))?;
            if json_out {
                print_json(&val);
            } else {
                let accounts: Vec<AccountView> = serde_json::from_value(val)?;
                if accounts.is_empty() {
                    println!("No accounts configured.");
                } else {
                    for acc in &accounts {
                        let state = if acc.enabled { "enabled" } else { "disabled" };
                        let email = acc
                            .email
                            .as_deref()
                            .map(|e| format!(" <{e}>"))
                            .unwrap_or_default();
                        println!(
                            "{}  [{}]  {}{}  ({}, policy: {})",
                            acc.id,
                            acc.provider.as_str(),
                            acc.label,
                            email,
                            state,
                            acc.refresh_policy.label()
                        );
                    }
                }
            }
            Ok(())
        }
        "get" => {
            let (id, json_out) = parse_id_and_json(rest, "burnrate accounts get <id-or-label>")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountGet(
                AccountIdParams { id },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let item: AccountStatusItem = serde_json::from_value(val)?;
                print_account_detail(&item);
            }
            Ok(())
        }
        "detect" => {
            let json_out = parse_json_only_flag(rest, "burnrate accounts detect")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountsDetect))?;
            if json_out {
                print_json(&val);
            } else {
                let detected: DetectResponse = serde_json::from_value(val)?;
                println!(
                    "Detected {} new account(s) ({} total).",
                    detected.added,
                    detected.accounts.len()
                );
            }
            Ok(())
        }
        "enable" | "disable" => {
            let enabled = sub == "enable";
            let (id, json_out) =
                parse_id_and_json(rest, &format!("burnrate accounts {sub} <id-or-label>"))?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountToggle(
                AccountToggleParams { id, enabled },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let acc: AccountView = serde_json::from_value(val)?;
                println!(
                    "{} ({}) is now {}.",
                    acc.label,
                    acc.id,
                    if acc.enabled { "enabled" } else { "disabled" }
                );
            }
            Ok(())
        }
        "add" => run_account_add(runtime, rest),
        "update" => run_account_update(runtime, rest),
        "remove" | "rm" => {
            let (id, json_out) = parse_id_and_json(rest, "burnrate accounts remove <id-or-label>")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountRemove(
                AccountIdParams { id },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let rem: RemoveResponse = serde_json::from_value(val)?;
                println!(
                    "Removed account `{}` ({} remaining).",
                    rem.id, rem.remaining_accounts
                );
            }
            Ok(())
        }
        "reorder" => {
            let mut json_out = false;
            let mut ids = Vec::new();
            for arg in rest {
                match arg.as_str() {
                    "--json" => json_out = true,
                    s if s.starts_with('-') => {
                        bail!("unknown flag `{s}` for `burnrate accounts reorder`")
                    }
                    s => ids.push(s.to_string()),
                }
            }
            if ids.is_empty() {
                bail!("usage: burnrate accounts reorder <id1> <id2> ... [--json]");
            }
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountsReorder(
                AccountsReorderParams { ids },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let accounts: Vec<AccountView> = serde_json::from_value(val)?;
                println!("Updated account order ({} accounts).", accounts.len());
            }
            Ok(())
        }
        other => bail!(
            "unknown `accounts` subcommand `{other}`; expected list, get, detect, enable, disable, add, update, remove, or reorder"
        ),
    }
}

fn run_account_add(runtime: &tokio::runtime::Runtime, args: &[String]) -> Result<()> {
    let provider_raw = args
        .first()
        .filter(|s| !s.starts_with('-'))
        .ok_or_else(|| anyhow!("usage: burnrate accounts add <provider> --label <name> [flags]"))?;
    let provider = parse_provider_kind(provider_raw)?;

    let mut label = provider.display_name().to_string();
    let mut enabled = true;
    let mut endpoint_override = None;
    let mut secret_storage = SecretStorageMode::Keyring;
    let mut secret: Option<String> = None;
    let mut aws_profile = None;
    let mut aws_region = None;
    let mut aws_categories: Vec<AwsCategoryConfig> = Vec::new();
    let mut copy_aws_categories_from: Option<String> = None;
    let mut monthly_budget_usd = None;
    let mut copilot_plan = None;
    let mut copilot_custom_limit = None;
    let mut refresh_policy = crate::models::RefreshPolicy::Inherit;
    let mut notifications = AccountNotificationConfig::default();
    let mut raw_bucket_rule_specs: Vec<String> = Vec::new();
    let mut json_out = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json_out = true,
            "--label" => label = next_arg(args, &mut i, "--label")?.to_string(),
            "--disabled" => enabled = false,
            "--endpoint" => {
                endpoint_override = Some(next_arg(args, &mut i, "--endpoint")?.to_string())
            }
            "--budget" => {
                let raw = next_arg(args, &mut i, "--budget")?;
                monthly_budget_usd = Some(
                    raw.parse::<f64>()
                        .map_err(|_| anyhow!("invalid USD budget `{raw}`"))?,
                );
            }
            "--refresh" => {
                let raw = next_arg(args, &mut i, "--refresh")?;
                refresh_policy = parse_refresh_policy(raw)?;
            }
            "--aws-profile" => {
                aws_profile = Some(next_arg(args, &mut i, "--aws-profile")?.to_string());
            }
            "--aws-region" => {
                aws_region = Some(next_arg(args, &mut i, "--aws-region")?.to_string());
            }
            "--aws-category" => {
                let raw = next_arg(args, &mut i, "--aws-category")?;
                aws_categories.push(parse_aws_service_category_spec(raw)?);
            }
            "--aws-categories-json" => {
                let raw = next_arg(args, &mut i, "--aws-categories-json")?;
                let parsed: Vec<AwsCategoryConfig> =
                    serde_json::from_str(raw).context("invalid JSON for --aws-categories-json")?;
                aws_categories.extend(parsed);
            }
            "--copy-aws-categories-from" => {
                copy_aws_categories_from =
                    Some(next_arg(args, &mut i, "--copy-aws-categories-from")?.to_string());
            }
            "--copilot-plan" => {
                let raw = next_arg(args, &mut i, "--copilot-plan")?;
                copilot_plan = Some(parse_copilot_plan(raw)?);
            }
            "--copilot-limit" => {
                let raw = next_arg(args, &mut i, "--copilot-limit")?;
                copilot_custom_limit = Some(
                    raw.parse::<f64>()
                        .map_err(|_| anyhow!("invalid copilot limit `{raw}`"))?,
                );
            }
            "--notify" => {
                let raw = next_arg(args, &mut i, "--notify")?;
                notifications.enabled = parse_bool(raw, "--notify")?;
            }
            "--notify-threshold" => {
                let raw = next_arg(args, &mut i, "--notify-threshold")?;
                notifications.default_threshold_used_pct =
                    parse_optional_f64(raw, "--notify-threshold")?;
            }
            "--notify-errors" => {
                let raw = next_arg(args, &mut i, "--notify-errors")?;
                notifications.notify_on_error = parse_bool(raw, "--notify-errors")?;
            }
            "--bucket-rule" => {
                raw_bucket_rule_specs.push(next_arg(args, &mut i, "--bucket-rule")?.to_string());
            }
            "--bucket-rules-json" => {
                let raw = next_arg(args, &mut i, "--bucket-rules-json")?;
                let parsed: Vec<BucketNotificationRule> =
                    serde_json::from_str(raw).context("invalid JSON for --bucket-rules-json")?;
                notifications.bucket_rules.extend(parsed);
            }
            "--secret-storage" => {
                let raw = next_arg(args, &mut i, "--secret-storage")?;
                secret_storage = parse_secret_storage(raw)?;
            }
            "--secret-env" => {
                let var = next_arg(args, &mut i, "--secret-env")?;
                let val = std::env::var(var)
                    .with_context(|| format!("environment variable `{var}` is not set"))?;
                if val.trim().is_empty() {
                    bail!("environment variable `{var}` is empty");
                }
                secret = Some(val);
            }
            "--secret-stdin" => {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("failed to read secret from stdin")?;
                let trimmed = buf.trim().to_string();
                if trimmed.is_empty() {
                    bail!("secret read from stdin is empty");
                }
                secret = Some(trimmed);
            }
            other => bail!("unknown flag `{other}` for `burnrate accounts add`"),
        }
        i += 1;
    }

    // Resolve `--bucket-rule` specs after parsing `--notify-threshold` so flag order never matters.
    let fallback_threshold = notifications.default_threshold_used_pct.unwrap_or(80.0);
    for spec in &raw_bucket_rule_specs {
        notifications.bucket_rules.push(parse_bucket_rule_spec(
            spec,
            Some(provider),
            fallback_threshold,
        )?);
    }

    let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountAdd(
        AccountAddParams {
            provider,
            label,
            enabled,
            endpoint_override,
            secret_storage,
            secret,
            aws_profile,
            aws_region,
            aws_categories,
            copy_aws_categories_from,
            monthly_budget_usd,
            copilot_plan,
            copilot_custom_limit,
            refresh_policy,
            notifications,
        },
    )))?;
    if json_out {
        print_json(&val);
    } else {
        let acc: AccountView = serde_json::from_value(val)?;
        println!(
            "Added account `{}` ({}) [{}].",
            acc.label,
            acc.id,
            acc.provider.as_str()
        );
    }
    Ok(())
}

fn run_account_update(runtime: &tokio::runtime::Runtime, args: &[String]) -> Result<()> {
    let id = args
        .first()
        .filter(|s| !s.starts_with('-'))
        .ok_or_else(|| anyhow!("usage: burnrate accounts update <id-or-label> [flags]"))?
        .to_string();

    let mut params = AccountUpdateParams {
        id,
        ..Default::default()
    };
    let mut json_out = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json_out = true,
            "--label" => params.label = Some(next_arg(args, &mut i, "--label")?.to_string()),
            "--enable" => params.enabled = Some(true),
            "--disable" => params.enabled = Some(false),
            "--endpoint" => {
                let raw = next_arg(args, &mut i, "--endpoint")?;
                params.endpoint_override = Some(parse_optional_string(raw));
            }
            "--budget" => {
                let raw = next_arg(args, &mut i, "--budget")?;
                params.monthly_budget_usd = Some(parse_optional_f64(raw, "--budget")?);
            }
            "--refresh" => {
                let raw = next_arg(args, &mut i, "--refresh")?;
                params.refresh_policy = Some(parse_refresh_policy(raw)?);
            }
            "--aws-profile" => {
                let raw = next_arg(args, &mut i, "--aws-profile")?;
                params.aws_profile = Some(parse_optional_string(raw));
            }
            "--aws-region" => {
                let raw = next_arg(args, &mut i, "--aws-region")?;
                params.aws_region = Some(parse_optional_string(raw));
            }
            "--aws-category" => {
                let raw = next_arg(args, &mut i, "--aws-category")?;
                params
                    .aws_category_upserts
                    .push(parse_aws_service_category_spec(raw)?);
            }
            "--aws-categories-json" => {
                let raw = next_arg(args, &mut i, "--aws-categories-json")?;
                let parsed: Vec<AwsCategoryConfig> =
                    serde_json::from_str(raw).context("invalid JSON for --aws-categories-json")?;
                params.aws_categories = Some(parsed);
            }
            "--copy-aws-categories-from" => {
                params.copy_aws_categories_from =
                    Some(next_arg(args, &mut i, "--copy-aws-categories-from")?.to_string());
            }
            "--copilot-plan" => {
                let raw = next_arg(args, &mut i, "--copilot-plan")?;
                params.copilot_plan = Some(if is_none_sentinel(raw) {
                    None
                } else {
                    Some(parse_copilot_plan(raw)?)
                });
            }
            "--copilot-limit" => {
                let raw = next_arg(args, &mut i, "--copilot-limit")?;
                params.copilot_custom_limit = Some(parse_optional_f64(raw, "--copilot-limit")?);
            }
            "--notify" => {
                let raw = next_arg(args, &mut i, "--notify")?;
                params.notifications_enabled = Some(parse_bool(raw, "--notify")?);
            }
            "--notify-threshold" => {
                let raw = next_arg(args, &mut i, "--notify-threshold")?;
                params.notification_threshold_used_pct =
                    Some(parse_optional_f64(raw, "--notify-threshold")?);
            }
            "--notify-errors" => {
                let raw = next_arg(args, &mut i, "--notify-errors")?;
                params.notify_on_error = Some(parse_bool(raw, "--notify-errors")?);
            }
            "--notify-resets" => {
                let raw = next_arg(args, &mut i, "--notify-resets")?;
                params.notify_on_reset = Some(parse_bool(raw, "--notify-resets")?);
            }
            "--bucket-rule" => {
                let raw = next_arg(args, &mut i, "--bucket-rule")?;
                params
                    .bucket_rule_upserts
                    .push(parse_bucket_rule_upsert_spec(raw)?);
            }
            "--clear-bucket-rule" => {
                let raw = next_arg(args, &mut i, "--clear-bucket-rule")?;
                params.bucket_rule_removals.push(raw.to_string());
            }
            "--bucket-rules-json" => {
                let raw = next_arg(args, &mut i, "--bucket-rules-json")?;
                let parsed: Vec<BucketNotificationRule> =
                    serde_json::from_str(raw).context("invalid JSON for --bucket-rules-json")?;
                params.bucket_rules = Some(parsed);
            }
            "--secret-storage" => {
                let raw = next_arg(args, &mut i, "--secret-storage")?;
                params.secret_storage = Some(parse_secret_storage(raw)?);
            }
            "--secret-env" => {
                let var = next_arg(args, &mut i, "--secret-env")?;
                let val = std::env::var(var)
                    .with_context(|| format!("environment variable `{var}` is not set"))?;
                if val.trim().is_empty() {
                    bail!("environment variable `{var}` is empty");
                }
                params.secret = Some(val);
            }
            "--secret-stdin" => {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("failed to read secret from stdin")?;
                let trimmed = buf.trim().to_string();
                if trimmed.is_empty() {
                    bail!("secret read from stdin is empty");
                }
                params.secret = Some(trimmed);
            }
            other => bail!("unknown flag `{other}` for `burnrate accounts update`"),
        }
        i += 1;
    }

    let val = runtime.block_on(ipc::dispatch_request(AgentRequest::AccountUpdate(params)))?;
    if json_out {
        print_json(&val);
    } else {
        let acc: AccountView = serde_json::from_value(val)?;
        println!("Updated account `{}` ({}).", acc.label, acc.id);
    }
    Ok(())
}

fn run_settings_command(runtime: &tokio::runtime::Runtime, args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("get");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    if wants_help(rest) {
        print_subcommand_help("settings");
        return Ok(());
    }

    match sub {
        "get" => {
            let json_out = parse_json_only_flag(rest, "burnrate settings get")?;
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::SettingsGet))?;
            if json_out {
                print_json(&val);
            } else {
                let s: AppSettings = serde_json::from_value(val)?;
                print_settings_summary(&s);
            }
            Ok(())
        }
        "set" => {
            let mut patch = SettingsPatch::default();
            let mut json_out = false;
            let mut any_change = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json_out = true,
                    "--default-refresh" => {
                        let raw = next_arg(rest, &mut i, "--default-refresh")?;
                        patch.default_refresh_secs = Some(parse_duration_secs(raw)?);
                        any_change = true;
                    }
                    "--insights-refresh" => {
                        let raw = next_arg(rest, &mut i, "--insights-refresh")?;
                        patch.insights_refresh_secs = Some(parse_duration_secs(raw)?);
                        any_change = true;
                    }
                    "--aws-default-policy" => {
                        let raw = next_arg(rest, &mut i, "--aws-default-policy")?;
                        patch.aws_default_policy = Some(parse_refresh_policy(raw)?);
                        any_change = true;
                    }
                    "--aws-cap" => {
                        let raw = next_arg(rest, &mut i, "--aws-cap")?;
                        patch.aws_monthly_request_cap = Some(
                            raw.parse::<u32>()
                                .map_err(|_| anyhow!("invalid --aws-cap `{raw}`"))?,
                        );
                        any_change = true;
                    }
                    "--warning-threshold" => {
                        let raw = next_arg(rest, &mut i, "--warning-threshold")?;
                        patch.warning_threshold_pct = Some(
                            raw.parse::<f64>()
                                .map_err(|_| anyhow!("invalid --warning-threshold `{raw}`"))?,
                        );
                        any_change = true;
                    }
                    "--critical-threshold" => {
                        let raw = next_arg(rest, &mut i, "--critical-threshold")?;
                        patch.critical_threshold_pct = Some(
                            raw.parse::<f64>()
                                .map_err(|_| anyhow!("invalid --critical-threshold `{raw}`"))?,
                        );
                        any_change = true;
                    }
                    "--notifications" => {
                        let raw = next_arg(rest, &mut i, "--notifications")?;
                        patch.notifications_enabled = Some(parse_bool(raw, "--notifications")?);
                        any_change = true;
                    }
                    "--notify-threshold" => {
                        let raw = next_arg(rest, &mut i, "--notify-threshold")?;
                        patch.default_notification_threshold_pct = Some(
                            raw.parse::<f64>()
                                .map_err(|_| anyhow!("invalid --notify-threshold `{raw}`"))?,
                        );
                        any_change = true;
                    }
                    "--notify-errors" => {
                        let raw = next_arg(rest, &mut i, "--notify-errors")?;
                        patch.notify_on_errors = Some(parse_bool(raw, "--notify-errors")?);
                        any_change = true;
                    }
                    "--notify-resets" => {
                        let raw = next_arg(rest, &mut i, "--notify-resets")?;
                        patch.notify_on_resets = Some(parse_bool(raw, "--notify-resets")?);
                        any_change = true;
                    }
                    "--sync-remotes" => {
                        let raw = next_arg(rest, &mut i, "--sync-remotes")?;
                        patch.sync_remote_hosts = Some(parse_bool(raw, "--sync-remotes")?);
                        any_change = true;
                    }
                    "--local-insights" => {
                        let raw = next_arg(rest, &mut i, "--local-insights")?;
                        patch.local_insights = Some(parse_bool(raw, "--local-insights")?);
                        any_change = true;
                    }
                    "--theme" => {
                        let raw = next_arg(rest, &mut i, "--theme")?;
                        patch.theme = Some(match raw.to_ascii_lowercase().as_str() {
                            "system" => ThemePreference::System,
                            "dark" => ThemePreference::Dark,
                            "light" => ThemePreference::Light,
                            _ => bail!("invalid --theme `{raw}` (use system, dark, or light)"),
                        });
                        any_change = true;
                    }
                    "--menubar" => {
                        let raw = next_arg(rest, &mut i, "--menubar")?;
                        patch.menubar_display = Some(match raw.to_ascii_lowercase().as_str() {
                            "icon-only" | "icon" => MenuBarDisplay::IconOnly,
                            "status-badge" | "status" => MenuBarDisplay::StatusBadge,
                            "worst-quota" | "quota" => MenuBarDisplay::WorstQuota,
                            _ => bail!(
                                "invalid --menubar `{raw}` (use icon-only, status-badge, or worst-quota)"
                            ),
                        });
                        any_change = true;
                    }
                    "--update-channel" => {
                        let raw = next_arg(rest, &mut i, "--update-channel")?;
                        patch.update_channel = Some(match raw.to_ascii_lowercase().as_str() {
                            "stable" => UpdateChannel::Stable,
                            "nightly" => UpdateChannel::Nightly,
                            _ => bail!("invalid --update-channel `{raw}` (use stable or nightly)"),
                        });
                        any_change = true;
                    }
                    "--hide-dock" => {
                        let raw = next_arg(rest, &mut i, "--hide-dock")?;
                        patch.hide_from_dock = Some(parse_bool(raw, "--hide-dock")?);
                        any_change = true;
                    }
                    "--start-in-tray" => {
                        let raw = next_arg(rest, &mut i, "--start-in-tray")?;
                        patch.start_in_tray = Some(parse_bool(raw, "--start-in-tray")?);
                        any_change = true;
                    }
                    "--open-at-login" => {
                        let raw = next_arg(rest, &mut i, "--open-at-login")?;
                        patch.open_at_login = Some(parse_bool(raw, "--open-at-login")?);
                        any_change = true;
                    }
                    "--auto-check-updates" => {
                        let raw = next_arg(rest, &mut i, "--auto-check-updates")?;
                        patch.auto_check_updates = Some(parse_bool(raw, "--auto-check-updates")?);
                        any_change = true;
                    }
                    "--auto-install-updates" => {
                        let raw = next_arg(rest, &mut i, "--auto-install-updates")?;
                        patch.auto_install_updates =
                            Some(parse_bool(raw, "--auto-install-updates")?);
                        any_change = true;
                    }
                    "--web-server" => {
                        let raw = next_arg(rest, &mut i, "--web-server")?;
                        patch.web_server_enabled = Some(parse_bool(raw, "--web-server")?);
                        any_change = true;
                    }
                    "--web-bind" => {
                        let raw = next_arg(rest, &mut i, "--web-bind")?;
                        patch.web_server_bind = Some(raw.to_string());
                        any_change = true;
                    }
                    "--web-port" => {
                        let raw = next_arg(rest, &mut i, "--web-port")?;
                        patch.web_server_port = Some(
                            raw.parse::<u16>()
                                .ok()
                                .filter(|port| *port > 0)
                                .ok_or_else(|| anyhow!("--web-port must be 1-65535"))?,
                        );
                        any_change = true;
                    }
                    "--web-allow-refresh" => {
                        let raw = next_arg(rest, &mut i, "--web-allow-refresh")?;
                        patch.web_server_allow_refresh =
                            Some(parse_bool(raw, "--web-allow-refresh")?);
                        any_change = true;
                    }
                    other => bail!("unknown flag `{other}` for `burnrate settings set`"),
                }
                i += 1;
            }
            if !any_change {
                bail!("no settings flags provided; run `burnrate settings --help`");
            }
            let val =
                runtime.block_on(ipc::dispatch_request(AgentRequest::SettingsUpdate(patch)))?;
            if json_out {
                print_json(&val);
            } else {
                let saved: AppSettings = serde_json::from_value(val)?;
                println!("Settings updated.");
                print_settings_summary(&saved);
            }
            Ok(())
        }
        other => bail!("unknown `settings` subcommand `{other}`; expected get or set"),
    }
}

fn run_update_command(runtime: &tokio::runtime::Runtime, args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("check");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    if wants_help(rest) {
        print_subcommand_help("update");
        return Ok(());
    }

    match sub {
        "check" | "status" => {
            let mut json_out = false;
            let mut channel = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json_out = true,
                    "--channel" => {
                        let raw = next_arg(rest, &mut i, "--channel")?;
                        channel = Some(parse_update_channel(raw)?);
                    }
                    other => bail!("unknown flag `{other}` for `burnrate update {sub}`"),
                }
                i += 1;
            }
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::UpdateCheck(
                UpdateCheckParams { channel },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let resp: UpdateCheckResponse = serde_json::from_value(val)?;
                println!(
                    "Burnrate v{} (channel: {}, via {})",
                    resp.current_version,
                    resp.channel.label(),
                    resp.source
                );
                if let Some(target) = &resp.install_target {
                    println!("Install target: {target}");
                } else if let Some(reason) = &resp.unsupported_reason {
                    println!("Self-update:    unavailable ({reason})");
                }
                if let Some(info) = &resp.update {
                    println!("Update ready:   {} ({})", info.version, info.release_id);
                    if resp.can_self_update {
                        println!("Run `burnrate update install` to download, verify, and apply.");
                    } else {
                        println!("Release page:   {}", info.release_url);
                    }
                } else {
                    println!("Status:         up to date");
                }
            }
            Ok(())
        }
        "install" | "apply" => {
            let mut json_out = false;
            let mut channel = None;
            let mut relaunch = true;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json_out = true,
                    "--no-relaunch" => relaunch = false,
                    "--channel" => {
                        let raw = next_arg(rest, &mut i, "--channel")?;
                        channel = Some(parse_update_channel(raw)?);
                    }
                    other => bail!("unknown flag `{other}` for `burnrate update install`"),
                }
                i += 1;
            }
            let val = runtime.block_on(ipc::dispatch_request(AgentRequest::UpdateInstall(
                UpdateInstallParams { channel, relaunch },
            )))?;
            if json_out {
                print_json(&val);
            } else {
                let resp: UpdateInstallResponse = serde_json::from_value(val)?;
                println!("{} (via {})", resp.message, resp.source);
            }
            Ok(())
        }
        other => bail!("unknown `update` subcommand `{other}`; expected check, status, or install"),
    }
}

fn parse_update_channel(raw: &str) -> Result<UpdateChannel> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "stable" => Ok(UpdateChannel::Stable),
        "nightly" => Ok(UpdateChannel::Nightly),
        _ => bail!("invalid --channel `{raw}` (use stable or nightly)"),
    }
}

fn run_skill_command(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    if wants_help(rest) {
        print_subcommand_help("skill");
        return Ok(());
    }

    let env = SkillEnv::current()?;
    match sub {
        "print" => {
            print!("{}", agent_skill::render_skill_markdown());
            Ok(())
        }
        "status" => {
            let json_out = parse_json_only_flag(rest, "burnrate skill status")?;
            let status = agent_skill::inspect_status(&env);
            if json_out {
                print_json(&serde_json::to_value(&status)?);
            } else {
                println!(
                    "Burnrate Agent Skill (v{}): {}",
                    status.current_version,
                    if status.canonical_installed {
                        if status.canonical_needs_update {
                            format!(
                                "update available (installed v{})",
                                status.canonical_version.as_deref().unwrap_or("?")
                            )
                        } else {
                            "installed".to_string()
                        }
                    } else {
                        "not installed".to_string()
                    }
                );
                println!("Canonical path: {}", status.canonical_path.display());
                for t in &status.targets {
                    let det = if t.detected {
                        "detected"
                    } else {
                        "not detected"
                    };
                    let state = match t.state {
                        TargetInstallState::NotInstalled => "not installed",
                        TargetInstallState::Installed => "installed",
                        TargetInstallState::UpdateAvailable => "update available",
                        TargetInstallState::SharedWithUniversal => "linked via ~/.agents/skills",
                        TargetInstallState::ConflictUnmanaged => "unmanaged conflict",
                    };
                    println!(
                        "  {:<10} {:<28} {:<13} {}",
                        t.id, t.display_name, det, state
                    );
                }
            }
            Ok(())
        }
        "install" => {
            let mut targets: Vec<String> = Vec::new();
            let mut force = false;
            let mut json_out = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json_out = true,
                    "--force" => force = true,
                    "--all" => targets.clear(),
                    "--agent" | "--target" => {
                        let raw = next_arg(rest, &mut i, "--agent")?;
                        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            targets.push(item.to_string());
                        }
                    }
                    other => bail!("unknown flag `{other}` for `burnrate skill install`"),
                }
                i += 1;
            }
            let selected = if targets.is_empty() {
                None
            } else {
                Some(targets.as_slice())
            };
            let report = agent_skill::install_skill(&env, selected, force)?;
            if json_out {
                print_json(&serde_json::to_value(&report)?);
            } else {
                println!(
                    "Installed Burnrate Agent Skill v{} to {}",
                    report.version,
                    report.canonical_path.display()
                );
                println!("Targets: {}", report.installed_targets.join(", "));
                if !report.skipped_shared_targets.is_empty() {
                    println!(
                        "Already linked via ~/.agents/skills: {}",
                        report.skipped_shared_targets.join(", ")
                    );
                }
            }
            Ok(())
        }
        "uninstall" => {
            let mut targets: Vec<String> = Vec::new();
            let mut json_out = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json_out = true,
                    "--agent" | "--target" => {
                        let raw = next_arg(rest, &mut i, "--agent")?;
                        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            targets.push(item.to_string());
                        }
                    }
                    other => bail!("unknown flag `{other}` for `burnrate skill uninstall`"),
                }
                i += 1;
            }
            let selected = if targets.is_empty() {
                None
            } else {
                Some(targets.as_slice())
            };
            let report = agent_skill::uninstall_skill(&env, selected)?;
            if json_out {
                print_json(&serde_json::to_value(&report)?);
            } else if report.removed_paths.is_empty() {
                println!("No Burnrate-managed skill installations found.");
            } else {
                println!("Removed {} skill path(s):", report.removed_paths.len());
                for p in &report.removed_paths {
                    println!("  {}", p.display());
                }
            }
            Ok(())
        }
        other => bail!(
            "unknown `skill` subcommand `{other}`; expected status, install, uninstall, or print"
        ),
    }
}

fn run_cli_link_command(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[] } else { &args[1..] };
    if wants_help(rest) {
        print_subcommand_help("cli-link");
        return Ok(());
    }

    let env = SkillEnv::current()?;
    match sub {
        "status" => {
            let json_out = parse_json_only_flag(rest, "burnrate cli-link status")?;
            let status = agent_skill::cli_link_status(&env);
            if json_out {
                print_json(&serde_json::to_value(&status)?);
            } else {
                println!("Link path:  {}", status.link_path.display());
                println!("Executable: {}", status.current_exe.display());
                println!(
                    "Linked:     {}",
                    if status.linked_to_current {
                        "yes"
                    } else {
                        "no"
                    }
                );
                println!("On PATH:    {}", if status.on_path { "yes" } else { "no" });
            }
            Ok(())
        }
        "install" => {
            let mut force = false;
            let mut json_out = false;
            for arg in rest {
                match arg.as_str() {
                    "--force" => force = true,
                    "--json" => json_out = true,
                    other => bail!("unknown flag `{other}` for `burnrate cli-link install`"),
                }
            }
            let status = agent_skill::install_cli_link(&env, force)?;
            if json_out {
                print_json(&serde_json::to_value(&status)?);
            } else {
                println!(
                    "Linked {} -> {}",
                    status.link_path.display(),
                    status.current_exe.display()
                );
                if !status.local_bin_in_path {
                    println!("Note: ~/.local/bin is not currently in your PATH.");
                }
            }
            Ok(())
        }
        "uninstall" => {
            let json_out = parse_json_only_flag(rest, "burnrate cli-link uninstall")?;
            let removed = agent_skill::uninstall_cli_link(&env)?;
            if json_out {
                print_json(&serde_json::json!({ "removed": removed }));
            } else if removed {
                println!("Removed {}.", env.cli_link_path().display());
            } else {
                println!(
                    "No CLI symlink installed at {}.",
                    env.cli_link_path().display()
                );
            }
            Ok(())
        }
        other => {
            bail!("unknown `cli-link` subcommand `{other}`; expected status, install, or uninstall")
        }
    }
}

fn wants_help(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("--help" | "-h"))
}

fn next_arg<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str> {
    *idx += 1;
    args.get(*idx)
        .map(String::as_str)
        .ok_or_else(|| anyhow!("missing value for `{flag}`"))
}

fn parse_json_only_flag(args: &[String], cmd: &str) -> Result<bool> {
    let mut json_out = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json_out = true,
            other => bail!("unknown flag `{other}` for `{cmd}`"),
        }
    }
    Ok(json_out)
}

fn parse_id_and_json(args: &[String], usage: &str) -> Result<(String, bool)> {
    let mut json_out = false;
    let mut id: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => json_out = true,
            s if s.starts_with('-') => bail!("unknown flag `{s}`; usage: {usage} [--json]"),
            s => {
                if id.is_some() {
                    bail!("unexpected argument `{s}`; usage: {usage} [--json]");
                }
                id = Some(s.to_string());
            }
        }
    }
    let id = id.ok_or_else(|| anyhow!("usage: {usage} [--json]"))?;
    Ok((id, json_out))
}

fn parse_bool(raw: &str, flag: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("invalid boolean `{raw}` for `{flag}` (use on/off or true/false)"),
    }
}

fn is_none_sentinel(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "none" | "clear" | "null" | ""
    )
}

fn parse_optional_string(raw: &str) -> Option<String> {
    if is_none_sentinel(raw) {
        None
    } else {
        Some(raw.to_string())
    }
}

fn parse_optional_f64(raw: &str, flag: &str) -> Result<Option<f64>> {
    if is_none_sentinel(raw) {
        return Ok(None);
    }
    let v = raw
        .parse::<f64>()
        .map_err(|_| anyhow!("invalid numeric value `{raw}` for `{flag}`"))?;
    Ok(Some(v))
}

fn parse_secret_storage(raw: &str) -> Result<SecretStorageMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "keyring" => Ok(SecretStorageMode::Keyring),
        "plaintext" => Ok(SecretStorageMode::Plaintext),
        _ => bail!("invalid --secret-storage `{raw}` (use keyring or plaintext)"),
    }
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("serialize JSON output")
    );
}

fn print_status_table(status: &StatusResponse) {
    println!(
        "Burnrate Status (via {}, {}) — {} account(s)",
        status.source,
        if status.cached_only {
            "cached"
        } else {
            "scheduled"
        },
        status.accounts.len()
    );
    for item in &status.accounts {
        let acc = &item.account;
        if !acc.enabled {
            println!("  {:<24} [{}]  disabled", acc.label, acc.provider.as_str());
            continue;
        }
        if let Some(snap) = &item.snapshot {
            let bucket_summary = snap
                .usage_buckets
                .iter()
                .take(3)
                .map(|b| {
                    if let Some(limit) = b.limit {
                        format!("{}: {:.1}/{:.1} {}", b.label, b.used, limit, b.unit)
                    } else if let Some(rem) = b.remaining {
                        format!("{}: {:.2} {} left", b.label, rem, b.unit)
                    } else {
                        format!("{}: {:.2} {}", b.label, b.used, b.unit)
                    }
                })
                .collect::<Vec<_>>()
                .join(" | ");
            let detail = if !bucket_summary.is_empty() {
                bucket_summary
            } else {
                snap.message.clone().unwrap_or_default()
            };
            println!(
                "  {:<24} [{}]  {:<10} {}",
                acc.label,
                acc.provider.as_str(),
                snap.status.long_label(),
                detail
            );
        } else {
            println!(
                "  {:<24} [{}]  No cached snapshot",
                acc.label,
                acc.provider.as_str()
            );
        }
    }
}

fn print_alerts_table(alerts: &AlertsResponse) {
    if alerts.alerts.is_empty() {
        println!("No active alerts (via {}).", alerts.source);
        return;
    }
    println!(
        "{} active alert(s) (via {}):",
        alerts.alert_count, alerts.source
    );
    for alert in &alerts.alerts {
        let severity = match alert.status {
            SnapshotStatus::Exhausted => "CRITICAL",
            SnapshotStatus::Error => "ERROR",
            SnapshotStatus::Warning => "WARNING",
            SnapshotStatus::Stale => "STALE",
            other => other.long_label(),
        };
        println!(
            "  [{severity}] {} ({}): {}",
            alert.label,
            alert.account_id,
            alert.message.as_deref().unwrap_or("threshold crossed")
        );
    }
}

fn print_account_detail(item: &AccountStatusItem) {
    let acc = &item.account;
    println!("Account:  {} ({})", acc.label, acc.id);
    println!("Provider: {}", acc.provider.display_name());
    println!("Enabled:  {}", acc.enabled);
    println!("Refresh:  {}", acc.refresh_policy.label());
    if let Some(email) = &acc.email {
        println!("Email:    {email}");
    }
    if let Some(profile) = &acc.aws_profile {
        println!("Profile:  {profile}");
    }
    if let Some(region) = &acc.aws_region {
        println!("Region:   {region}");
    }
    if !acc.aws_categories.is_empty() {
        let names: Vec<&str> = acc
            .aws_categories
            .iter()
            .map(|c| c.label.as_str())
            .collect();
        println!("AWS cats: {}", names.join(", "));
    }
    println!(
        "Notify:   enabled={}, threshold={:?}, errors={}, resets={}",
        acc.notifications.enabled,
        acc.notifications.default_threshold_used_pct,
        acc.notifications.notify_on_error,
        acc.notifications.notify_on_reset
    );
    for rule in &acc.notifications.bucket_rules {
        println!(
            "  - rule `{}` ({}): enabled={}, threshold={:.0}%",
            rule.bucket_key, rule.label, rule.enabled, rule.threshold_used_pct
        );
    }
    if let Some(snap) = &item.snapshot {
        println!("Status:   {}", snap.status.long_label());
        for b in &snap.usage_buckets {
            let detail = b
                .window
                .as_deref()
                .filter(|w| {
                    b.id.starts_with("aws-")
                        && !w.trim().is_empty()
                        && !w.eq_ignore_ascii_case("month-to-date")
                })
                .map(|w| format!(" [{w}]"))
                .unwrap_or_default();
            println!(
                "  - {}: used={:.2}, limit={:?}, remaining={:?} {} ({}){}",
                b.label,
                b.used,
                b.limit,
                b.remaining,
                b.unit,
                b.status.long_label(),
                detail
            );
        }
        if let Some(msg) = &snap.message {
            println!("Message:  {msg}");
        }
    }
}

fn print_insights_summary(report: &LocalUsageReport) {
    if !report.available {
        println!(
            "Local insights unavailable: {}",
            report
                .message
                .as_deref()
                .unwrap_or("disabled or no sessions")
        );
        return;
    }
    println!(
        "Local Insights — Today: ${:.2} ({} sessions) | 7d: ${:.2} | MTD: ${:.2}",
        report.total_today_cost_usd,
        report.total_today_sessions,
        report.total_week_cost_usd,
        report.total_month_cost_usd
    );
    if let Some(ref msg) = report.message
        && !report.providers.is_empty()
    {
        println!("Note: {msg}");
    }
    for p in &report.providers {
        println!(
            "  {:<18} today=${:.2}  7d=${:.2}  mtd=${:.2}  today_sessions={}",
            p.display_name, p.today_cost_usd, p.week_cost_usd, p.month_cost_usd, p.today_sessions
        );
    }
    if report.hosts.len() > 1
        || report
            .hosts
            .iter()
            .any(|h| !h.is_local || h.sync_error.is_some())
    {
        println!("Hosts:");
        for h in &report.hosts {
            let tag = if h.is_local { " (local)" } else { "" };
            let err = h
                .sync_error
                .as_deref()
                .map(|e| format!("  [sync warning: {e}]"))
                .unwrap_or_default();
            println!(
                "  {:<18} today=${:.2}  7d=${:.2}  mtd=${:.2}  mtd_sessions={}{}",
                format!("{}{tag}", h.host),
                h.today_cost_usd,
                h.week_cost_usd,
                h.month_cost_usd,
                h.month_sessions,
                err
            );
        }
    }
}

fn print_settings_summary(s: &AppSettings) {
    println!("Theme:            {}", s.theme.label());
    println!("Menu bar:         {}", s.menubar_display.label());
    println!("Default refresh:  {}s", s.default_refresh_secs);
    println!(
        "Insights refresh: {}s (enabled={}, sync_remotes={})",
        s.insights_refresh_secs, s.local_insights, s.sync_remote_hosts
    );
    println!(
        "AWS defaults:     policy={}, monthly_cap={}",
        s.aws_default_policy.label(),
        s.aws_monthly_request_cap
    );
    println!(
        "Thresholds:       warning<={}%, critical<={}% remaining",
        s.warning_threshold_pct, s.critical_threshold_pct
    );
    println!(
        "Notifications:    enabled={}, default_used>={}%, errors={}, resets={}",
        s.notifications_enabled,
        s.default_notification_threshold_pct,
        s.notify_on_errors,
        s.notify_on_resets
    );
    println!(
        "Web view:         enabled={}, listen={}:{}, refresh={}",
        s.web_server_enabled, s.web_server_bind, s.web_server_port, s.web_server_allow_refresh
    );
    println!("Open at login:    {}", autostart::is_enabled());
}

fn print_root_help() {
    println!("burnrate {}", env!("CARGO_PKG_VERSION"));
    println!("Native desktop, menu-bar, and CLI usage monitor for AI coding harnesses & APIs.");
    println!();
    println!("USAGE:");
    println!("  burnrate [--show]                 Launch the desktop & menu-bar app");
    println!("  burnrate <command> [options]      Run a headless CLI or agent command");
    println!();
    println!("COMMANDS:");
    println!(
        "  status        Show account quotas, balances, and spend (supports --cached, --json)"
    );
    println!(
        "  alerts        List active alerts or send a desktop test notification (`alerts test`)"
    );
    println!(
        "  refresh       Refresh free providers (or a single account; --force-billable for AWS)"
    );
    println!(
        "  accounts      Manage accounts (list, get, detect, enable, disable, add, update, remove, reorder)"
    );
    println!("  insights      Show scriber-powered local usage insights across 24 harnesses");
    println!("  aws-budget    Show monthly AWS Cost Explorer API request count and cap");
    println!(
        "  aws-profiles  List locally configured AWS CLI profiles (~/.aws/config & credentials)"
    );
    println!("  settings      Inspect or update Burnrate settings (get, set)");
    println!("  update        Check for or install signed Burnrate updates (check, install)");
    println!(
        "  skill         Install, update, inspect, or remove the Burnrate Agent Skill (SKILL.md)"
    );
    println!("  cli-link      Manage the ~/.local/bin/burnrate symlink to this binary");
    println!("  mcp           Start the optional stdio Model Context Protocol (MCP) server");
    println!("  serve         Serve a lightweight mobile-friendly usage view over HTTP");
    println!(
        "  debug         Low-level diagnostics CLI (env, detect, load, snapshot, insights, aws-budget)"
    );
    println!();
    println!("Run `burnrate <command> --help` for detailed options.");
}

fn print_subcommand_help(cmd: &str) {
    match cmd {
        "status" => {
            println!("usage: burnrate status [--cached] [--provider <kind>] [--json]");
        }
        "alerts" => {
            println!("usage: burnrate alerts [--cached] [--json]");
            println!("       burnrate alerts test [--json]");
        }
        "refresh" => {
            println!("usage: burnrate refresh [account-id-or-label] [--force-billable] [--json]");
            println!(
                "  Refreshes all free providers when no account is specified (never polls billable AWS)."
            );
            println!(
                "  Pass --force-billable ONLY when explicitly forcing a live AWS Cost Explorer call."
            );
        }
        "accounts" => {
            println!("usage: burnrate accounts <subcommand> [options]");
            println!("  list [--json]");
            println!("  get <id-or-label> [--json]");
            println!("  detect [--json]");
            println!("  enable <id-or-label> [--json]");
            println!("  disable <id-or-label> [--json]");
            println!("  add <provider> --label <name> [--budget <usd>] [--refresh <policy>]");
            println!(
                "      [--aws-profile <p>] [--aws-region <r>] [--aws-category <Label=Service>]"
            );
            println!(
                "      [--aws-categories-json <json>] [--copy-aws-categories-from <id-or-label>]"
            );
            println!(
                "      [--copilot-plan <plan>] [--notify on|off] [--notify-threshold <pct|none>]"
            );
            println!(
                "      [--notify-errors on|off] [--notify-resets on|off] [--bucket-rule <key>:<pct|on|off>] [--bucket-rules-json <json>]"
            );
            println!(
                "      [--secret-env <VAR> | --secret-stdin] [--secret-storage keyring|plaintext] [--json]"
            );
            println!(
                "  update <id-or-label> [--label <name>] [--enable|--disable] [--budget <usd|none>]"
            );
            println!("      [--refresh <policy>] [--aws-profile <p|none>] [--aws-region <r|none>]");
            println!(
                "      [--aws-category <Label=Service>] [--aws-categories-json <json>] [--copy-aws-categories-from <id>]"
            );
            println!(
                "      [--notify on|off] [--notify-threshold <pct|none>] [--notify-errors on|off] [--notify-resets on|off]"
            );
            println!(
                "      [--bucket-rule <key>:<pct|on|off>] [--clear-bucket-rule <key>] [--bucket-rules-json <json>] [--json]"
            );
            println!("  remove <id-or-label> [--json]");
            println!("  reorder <id-or-label-1> <id-or-label-2> ... [--json]");
        }
        "insights" => println!("usage: burnrate insights [--host <host>] [--sync] [--json]"),
        "aws-budget" => println!("usage: burnrate aws-budget [--json]"),
        "aws-profiles" => println!("usage: burnrate aws-profiles [--json]"),
        "settings" => {
            println!("usage: burnrate settings <get|set> [options]");
            println!("  get [--json]");
            println!(
                "  set [--default-refresh <dur>] [--insights-refresh <dur>] [--aws-default-policy <policy>]"
            );
            println!(
                "      [--aws-cap <n>] [--warning-threshold <pct>] [--critical-threshold <pct>]"
            );
            println!(
                "      [--notifications on|off] [--notify-threshold <pct>] [--notify-errors on|off] [--notify-resets on|off]"
            );
            println!(
                "      [--local-insights on|off] [--sync-remotes on|off] [--theme system|dark|light] [--menubar icon-only|status-badge|worst-quota]"
            );
            println!(
                "      [--hide-dock on|off] [--start-in-tray on|off] [--open-at-login on|off]"
            );
            println!(
                "      [--web-server on|off] [--web-bind <ip>] [--web-port <port>] [--web-allow-refresh on|off]"
            );
            println!(
                "      [--update-channel stable|nightly] [--auto-check-updates on|off] [--auto-install-updates on|off] [--json]"
            );
        }
        "update" => {
            println!("usage: burnrate update <check|status|install> [options]");
            println!("  check [--channel stable|nightly] [--json]");
            println!("  install [--channel stable|nightly] [--no-relaunch] [--json]");
        }
        "skill" => {
            println!("usage: burnrate skill <status|install|uninstall|print> [options]");
            println!("  status [--json]");
            println!("  install [--agent <id>[,<id>...]] [--all] [--force] [--json]");
            println!("  uninstall [--agent <id>[,<id>...]] [--json]");
            println!("  print");
        }
        "cli-link" => {
            println!("usage: burnrate cli-link <status|install|uninstall> [--force] [--json]");
        }
        _ => print_root_help(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_launch_services_flags_still_launch_gui() {
        assert!(is_gui_launch_arg("--show"));
        assert!(is_gui_launch_arg("-psn_0_123456"));
        assert!(is_gui_launch_arg("-NSDocumentRevisionsDebugMode"));
        assert!(is_gui_launch_arg("-AppleLanguages"));
        assert!(!is_gui_launch_arg("status"));
        assert!(!is_gui_launch_arg("--unknown"));
    }

    #[test]
    fn expands_long_equals_flags_for_agents_and_humans() {
        let input: Vec<String> = vec![
            "--provider=aws".into(),
            "--budget=250".into(),
            "--label".into(),
            "a=b".into(),
            "--cached".into(),
        ];
        let expanded = expand_long_equals(&input);
        assert_eq!(
            expanded,
            vec![
                "--provider",
                "aws",
                "--budget",
                "250",
                "--label",
                "a=b",
                "--cached"
            ]
        );
    }
}
