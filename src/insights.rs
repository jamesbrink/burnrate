//! claudex 0.16-backed local usage insights across all 11 local agent harnesses.
//!
//! Covers Claude Code, Codex, GitHub Copilot (CLI + VS Code), Gemini CLI, Pi,
//! OMP, OpenCode, Cline, Roo Code, and OpenClaw via `~/.claudex/index.db`
//! (`CLAUDEX_DIR` override). Everything here is strictly local — no HTTP, no
//! credentials. Local history cannot be attributed to one of several accounts
//! of the same provider, so metrics are always provider-level.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use claudex::api::{Claudex, ClaudexConfig, Filter, Provider};
use claudex::index::{ModelUsageRow, TimelineRow};

use crate::models::{
    LocalDailyUsage, LocalModelUsage, LocalProjectCost, LocalUsageReport, ProviderKind,
    ProviderLocalUsage,
};

const TIMELINE_DAYS: usize = 14;
const TOP_LIMIT: usize = 5;

/// Every Burnrate provider backed by local session transcripts in claudex 0.16.
pub(crate) const ALL_LOCAL_INSIGHT_PROVIDERS: &[ProviderKind] = &[
    ProviderKind::ClaudeCode,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::GeminiCli,
    ProviderKind::Pi,
    ProviderKind::Omp,
    ProviderKind::OpenCode,
    ProviderKind::Cline,
    ProviderKind::RooCode,
    ProviderKind::OpenClaw,
];

/// The claudex providers backing a Burnrate provider, or `None` for cloud/API-only
/// providers with no local claudex transcript source.
pub(crate) fn claudex_kinds(provider: ProviderKind) -> Option<Vec<Provider>> {
    match provider {
        ProviderKind::ClaudeCode => Some(vec![Provider::Claude]),
        ProviderKind::Codex => Some(vec![Provider::Codex]),
        ProviderKind::Copilot => Some(vec![Provider::Copilot, Provider::CopilotVscode]),
        ProviderKind::GeminiCli => Some(vec![Provider::Gemini]),
        ProviderKind::Pi => Some(vec![Provider::Pi]),
        ProviderKind::Omp => Some(vec![Provider::Omp]),
        ProviderKind::OpenCode => Some(vec![Provider::OpenCode]),
        ProviderKind::Cline => Some(vec![Provider::Cline]),
        ProviderKind::RooCode => Some(vec![Provider::Roo]),
        ProviderKind::OpenClaw => Some(vec![Provider::OpenClaw]),
        ProviderKind::Antigravity
        | ProviderKind::OpenRouter
        | ProviderKind::Runpod
        | ProviderKind::Aws
        | ProviderKind::Nous
        | ProviderKind::DeepSeek
        | ProviderKind::AnthropicApi
        | ProviderKind::OpenAiApi => None,
    }
}

/// Build the local-usage report across `providers` (deduplicated, order preserved).
/// Runs claudex on a blocking thread and never errors — failures degrade to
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
    let Some(kinds) = claudex_kinds(provider) else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let mut client = Claudex::with_config(ClaudexConfig {
            state_dir: None,
            providers: kinds.clone(),
        })?;
        provider_usage(&mut client, provider, &kinds, Local::now())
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
    let mut client = Claudex::with_config(ClaudexConfig {
        state_dir,
        providers: scope,
    })?;
    let now = Local::now();

    let mut rows = Vec::new();
    let mut seen: Vec<ProviderKind> = Vec::new();
    for &provider in providers {
        if seen.contains(&provider) {
            continue;
        }
        seen.push(provider);
        let Some(kinds) = claudex_kinds(provider) else {
            continue;
        };
        if let Some(usage) = provider_usage(&mut client, provider, &kinds, now)? {
            rows.push(usage);
        }
    }

    let total_today_cost_usd: f64 = rows.iter().map(|r| r.today_cost_usd).sum();
    let total_week_cost_usd: f64 = rows.iter().map(|r| r.week_cost_usd).sum();
    let total_month_cost_usd: f64 = rows.iter().map(|r| r.month_cost_usd).sum();
    let total_today_sessions: i64 = rows.iter().map(|r| r.today_sessions).sum();
    let total_month_input_tokens: i64 = rows.iter().map(|r| r.month_input_tokens).sum();
    let total_month_output_tokens: i64 = rows.iter().map(|r| r.month_output_tokens).sum();
    let total_projected_month_cost_usd =
        projected_month_cost(total_month_cost_usd, now.date_naive());
    let combined_daily = merge_daily_series(&rows);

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
        combined_daily,
        generated_at: Utc::now(),
    })
}

fn merge_daily_series(rows: &[ProviderLocalUsage]) -> Vec<LocalDailyUsage> {
    let mut by_date: BTreeMap<String, (f64, i64)> = BTreeMap::new();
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

fn provider_usage(
    client: &mut Claudex,
    provider: ProviderKind,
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
    if month.session_count == 0 && month.cost_usd <= 0.0 && week.session_count == 0 {
        return Ok(None);
    }

    let today = client.cost_summary(None, since(start_of_day(now)))?;
    let timeline = client.timeline(since(format!("{TIMELINE_DAYS}d")), false, TIMELINE_DAYS)?;
    let (top_model, model_distribution) =
        model_breakdown(client.models(None, month_filter.clone())?);
    let top_projects = client
        .costs_by_project(None, month_filter, TOP_LIMIT)?
        .into_iter()
        .map(|row| LocalProjectCost {
            project: row.project,
            sessions: row.session_count,
            cost_usd: row.cost_usd,
        })
        .collect();

    Ok(Some(ProviderLocalUsage {
        provider,
        today_cost_usd: today.cost_usd,
        today_sessions: today.session_count,
        week_cost_usd: week.cost_usd,
        month_cost_usd: month.cost_usd,
        projected_month_cost_usd: projected_month_cost(month.cost_usd, now.date_naive()),
        month_input_tokens: month.input_tokens,
        month_output_tokens: month.output_tokens,
        top_model,
        model_distribution,
        top_projects,
        daily: daily_series(timeline),
    }))
}

fn daily_series(rows: Vec<TimelineRow>) -> Vec<LocalDailyUsage> {
    let mut daily: Vec<LocalDailyUsage> = rows
        .into_iter()
        .map(|row| LocalDailyUsage {
            date: row.bucket,
            cost_usd: row.cost_usd,
            sessions: row.session_count,
        })
        .collect();
    daily.sort_by(|a, b| a.date.cmp(&b.date));
    daily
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
    let mut client = Claudex::with_config(ClaudexConfig {
        state_dir,
        providers: vec![Provider::Copilot],
    })?;
    let filter = Filter {
        providers: vec![Provider::Copilot],
        since: Some(start_of_month(Local::now())),
        ..Filter::default()
    };
    let sessions = client.sessions(None, None, filter, 100_000)?;
    Ok(sum_premium_requests(&sessions))
}

pub(crate) fn sum_premium_requests(sessions: &[claudex::index::IndexedSession]) -> u64 {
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

    pub(crate) fn with_claudex_env<R>(
        state_dir: Option<&Path>,
        copilot_dir: Option<&Path>,
        body: impl FnOnce() -> R,
    ) -> R {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
        let apply = |key: &str, value: Option<&Path>| match value {
            Some(dir) => unsafe { std::env::set_var(key, dir) },
            None => unsafe { std::env::remove_var(key) },
        };
        apply("CLAUDEX_DIR", state_dir);
        apply("CLAUDEX_COPILOT_DIR", copilot_dir);
        struct ResetOnDrop;
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                unsafe {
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
                "\"cacheReadTokens\":0,\"cacheWriteTokens\":0}},\"requests\":{{\"count\":2}}}}}}}}}}\n",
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

    use super::test_support::{with_claudex_env, write_copilot_fixture};
    use super::*;

    #[test]
    fn maps_all_local_harnesses_to_claudex_kinds() {
        assert_eq!(
            claudex_kinds(ProviderKind::ClaudeCode),
            Some(vec![Provider::Claude])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::Codex),
            Some(vec![Provider::Codex])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::Copilot),
            Some(vec![Provider::Copilot, Provider::CopilotVscode])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::GeminiCli),
            Some(vec![Provider::Gemini])
        );
        assert_eq!(claudex_kinds(ProviderKind::Pi), Some(vec![Provider::Pi]));
        assert_eq!(claudex_kinds(ProviderKind::Omp), Some(vec![Provider::Omp]));
        assert_eq!(
            claudex_kinds(ProviderKind::OpenCode),
            Some(vec![Provider::OpenCode])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::Cline),
            Some(vec![Provider::Cline])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::RooCode),
            Some(vec![Provider::Roo])
        );
        assert_eq!(
            claudex_kinds(ProviderKind::OpenClaw),
            Some(vec![Provider::OpenClaw])
        );
        assert_eq!(claudex_kinds(ProviderKind::Aws), None);
        assert_eq!(claudex_kinds(ProviderKind::Antigravity), None);
    }

    #[test]
    fn collects_copilot_usage_from_hermetic_fixture() {
        let state = tempdir().unwrap();
        let copilot_home = tempdir().unwrap();
        write_copilot_fixture(copilot_home.path(), "11111111-aaaa", Utc::now(), 7);

        let report = with_claudex_env(None, Some(copilot_home.path()), || {
            collect_blocking(
                Some(state.path().to_path_buf()),
                vec![Provider::Copilot],
                &[ProviderKind::Copilot, ProviderKind::OpenRouter],
            )
        });

        assert!(report.available, "report: {:?}", report.message);
        assert_eq!(report.providers.len(), 1);
        assert_eq!(report.total_today_sessions, 1);
    }
}
