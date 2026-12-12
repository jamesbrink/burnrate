//! scriber 0.18-backed local usage insights across all 21 local agent harnesses.
//!
//! Covers all 11 Burnrate local-backed harnesses — Claude Code, Codex,
//! Antigravity, GitHub Copilot (CLI + VS Code), Gemini CLI, Pi, OMP, OpenCode,
//! Cline, Roo Code, and OpenClaw — plus the 9 additional Tier-A harnesses
//! supported by `scriber 0.18` (Cursor, Goose, Zed, Kilo Code, Factory Droid,
//! Kiro, Mistral Vibe, Crush, and OpenHands) via `~/.scriber/index.db`
//! (`SCRIBER_DIR` override; legacy `~/.claudex` migrates automatically).
//!
//! Everything here is strictly local — no HTTP, no credentials. Local history
//! cannot be attributed to one of several accounts of the same provider, so
//! metrics are always provider-level.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use scriber::api::{Filter, Provider, Scriber, ScriberConfig};
use scriber::index::{ModelUsageRow, ProjectSummaryRow, TimelineRow, ToolRow};
use scriber::stats::canonical_tool_name;

use crate::models::{
    LocalDailyUsage, LocalModelUsage, LocalProjectCost, LocalToolUsage, LocalUsageReport,
    ProviderKind, ProviderLocalUsage,
};

const TIMELINE_DAYS: usize = 14;
const TOP_LIMIT: usize = 5;
const TOOL_QUERY_LIMIT: usize = 256;

/// Every Burnrate provider backed by local session transcripts in `scriber 0.18`.
pub(crate) const ALL_LOCAL_INSIGHT_PROVIDERS: &[ProviderKind] = &[
    ProviderKind::ClaudeCode,
    ProviderKind::Codex,
    ProviderKind::Antigravity,
    ProviderKind::Copilot,
    ProviderKind::GeminiCli,
    ProviderKind::Pi,
    ProviderKind::Omp,
    ProviderKind::OpenCode,
    ProviderKind::Cline,
    ProviderKind::RooCode,
    ProviderKind::OpenClaw,
];

/// Additional Tier-A local harnesses indexed by `scriber 0.18` that do not yet
/// have a standalone Burnrate account card, surfaced automatically in Local
/// Insights whenever transcripts exist on disk.
const EXTRA_SCRIBER_HARNESSES: &[(Provider, &str, &str)] = &[
    (Provider::Cursor, "cursor", "Cursor"),
    (Provider::Goose, "goose", "Goose"),
    (Provider::Zed, "zed", "Zed"),
    (Provider::Kilo, "kilo", "Kilo Code"),
    (Provider::Droid, "droid", "Factory Droid"),
    (Provider::Kiro, "kiro", "Kiro"),
    (Provider::Vibe, "vibe", "Mistral Vibe"),
    (Provider::Crush, "crush", "Crush"),
    (Provider::OpenHands, "openhands", "OpenHands"),
];

/// The scriber providers backing a Burnrate provider, or `None` for cloud/API-only
/// providers with no local scriber transcript source.
pub(crate) fn scriber_kinds(provider: ProviderKind) -> Option<Vec<Provider>> {
    match provider {
        ProviderKind::ClaudeCode => Some(vec![Provider::Claude]),
        ProviderKind::Codex => Some(vec![Provider::Codex]),
        ProviderKind::Antigravity => Some(vec![Provider::Antigravity]),
        ProviderKind::Copilot => Some(vec![Provider::Copilot, Provider::CopilotVscode]),
        ProviderKind::GeminiCli => Some(vec![Provider::Gemini]),
        ProviderKind::Pi => Some(vec![Provider::Pi]),
        ProviderKind::Omp => Some(vec![Provider::Omp]),
        ProviderKind::OpenCode => Some(vec![Provider::OpenCode]),
        ProviderKind::Cline => Some(vec![Provider::Cline]),
        ProviderKind::RooCode => Some(vec![Provider::Roo]),
        ProviderKind::OpenClaw => Some(vec![Provider::OpenClaw]),
        ProviderKind::OpenRouter
        | ProviderKind::Runpod
        | ProviderKind::Aws
        | ProviderKind::Nous
        | ProviderKind::DeepSeek
        | ProviderKind::AnthropicApi
        | ProviderKind::OpenAiApi => None,
    }
}

/// Build the local-usage report across `providers` (deduplicated, order preserved)
/// plus all additional active harnesses indexed by `scriber 0.18`.
/// Runs scriber on a blocking thread and never errors — failures degrade to
/// `available: false` so a broken index can never take down the UI.
pub(crate) async fn collect_local_usage(providers: Vec<ProviderKind>) -> LocalUsageReport {
    match tokio::task::spawn_blocking(move || collect_blocking(None, Vec::new(), &providers)).await
    {
        Ok(report) => report,
        Err(error) => unavailable(format!("local insights task failed: {error}")),
    }
}

/// Collect a single provider's local usage snapshot (used by local-harness
/// accounts like Pi, OMP, Gemini CLI, OpenCode, Cline, Roo Code, OpenClaw).
pub(crate) async fn collect_single_provider_usage(
    provider: ProviderKind,
) -> Result<Option<ProviderLocalUsage>> {
    let Some(kinds) = scriber_kinds(provider) else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let mut client = Scriber::with_config(ScriberConfig {
            state_dir: None,
            providers: kinds.clone(),
            ..ScriberConfig::default()
        })?;
        harness_usage(
            &mut client,
            Some(provider),
            provider.as_str(),
            provider.display_name(),
            &kinds,
            Local::now(),
        )
    })
    .await
    .map_err(|error| anyhow::anyhow!("local provider scan task failed: {error}"))?
}

fn unavailable(message: String) -> LocalUsageReport {
    LocalUsageReport {
        available: false,
        message: Some(message),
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
        generated_at: Utc::now(),
    }
}

fn collect_blocking(
    state_dir: Option<PathBuf>,
    scope: Vec<Provider>,
    providers: &[ProviderKind],
) -> LocalUsageReport {
    match try_collect(state_dir, scope, providers) {
        Ok(report) => report,
        Err(error) => unavailable(format!("local insights unavailable: {error:#}")),
    }
}

fn try_collect(
    state_dir: Option<PathBuf>,
    scope: Vec<Provider>,
    providers: &[ProviderKind],
) -> Result<LocalUsageReport> {
    let include_extra = scope.is_empty();
    let mut client = Scriber::with_config(ScriberConfig {
        state_dir,
        providers: scope.clone(),
        ..ScriberConfig::default()
    })?;
    let now = Local::now();

    let mut rows = Vec::new();
    let mut seen: Vec<ProviderKind> = Vec::new();
    let mut active_kinds: Vec<Provider> = Vec::new();

    for &provider in providers {
        if seen.contains(&provider) {
            continue;
        }
        seen.push(provider);
        let Some(kinds) = scriber_kinds(provider) else {
            continue;
        };
        if let Some(usage) = harness_usage(
            &mut client,
            Some(provider),
            provider.as_str(),
            provider.display_name(),
            &kinds,
            now,
        )? {
            active_kinds.extend(kinds);
            rows.push(usage);
        }
    }

    if include_extra {
        for &(kind, source_id, display_name) in EXTRA_SCRIBER_HARNESSES {
            if let Some(usage) =
                harness_usage(&mut client, None, source_id, display_name, &[kind], now)?
            {
                active_kinds.push(kind);
                rows.push(usage);
            }
        }
    }

    let total_today_cost_usd: f64 = rows.iter().map(|r| r.today_cost_usd).sum();
    let total_week_cost_usd: f64 = rows.iter().map(|r| r.week_cost_usd).sum();
    let total_month_cost_usd: f64 = rows.iter().map(|r| r.month_cost_usd).sum();
    let total_today_sessions: i64 = rows.iter().map(|r| r.today_sessions).sum();
    let total_month_input_tokens: i64 = rows.iter().map(|r| r.month_input_tokens).sum();
    let total_month_output_tokens: i64 = rows.iter().map(|r| r.month_output_tokens).sum();
    let total_month_cache_read_tokens: i64 = rows.iter().map(|r| r.month_cache_read_tokens).sum();
    let total_month_cache_creation_tokens: i64 =
        rows.iter().map(|r| r.month_cache_creation_tokens).sum();
    let total_projected_month_cost_usd =
        projected_month_cost(total_month_cost_usd, now.date_naive());
    let combined_daily = merge_daily_series(&rows, now.date_naive());

    let (median_turn_duration_ms, total_files_modified, total_prs, top_tools, top_projects) =
        if active_kinds.is_empty() {
            (None, 0, 0, Vec::new(), Vec::new())
        } else {
            let overall_month_filter = Filter {
                providers: active_kinds,
                since: Some(start_of_month(now)),
                ..Filter::default()
            };
            let summary = client.summary(overall_month_filter.clone()).ok();
            let top_tools = client
                .tools(None, overall_month_filter.clone(), TOOL_QUERY_LIMIT)
                .map(canonical_tool_breakdown)
                .unwrap_or_default();
            let top_projects = client
                .projects(None, overall_month_filter, TOP_LIMIT)
                .map(project_breakdown)
                .unwrap_or_default();
            match summary {
                Some(s) => (
                    s.median_turn_duration_ms,
                    s.files_modified_count,
                    s.pr_count,
                    top_tools,
                    top_projects,
                ),
                None => (None, 0, 0, top_tools, top_projects),
            }
        };

    let message = rows
        .is_empty()
        .then(|| "No local session history found yet.".to_string());
    Ok(LocalUsageReport {
        available: true,
        message,
        providers: rows,
        total_today_cost_usd,
        total_week_cost_usd,
        total_month_cost_usd,
        total_projected_month_cost_usd,
        total_today_sessions,
        total_month_input_tokens,
        total_month_output_tokens,
        total_month_cache_read_tokens,
        total_month_cache_creation_tokens,
        median_turn_duration_ms,
        total_files_modified,
        total_prs,
        top_tools,
        top_projects,
        combined_daily,
        generated_at: Utc::now(),
    })
}

fn merge_daily_series(rows: &[ProviderLocalUsage], today: NaiveDate) -> Vec<LocalDailyUsage> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut by_date: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for offset in (0..TIMELINE_DAYS as i64).rev() {
        if let Some(date) = today.checked_sub_days(chrono::Days::new(offset as u64)) {
            by_date.insert(date.format("%Y-%m-%d").to_string(), (0.0, 0));
        }
    }
    for provider in rows {
        for day in &provider.daily {
            let entry = by_date.entry(day.date.clone()).or_insert((0.0, 0));
            entry.0 += day.cost_usd;
            entry.1 += day.sessions;
        }
    }
    by_date
        .into_iter()
        .map(|(date, (cost_usd, sessions))| LocalDailyUsage {
            date,
            cost_usd,
            sessions,
        })
        .collect()
}

fn harness_usage(
    client: &mut Scriber,
    provider: Option<ProviderKind>,
    source_id: &str,
    display_name: &str,
    kinds: &[Provider],
    now: DateTime<Local>,
) -> Result<Option<ProviderLocalUsage>> {
    let since = |value: String| Filter {
        providers: kinds.to_vec(),
        since: Some(value),
        ..Filter::default()
    };

    let month_filter = since(start_of_month(now));
    let month = client.cost_summary(None, month_filter.clone())?;
    let week = client.cost_summary(None, since("7d".to_string()))?;
    let timeline = client.timeline(since(format!("{TIMELINE_DAYS}d")), false, TIMELINE_DAYS)?;
    let has_timeline_activity = timeline
        .iter()
        .any(|row| row.session_count > 0 || row.cost_usd > 0.0);
    if month.session_count == 0
        && month.cost_usd <= 0.0
        && week.session_count == 0
        && !has_timeline_activity
    {
        return Ok(None);
    }

    let today = client.cost_summary(None, since(start_of_day(now)))?;
    let (top_model, model_distribution) =
        model_breakdown(client.models(None, month_filter.clone())?);
    let top_projects = project_breakdown(client.projects(None, month_filter.clone(), TOP_LIMIT)?);
    let summary = client.summary(month_filter.clone()).ok();
    let top_tools = client
        .tools(None, month_filter, TOOL_QUERY_LIMIT)
        .map(canonical_tool_breakdown)
        .unwrap_or_default();

    Ok(Some(ProviderLocalUsage {
        provider,
        source_id: source_id.to_string(),
        display_name: display_name.to_string(),
        today_cost_usd: today.cost_usd,
        today_sessions: today.session_count,
        week_cost_usd: week.cost_usd,
        month_cost_usd: month.cost_usd,
        projected_month_cost_usd: projected_month_cost(month.cost_usd, now.date_naive()),
        month_input_tokens: month.input_tokens,
        month_output_tokens: month.output_tokens,
        month_cache_read_tokens: month.cache_read_tokens,
        month_cache_creation_tokens: month.cache_creation_tokens,
        median_turn_duration_ms: summary.as_ref().and_then(|s| s.median_turn_duration_ms),
        files_modified_count: summary.as_ref().map_or(0, |s| s.files_modified_count),
        pr_count: summary.as_ref().map_or(0, |s| s.pr_count),
        top_tools,
        top_model,
        model_distribution,
        top_projects,
        daily: daily_series(timeline, now.date_naive()),
    }))
}

fn project_breakdown(rows: Vec<ProjectSummaryRow>) -> Vec<LocalProjectCost> {
    rows.into_iter()
        .map(|row| {
            let label = if row.label.trim().is_empty() {
                row.project
            } else {
                row.label
            };
            LocalProjectCost {
                project: label,
                sessions: row.session_count,
                cost_usd: row.cost_usd,
                worktree_count: row.worktree_count,
                providers: row.providers,
            }
        })
        .collect()
}

fn canonical_tool_breakdown(rows: Vec<ToolRow>) -> Vec<LocalToolUsage> {
    let mut totals: BTreeMap<&'static str, i64> = BTreeMap::new();
    for row in rows {
        if row.count <= 0 {
            continue;
        }
        let canonical = canonical_tool_name(&row.tool_name);
        *totals.entry(canonical).or_insert(0) += row.count;
    }
    let mut list: Vec<LocalToolUsage> = totals
        .into_iter()
        .map(|(tool, count)| LocalToolUsage {
            tool: tool.to_string(),
            count,
        })
        .collect();
    list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.tool.cmp(&b.tool)));
    list.truncate(TOP_LIMIT);
    list
}

fn daily_series(rows: Vec<TimelineRow>, today: NaiveDate) -> Vec<LocalDailyUsage> {
    let mut by_date: BTreeMap<String, (f64, i64)> = BTreeMap::new();
    for offset in (0..TIMELINE_DAYS as i64).rev() {
        if let Some(date) = today.checked_sub_days(chrono::Days::new(offset as u64)) {
            by_date.insert(date.format("%Y-%m-%d").to_string(), (0.0, 0));
        }
    }
    for row in rows {
        let entry = by_date.entry(row.bucket).or_insert((0.0, 0));
        entry.0 += row.cost_usd;
        entry.1 += row.session_count;
    }
    by_date
        .into_iter()
        .map(|(date, (cost_usd, sessions))| LocalDailyUsage {
            date,
            cost_usd,
            sessions,
        })
        .collect()
}

fn model_breakdown(rows: Vec<ModelUsageRow>) -> (Option<String>, Vec<LocalModelUsage>) {
    let mut distribution: Vec<LocalModelUsage> = rows
        .into_iter()
        .filter(|row| row.session_count > 0 || row.cost_usd > 0.0)
        .map(|row| LocalModelUsage {
            model: row.model,
            sessions: row.session_count,
            cost_usd: row.cost_usd,
        })
        .collect();
    distribution.sort_by(|a, b| {
        b.cost_usd
            .total_cmp(&a.cost_usd)
            .then(b.sessions.cmp(&a.sessions))
    });
    distribution.truncate(TOP_LIMIT);
    let top_model = distribution.first().map(|row| row.model.clone());
    (top_model, distribution)
}

pub(crate) fn projected_month_cost(month_cost: f64, today: NaiveDate) -> Option<f64> {
    if month_cost <= 0.0 {
        return None;
    }
    let day = f64::from(today.day());
    let days = f64::from(days_in_month(today.year(), today.month()));
    Some(month_cost * days / day)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next_month_start = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next_month_start
        .and_then(|date| date.pred_opt())
        .map(|date| date.day())
        .expect("every month has a last day")
}

fn start_of_day(now: DateTime<Local>) -> String {
    local_midnight(now.date_naive()).to_rfc3339()
}

fn start_of_month(now: DateTime<Local>) -> String {
    let first = now.date_naive().with_day(1).expect("day 1 exists");
    local_midnight(first).to_rfc3339()
}

fn start_of_month_utc(now: DateTime<Utc>) -> String {
    let first = now
        .date_naive()
        .with_day(1)
        .expect("day 1 exists")
        .and_hms_opt(0, 0, 0)
        .expect("midnight exists")
        .and_utc();
    first.to_rfc3339()
}

fn local_midnight(date: NaiveDate) -> DateTime<Utc> {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight exists");
    naive
        .and_local_timezone(Local)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| naive.and_utc())
}

pub(crate) async fn copilot_premium_requests_mtd() -> Result<u64> {
    match tokio::task::spawn_blocking(|| premium_requests_blocking(None)).await {
        Ok(result) => result,
        Err(error) => Err(anyhow::anyhow!("premium request scan task failed: {error}")),
    }
}

fn premium_requests_blocking(state_dir: Option<PathBuf>) -> Result<u64> {
    let mut client = Scriber::with_config(ScriberConfig {
        state_dir,
        providers: vec![Provider::Copilot],
        ..ScriberConfig::default()
    })?;
    let filter = Filter {
        providers: vec![Provider::Copilot],
        // Copilot premium request allowances reset on the 1st of each month at 00:00 UTC.
        since: Some(start_of_month_utc(Utc::now())),
        ..Filter::default()
    };
    let sessions = client.sessions(None, None, filter, 100_000)?;
    Ok(sum_premium_requests(&sessions))
}

pub(crate) fn sum_premium_requests(sessions: &[scriber::index::IndexedSession]) -> u64 {
    sessions
        .iter()
        .filter_map(|session| session.extras.as_deref())
        .filter_map(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .filter_map(|extras| extras.get("premium_requests").and_then(|v| v.as_u64()))
        .sum()
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;

    use chrono::{DateTime, Utc};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    pub(crate) fn with_scriber_env<R>(
        state_dir: Option<&Path>,
        copilot_dir: Option<&Path>,
        body: impl FnOnce() -> R,
    ) -> R {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        let apply = |key: &str, value: Option<&Path>| match value {
            Some(dir) => unsafe { std::env::set_var(key, dir) },
            None => unsafe { std::env::remove_var(key) },
        };
        apply("SCRIBER_DIR", state_dir);
        apply("SCRIBER_COPILOT_DIR", copilot_dir);
        unsafe {
            std::env::remove_var("CLAUDEX_DIR");
            std::env::remove_var("CLAUDEX_COPILOT_DIR");
        }
        struct ResetOnDrop;
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                unsafe {
                    std::env::remove_var("SCRIBER_DIR");
                    std::env::remove_var("SCRIBER_COPILOT_DIR");
                    std::env::remove_var("CLAUDEX_DIR");
                    std::env::remove_var("CLAUDEX_COPILOT_DIR");
                }
            }
        }
        let _reset = ResetOnDrop;
        body()
    }

    pub(crate) fn write_copilot_fixture(
        base: &Path,
        session_id: &str,
        at: DateTime<Utc>,
        premium_requests: u64,
    ) {
        let dir = base.join("session-state").join(session_id);
        fs::create_dir_all(&dir).unwrap();
        let ts = at.to_rfc3339();
        let later = (at + chrono::Duration::minutes(5)).to_rfc3339();
        let events = format!(
            concat!(
                "{{\"type\":\"session.start\",\"timestamp\":\"{ts}\",\"data\":{{\"sessionId\":\"{id}\",",
                "\"selectedModel\":\"gpt-5\",\"context\":{{\"cwd\":\"/work/demo\"}}}}}}\n",
                "{{\"type\":\"user.message\",\"timestamp\":\"{ts}\",\"data\":{{\"content\":\"hi\"}}}}\n",
                "{{\"type\":\"session.shutdown\",\"timestamp\":\"{later}\",\"data\":{{",
                "\"totalPremiumRequests\":{premium},",
                "\"modelMetrics\":{{\"gpt-5\":{{\"usage\":{{\"inputTokens\":120,\"outputTokens\":40,",
                "\"cacheReadTokens\":600,\"cacheWriteTokens\":80}},\"requests\":{{\"count\":2}}}}}}}}}}\n",
            ),
            ts = ts,
            later = later,
            id = session_id,
            premium = premium_requests,
        );
        fs::write(dir.join("events.jsonl"), events).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::test_support::{with_scriber_env, write_copilot_fixture};
    use super::*;

    #[test]
    fn maps_all_local_harnesses_and_antigravity_to_scriber_kinds() {
        assert_eq!(
            scriber_kinds(ProviderKind::ClaudeCode),
            Some(vec![Provider::Claude])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Codex),
            Some(vec![Provider::Codex])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Antigravity),
            Some(vec![Provider::Antigravity])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Copilot),
            Some(vec![Provider::Copilot, Provider::CopilotVscode])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::GeminiCli),
            Some(vec![Provider::Gemini])
        );
        assert_eq!(scriber_kinds(ProviderKind::Pi), Some(vec![Provider::Pi]));
        assert_eq!(scriber_kinds(ProviderKind::Omp), Some(vec![Provider::Omp]));
        assert_eq!(
            scriber_kinds(ProviderKind::OpenCode),
            Some(vec![Provider::OpenCode])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::Cline),
            Some(vec![Provider::Cline])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::RooCode),
            Some(vec![Provider::Roo])
        );
        assert_eq!(
            scriber_kinds(ProviderKind::OpenClaw),
            Some(vec![Provider::OpenClaw])
        );
        assert_eq!(scriber_kinds(ProviderKind::Aws), None);
        assert_eq!(scriber_kinds(ProviderKind::OpenRouter), None);
    }

    #[test]
    fn canonical_tool_breakdown_unifies_cross_harness_tools() {
        let rows = vec![
            ToolRow {
                tool_name: "Bash".into(),
                count: 10,
            },
            ToolRow {
                tool_name: "default_api:run_command".into(),
                count: 5,
            },
            ToolRow {
                tool_name: "read_file".into(),
                count: 8,
            },
            ToolRow {
                tool_name: "Read".into(),
                count: 4,
            },
            ToolRow {
                tool_name: "apply_patch".into(),
                count: 7,
            },
        ];
        let out = canonical_tool_breakdown(rows);
        assert_eq!(out[0].tool, "shell");
        assert_eq!(out[0].count, 15);
        assert_eq!(out[1].tool, "read");
        assert_eq!(out[1].count, 12);
        assert_eq!(out[2].tool, "edit");
        assert_eq!(out[2].count, 7);
    }

    #[test]
    fn collects_copilot_usage_and_cache_tokens_from_hermetic_fixture() {
        let state = tempdir().unwrap();
        let copilot_home = tempdir().unwrap();
        write_copilot_fixture(copilot_home.path(), "11111111-aaaa", Utc::now(), 7);

        let report = with_scriber_env(Some(state.path()), Some(copilot_home.path()), || {
            collect_blocking(
                Some(state.path().to_path_buf()),
                vec![Provider::Copilot],
                &[ProviderKind::Copilot, ProviderKind::OpenRouter],
            )
        });

        assert!(report.available, "report: {:?}", report.message);
        assert_eq!(report.providers.len(), 1);
        assert_eq!(report.providers[0].provider, Some(ProviderKind::Copilot));
        assert_eq!(report.total_today_sessions, 1);
        assert_eq!(report.total_month_cache_read_tokens, 600);
        assert_eq!(report.total_month_cache_creation_tokens, 80);
        assert!(report.cache_hit_rate_pct().is_some_and(|r| r > 70.0));
        assert_eq!(report.top_projects.len(), 1);
    }
}
