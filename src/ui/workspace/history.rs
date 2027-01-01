//! Daily totals by local latest activity date (`COALESCE(last_timestamp, first_timestamp)`),
//! matching Scriber 0.25's `since_ms`/`until_ms` windowing across projects, models, tools,
//! and sessions, with Schema v14/v15 materialized rollup fast paths and v13/pre-v13 fallbacks.
use super::*;
use chrono::{Days, NaiveDate};
use models::ProviderKind;
use rusqlite::{Connection, OpenFlags, params};
use std::collections::BTreeMap;

#[derive(Default, Clone, Copy, Debug)]
pub struct Usage {
    pub cost_usd: f64,
    pub sessions: i64,
    // Input, output, cache reads, cache writes.
    pub tokens: [i64; 4],
    pub coverage: scriber::types::CacheWriteCoverage,
}
impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.cost_usd += other.cost_usd;
        self.sessions += other.sessions;
        self.coverage.add(other.coverage);
        for (total, n) in self.tokens.iter_mut().zip(other.tokens) {
            *total += n;
        }
    }
}

#[derive(Default)]
pub struct Series {
    pub daily: Vec<Usage>,
    pub undated: Usage,
    // Consecutive appearances of one logical session on different days.
    repeats: Vec<(Span, i64)>,
}
pub struct Provider {
    pub provider: Option<ProviderKind>,
    pub display_name: String,
    pub ids: Vec<String>,
    pub series: Series,
}
pub struct HostSeries {
    /// Raw SQLite `sessions.host` value (`""` for local, canonical label for remote).
    pub raw_host: String,
    /// User-facing host label (`local_host` for `""`, or remote label).
    pub display_name: String,
    pub is_local: bool,
    pub series: Series,
}
pub struct History {
    pub first: NaiveDate,
    pub local_host: String,
    /// Raw host filter (`None` = all hosts, `Some("")` = local, `Some("hal9000")` = remote)
    /// that produced `providers` and `combined`.
    pub host_filter: Option<String>,
    pub hosts: Vec<HostSeries>,
    /// Unfiltered deduplicated total across all hosts (keeps the "All hosts" row
    /// session count consistent with the unfiltered chart even when filtered).
    pub all_hosts: Series,
    pub providers: Vec<Provider>,
    pub combined: Series,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Period {
    #[default]
    Week,
    Fortnight,
    All,
    Custom(NaiveDate, NaiveDate),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize, // Inclusive
}
impl Span {
    pub fn len(self) -> usize {
        self.end - self.start + 1
    }
    pub fn slice<T>(self, days: &[T]) -> &[T] {
        &days[self.start..=self.end]
    }
}

impl History {
    pub fn date(&self, i: usize) -> NaiveDate {
        self.first + Days::new(i as u64)
    }
    pub fn series(&self, index: Option<usize>) -> &Series {
        index
            .and_then(|i| self.providers.get(i))
            .map_or(&self.combined, |p| &p.series)
    }
    pub fn span(&self, period: Period) -> Span {
        let end = self.combined.daily.len() - 1;
        let offset = |d: NaiveDate| (d - self.first).num_days().clamp(0, end as i64) as usize;
        let start = match period {
            Period::Week => end.saturating_sub(6),
            Period::Fortnight => end.saturating_sub(13),
            Period::All => 0,
            Period::Custom(a, b) => {
                return Span {
                    start: offset(a.min(b)),
                    end: offset(a.max(b)),
                };
            }
        };
        Span { start, end }
    }
    pub fn total(&self, period: Period, series: &Series) -> Usage {
        let mut total = if period == Period::All {
            series.undated
        } else {
            Usage::default()
        };
        let span = self.span(period);
        for u in span.slice(&series.daily) {
            total += *u;
        }
        // If a parent and a child both fall in this window, count them once.
        for (pair, n) in &series.repeats {
            if pair.start >= span.start && pair.end <= span.end {
                total.sessions -= n;
            }
        }
        total
    }
    pub fn caption(&self, period: Period) -> String {
        if period == Period::All {
            return "All time".into();
        }
        let span = self.span(period);
        dates(self.date(span.start), self.date(span.end))
    }
}
pub fn dates(a: NaiveDate, b: NaiveDate) -> String {
    use chrono::Datelike;
    if a == b {
        a.format("%b %-d, %Y").to_string()
    } else if a.year() != b.year() {
        format!("{} – {}", a.format("%b %-d, %Y"), b.format("%b %-d, %Y"))
    } else if a.month() == b.month() {
        format!("{}–{}", a.format("%b %-d"), b.format("%-d, %Y"))
    } else {
        format!("{} – {}", a.format("%b %-d"), b.format("%b %-d, %Y"))
    }
}

fn provider_id(id: &str) -> &str {
    match id {
        "claude" => "claude-code",
        "gemini" => "gemini-cli",
        "roo" => "roo-code",
        "copilot-vscode" => "copilot",
        other => other,
    }
}

// Schema v14 fast paths: read materialized per-session token/cost/coverage
// rollups, `is_usage_primary`, and `logical_session_key` directly from
// `sessions` with zero `token_usage` scan and zero `ROW_NUMBER()` ranking.
const DAILY_V14_WITH_HOST: &str = r#"
WITH scoped AS (
    SELECT s.provider, s.project_name, s.logical_session_key,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?1
           THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day,
           s.is_usage_primary,
           s.total_cost_usd, s.total_input_tokens, s.total_output_tokens,
           s.total_cache_read_tokens, s.total_cache_creation_tokens,
           s.cw_reported, s.cw_unreported, s.cw_unknown
    FROM sessions s
    WHERE s.superseded_by IS NULL AND (?2 IS NULL OR s.host = ?2)
), appearances AS (
    SELECT provider, day,
           SUM(CASE WHEN is_usage_primary = 1 THEN total_cost_usd ELSE 0.0 END) cost,
           SUM(total_input_tokens) FILTER (WHERE is_usage_primary = 1) inp,
           SUM(total_output_tokens) FILTER (WHERE is_usage_primary = 1) outp,
           SUM(total_cache_read_tokens) FILTER (WHERE is_usage_primary = 1) reads,
           SUM(total_cache_creation_tokens) FILTER (WHERE is_usage_primary = 1) writes,
           SUM(cw_reported) FILTER (WHERE is_usage_primary = 1) reported,
           SUM(cw_unreported) FILTER (WHERE is_usage_primary = 1) unreported,
           SUM(cw_unknown) FILTER (WHERE is_usage_primary = 1) unknown_rows,
           LAG(day) OVER (PARTITION BY project_name, logical_session_key ORDER BY day NULLS LAST) prior
    FROM scoped GROUP BY provider, project_name, logical_session_key, day
)
SELECT provider, day, COUNT(*), SUM(cost), prior, COALESCE(SUM(inp), 0), COALESCE(SUM(outp), 0),
       COALESCE(SUM(reads), 0), COALESCE(SUM(writes), 0),
       SUM(reported), SUM(unreported), SUM(unknown_rows)
FROM appearances GROUP BY provider, day, prior
"#;

const DAILY_V14_BY_HOST: &str = r#"
WITH scoped AS (
    SELECT s.host, s.provider, s.project_name, s.logical_session_key,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?1
           THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day,
           s.is_usage_primary,
           s.total_cost_usd, s.total_input_tokens, s.total_output_tokens,
           s.total_cache_read_tokens, s.total_cache_creation_tokens,
           s.cw_reported, s.cw_unreported, s.cw_unknown
    FROM sessions s
    WHERE s.superseded_by IS NULL
), appearances AS (
    SELECT host, day,
           SUM(CASE WHEN is_usage_primary = 1 THEN total_cost_usd ELSE 0.0 END) cost,
           SUM(total_input_tokens) FILTER (WHERE is_usage_primary = 1) inp,
           SUM(total_output_tokens) FILTER (WHERE is_usage_primary = 1) outp,
           SUM(total_cache_read_tokens) FILTER (WHERE is_usage_primary = 1) reads,
           SUM(total_cache_creation_tokens) FILTER (WHERE is_usage_primary = 1) writes,
           SUM(cw_reported) FILTER (WHERE is_usage_primary = 1) reported,
           SUM(cw_unreported) FILTER (WHERE is_usage_primary = 1) unreported,
           SUM(cw_unknown) FILTER (WHERE is_usage_primary = 1) unknown_rows,
           LAG(day) OVER (PARTITION BY host, project_name, logical_session_key ORDER BY day NULLS LAST) prior
    FROM scoped GROUP BY host, provider, project_name, logical_session_key, day
)
SELECT host, day, COUNT(*), SUM(cost), prior, COALESCE(SUM(inp), 0), COALESCE(SUM(outp), 0),
       COALESCE(SUM(reads), 0), COALESCE(SUM(writes), 0),
       SUM(reported), SUM(unreported), SUM(unknown_rows)
FROM appearances GROUP BY host, day, prior
"#;

// Legacy v13 fallback: rank Codex rollout copies across all hosts before
// filtering by host or day so duplicated rollouts never double-count. Filter by
// host BEFORE `LAG(day)` so cross-day repeat subtraction stays scoped to the
// selected host. Only date, provider, count and sum leave SQLite.
const DAILY_WITH_HOST: &str = r#"
WITH usage AS (
    SELECT session_id, SUM(cost_usd) cost, SUM(input_tokens) inp, SUM(output_tokens) outp,
           SUM(cache_read_tokens) reads, SUM(cache_creation_tokens) writes,
           SUM(cache_write_reported) reported, SUM(cache_write_unreported) unreported,
           COUNT(*) - COUNT(cache_write_reported) unknown_rows,
           SUM(input_tokens+output_tokens+cache_creation_tokens+cache_read_tokens) tokens
    FROM token_usage GROUP BY session_id
), ranked AS (
    SELECT s.host, s.provider, s.project_name,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?1
           THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day,
           COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END,
                    s.session_id,s.file_path) logical_id,
           COALESCE(u.cost,0) cost, u.inp,u.outp,u.reads,u.writes,u.reported,u.unreported,u.unknown_rows,
           CASE WHEN s.provider='codex' THEN ROW_NUMBER() OVER (
               PARTITION BY s.provider,s.project_name,COALESCE(s.source_key,s.session_id,s.file_path)
               ORDER BY COALESCE(u.tokens,0) DESC, COALESCE(s.last_timestamp,s.first_timestamp,0) DESC,s.id DESC
           ) ELSE 1 END AS rank
    FROM sessions s LEFT JOIN usage u ON u.session_id=s.id WHERE s.superseded_by IS NULL
), scoped AS (
    SELECT * FROM ranked WHERE (?2 IS NULL OR host = ?2)
), appearances AS (
    SELECT provider,day,SUM(CASE WHEN rank=1 THEN cost ELSE 0 END) cost,
           SUM(inp) FILTER (WHERE rank=1) inp, SUM(outp) FILTER (WHERE rank=1) outp,
           SUM(reads) FILTER (WHERE rank=1) reads, SUM(writes) FILTER (WHERE rank=1) writes,
           SUM(reported) FILTER (WHERE rank=1) reported,
           SUM(unreported) FILTER (WHERE rank=1) unreported,
           SUM(unknown_rows) FILTER (WHERE rank=1) unknown_rows,
           LAG(day) OVER (PARTITION BY provider,project_name,logical_id ORDER BY day NULLS LAST) prior
    FROM scoped GROUP BY provider,project_name,logical_id,day
)
SELECT provider,day,COUNT(*),SUM(cost),prior,COALESCE(SUM(inp),0),COALESCE(SUM(outp),0),
       COALESCE(SUM(reads),0),COALESCE(SUM(writes),0),
       SUM(reported),SUM(unreported),SUM(unknown_rows)
FROM appearances GROUP BY provider,day,prior
"#;

const DAILY_NO_HOST: &str = r#"
WITH usage AS (
    SELECT session_id, SUM(cost_usd) cost, SUM(input_tokens) inp, SUM(output_tokens) outp,
           SUM(cache_read_tokens) reads, SUM(cache_creation_tokens) writes,
           SUM(cache_write_reported) reported, SUM(cache_write_unreported) unreported,
           COUNT(*) - COUNT(cache_write_reported) unknown_rows,
           SUM(input_tokens+output_tokens+cache_creation_tokens+cache_read_tokens) tokens
    FROM token_usage GROUP BY session_id
), ranked AS (
    SELECT s.provider, s.project_name,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?1
           THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day,
           COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END,
                    s.session_id,s.file_path) logical_id,
           COALESCE(u.cost,0) cost, u.inp,u.outp,u.reads,u.writes,u.reported,u.unreported,u.unknown_rows,
           CASE WHEN s.provider='codex' THEN ROW_NUMBER() OVER (
               PARTITION BY s.provider,s.project_name,COALESCE(s.source_key,s.session_id,s.file_path)
               ORDER BY COALESCE(u.tokens,0) DESC, COALESCE(s.last_timestamp,s.first_timestamp,0) DESC,s.id DESC
           ) ELSE 1 END AS rank
    FROM sessions s LEFT JOIN usage u ON u.session_id=s.id WHERE s.superseded_by IS NULL
), appearances AS (
    SELECT provider,day,SUM(CASE WHEN rank=1 THEN cost ELSE 0 END) cost,
           SUM(inp) FILTER (WHERE rank=1) inp, SUM(outp) FILTER (WHERE rank=1) outp,
           SUM(reads) FILTER (WHERE rank=1) reads, SUM(writes) FILTER (WHERE rank=1) writes,
           SUM(reported) FILTER (WHERE rank=1) reported,
           SUM(unreported) FILTER (WHERE rank=1) unreported,
           SUM(unknown_rows) FILTER (WHERE rank=1) unknown_rows,
           LAG(day) OVER (PARTITION BY provider,project_name,logical_id ORDER BY day NULLS LAST) prior
    FROM ranked GROUP BY provider,project_name,logical_id,day
)
SELECT provider,day,COUNT(*),SUM(cost),prior,COALESCE(SUM(inp),0),COALESCE(SUM(outp),0),
       COALESCE(SUM(reads),0),COALESCE(SUM(writes),0),
       SUM(reported),SUM(unreported),SUM(unknown_rows)
FROM appearances GROUP BY provider,day,prior
"#;

// Separate host-partitioned pass for `History.hosts` so sessions observed on
// two hosts never double-count inside a single host's series or `LAG(day)`.
const DAILY_BY_HOST: &str = r#"
WITH usage AS (
    SELECT session_id, SUM(cost_usd) cost, SUM(input_tokens) inp, SUM(output_tokens) outp,
           SUM(cache_read_tokens) reads, SUM(cache_creation_tokens) writes,
           SUM(cache_write_reported) reported, SUM(cache_write_unreported) unreported,
           COUNT(*) - COUNT(cache_write_reported) unknown_rows,
           SUM(input_tokens+output_tokens+cache_creation_tokens+cache_read_tokens) tokens
    FROM token_usage GROUP BY session_id
), ranked AS (
    SELECT s.host, s.provider, s.project_name,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?1
           THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day,
           COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END,
                    s.session_id,s.file_path) logical_id,
           COALESCE(u.cost,0) cost, u.inp,u.outp,u.reads,u.writes,u.reported,u.unreported,u.unknown_rows,
           CASE WHEN s.provider='codex' THEN ROW_NUMBER() OVER (
               PARTITION BY s.provider,s.project_name,COALESCE(s.source_key,s.session_id,s.file_path)
               ORDER BY COALESCE(u.tokens,0) DESC, COALESCE(s.last_timestamp,s.first_timestamp,0) DESC,s.id DESC
           ) ELSE 1 END AS rank
    FROM sessions s LEFT JOIN usage u ON u.session_id=s.id WHERE s.superseded_by IS NULL
), appearances AS (
    SELECT host,day,SUM(CASE WHEN rank=1 THEN cost ELSE 0 END) cost,
           SUM(inp) FILTER (WHERE rank=1) inp, SUM(outp) FILTER (WHERE rank=1) outp,
           SUM(reads) FILTER (WHERE rank=1) reads, SUM(writes) FILTER (WHERE rank=1) writes,
           SUM(reported) FILTER (WHERE rank=1) reported,
           SUM(unreported) FILTER (WHERE rank=1) unreported,
           SUM(unknown_rows) FILTER (WHERE rank=1) unknown_rows,
           LAG(day) OVER (PARTITION BY host,provider,project_name,logical_id ORDER BY day NULLS LAST) prior
    FROM ranked GROUP BY host,provider,project_name,logical_id,day
)
SELECT host,day,COUNT(*),SUM(cost),prior,COALESCE(SUM(inp),0),COALESCE(SUM(outp),0),
       COALESCE(SUM(reads),0),COALESCE(SUM(writes),0),
       SUM(reported),SUM(unreported),SUM(unknown_rows)
FROM appearances GROUP BY host,day,prior
"#;

pub(super) fn has_host_column(db: &Connection) -> bool {
    let Ok(mut stmt) = db.prepare("PRAGMA table_info(sessions)") else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return false;
    };
    rows.flatten().any(|col| col == "host")
}

/// True when the Scriber index is at Schema v14+ with materialized per-session
/// token/cost/coverage rollups, `is_usage_primary`, and `logical_session_key`.
pub(super) fn has_v14_rollups(db: &Connection) -> bool {
    let schema_ver: i64 = db
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    if schema_ver < 14 {
        return false;
    }
    let Ok(mut stmt) = db.prepare("PRAGMA table_info(sessions)") else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) else {
        return false;
    };
    let cols: std::collections::HashSet<String> = rows.flatten().collect();
    [
        "host",
        "is_usage_primary",
        "logical_session_key",
        "total_cost_usd",
        "total_input_tokens",
        "total_output_tokens",
        "total_cache_creation_tokens",
        "total_cache_read_tokens",
        "cw_reported",
        "cw_unreported",
        "cw_unknown",
    ]
    .iter()
    .all(|col| cols.contains(*col))
}

// Scriber counts known samples, but unknown coverage is counted per legacy row.
// A tokenless session adds neither missing samples nor legacy rows.
pub(super) fn read_coverage(
    row: &rusqlite::Row<'_>,
    start: usize,
) -> rusqlite::Result<scriber::types::CacheWriteCoverage> {
    let count = |i| row.get::<_, Option<i64>>(i).map(Option::unwrap_or_default);
    Ok(scriber::types::CacheWriteCoverage {
        reported: count(start)?,
        unreported: count(start + 1)?,
        unknown: count(start + 2)?,
    })
}

pub fn load(host_filter: Option<&str>) -> anyhow::Result<History> {
    // Read the last committed snapshot without creating directories or migrating
    // legacy state, even while Scriber is updating it.
    let dir = crate::insights::scriber_dir_readonly()
        .ok_or_else(|| anyhow::anyhow!("Missing Scriber directory"))?;
    let db = Connection::open_with_flags(dir.join("index.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // A short-lived aggregate: do not keep a large page cache or mapping around.
    let _ = db.pragma_update(None, "cache_size", -512);
    let _ = db.pragma_update(None, "mmap_size", 0);
    let local_host = crate::insights::local_host_readonly();
    aggregate(&db, Local::now().date_naive(), host_filter, &local_host)
}

type DailyRow = (String, Option<NaiveDate>, Usage, Option<NaiveDate>);

fn collect_rows(
    rows: impl Iterator<Item = rusqlite::Result<(String, Option<String>, Usage, Option<String>)>>,
    first: &mut NaiveDate,
) -> anyhow::Result<Vec<DailyRow>> {
    let mut values = Vec::new();
    for row in rows {
        let (key, day, usage, prior) = row?;
        let date = day.map(|s| s.parse::<NaiveDate>()).transpose()?;
        let prior = prior.map(|s| s.parse::<NaiveDate>()).transpose()?;
        if let Some(d) = date {
            *first = (*first).min(d);
        }
        values.push((key, date, usage, prior));
    }
    Ok(values)
}

fn push_series(
    s: &mut Series,
    first: NaiveDate,
    date: Option<NaiveDate>,
    usage: Usage,
    prior: Option<NaiveDate>,
) {
    if let Some(d) = date {
        let end = (d - first).num_days() as usize;
        s.daily[end] += usage;
        if let Some(prev) = prior {
            s.repeats.push((
                Span {
                    start: (prev - first).num_days() as usize,
                    end,
                },
                usage.sessions,
            ));
        }
    } else {
        s.undated += Usage {
            sessions: if prior.is_none() { usage.sessions } else { 0 },
            ..usage
        };
    }
}

fn aggregate(
    db: &Connection,
    today: NaiveDate,
    host_filter: Option<&str>,
    local_host: &str,
) -> anyhow::Result<History> {
    let has_v14 = has_v14_rollups(db);
    let has_host = has_v14 || has_host_column(db);
    let today_str = today.to_string();
    let mut first = today - Days::new(13);

    let parse_row = |row: &rusqlite::Row<'_>| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            Usage {
                sessions: row.get(2)?,
                cost_usd: row.get(3)?,
                tokens: [row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?],
                coverage: read_coverage(row, 9)?,
            },
            row.get::<_, Option<String>>(4)?,
        ))
    };

    let daily_with_host_sql = if has_v14 {
        DAILY_V14_WITH_HOST
    } else {
        DAILY_WITH_HOST
    };
    let daily_by_host_sql = if has_v14 {
        DAILY_V14_BY_HOST
    } else {
        DAILY_BY_HOST
    };

    let host_values = if has_host {
        let mut stmt = db.prepare(daily_by_host_sql)?;
        let rows = stmt.query_map([&today_str], parse_row)?;
        collect_rows(rows, &mut first)?
    } else {
        Vec::new()
    };

    let provider_values = if has_host {
        let mut stmt = db.prepare(daily_with_host_sql)?;
        let rows = stmt.query_map(params![&today_str, host_filter], parse_row)?;
        collect_rows(rows, &mut first)?
    } else if host_filter.is_some_and(|h| !h.is_empty()) {
        Vec::new()
    } else {
        let mut stmt = db.prepare(DAILY_NO_HOST)?;
        let rows = stmt.query_map([&today_str], parse_row)?;
        collect_rows(rows, &mut first)?
    };

    let all_host_values = if has_host && host_filter.is_some() {
        let mut stmt = db.prepare(daily_with_host_sql)?;
        let rows = stmt.query_map(params![&today_str, Option::<&str>::None], parse_row)?;
        Some(collect_rows(rows, &mut first)?)
    } else {
        None
    };

    let n = (today - first).num_days() as usize + 1;
    let empty = || Series {
        daily: vec![Usage::default(); n],
        ..Default::default()
    };
    let mut combined = empty();
    let mut map = BTreeMap::new();
    for (id, date, usage, prior) in provider_values {
        let key = provider_id(&id).to_owned();
        let source = map.entry(key.clone()).or_insert_with(|| {
            let provider = ProviderKind::ALL
                .iter()
                .copied()
                .find(|p| p.as_str() == key);
            let name = provider.map_or_else(
                || match key.as_str() {
                    "kilo" => "Kilo Code".to_owned(),
                    "droid" => "Factory Droid".to_owned(),
                    "vibe" => "Mistral Vibe".to_owned(),
                    "openhands" => "OpenHands".to_owned(),
                    "qwen" => "Qwen Code".to_owned(),
                    "continue" => "Continue".to_owned(),
                    "aider" => "Aider".to_owned(),
                    _ => {
                        let mut s = key.clone();
                        if let Some(initial) = s.get_mut(..1) {
                            initial.make_ascii_uppercase();
                        }
                        s
                    }
                },
                |p| p.display_name().to_string(),
            );
            Provider {
                provider,
                display_name: name,
                ids: Vec::new(),
                series: empty(),
            }
        });
        if !source.ids.contains(&id) {
            source.ids.push(id);
        }
        push_series(&mut source.series, first, date, usage, prior);
        push_series(&mut combined, first, date, usage, prior);
    }

    let hosts = if has_host {
        let mut host_map: BTreeMap<String, HostSeries> = BTreeMap::new();
        for (raw_host, date, usage, prior) in host_values {
            let is_local = raw_host.is_empty();
            let entry = host_map
                .entry(raw_host.clone())
                .or_insert_with(|| HostSeries {
                    display_name: if is_local {
                        local_host.to_string()
                    } else {
                        raw_host.clone()
                    },
                    raw_host,
                    is_local,
                    series: empty(),
                });
            push_series(&mut entry.series, first, date, usage, prior);
        }
        host_map.into_values().collect()
    } else if !map.is_empty() {
        vec![HostSeries {
            raw_host: String::new(),
            display_name: local_host.to_string(),
            is_local: true,
            series: Series {
                daily: combined.daily.clone(),
                undated: combined.undated,
                repeats: combined.repeats.clone(),
            },
        }]
    } else {
        Vec::new()
    };

    let all_hosts = if let Some(unfiltered_rows) = all_host_values {
        let mut s = empty();
        for (_, date, usage, prior) in unfiltered_rows {
            push_series(&mut s, first, date, usage, prior);
        }
        s
    } else {
        Series {
            daily: combined.daily.clone(),
            undated: combined.undated,
            repeats: combined.repeats.clone(),
        }
    };

    Ok(History {
        first,
        local_host: local_host.to_string(),
        host_filter: host_filter.map(str::to_string),
        hosts,
        all_hosts,
        providers: map.into_values().collect(),
        combined,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_windows_count_unique_sessions_and_rank_copies() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("
        CREATE TABLE sessions(id INTEGER,provider,project_name,session_id,parent_session_id,source_key,file_path,first_timestamp,last_timestamp,superseded_by);
        CREATE TABLE token_usage(session_id,cost_usd,input_tokens,output_tokens,cache_creation_tokens,cache_read_tokens,cache_write_reported,cache_write_unreported);
        ").unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        for (i, provider, project, id, parent, source, age, cost) in [
            (1, "claude", "p", "a", None, None, Some(20), 10),
            (2, "claude", "p", "b", Some("a"), None, Some(8), 2),
            (3, "claude", "p", "c", Some("a"), None, Some(0), 3),
            (4, "claude", "q", "a", None, None, Some(0), 5),
            (5, "codex", "p", "d", None, Some("copy"), Some(0), 1),
            (6, "codex", "p", "d", None, Some("copy"), Some(0), 4),
            (7, "goose", "p", "e", None, None, None, 8),
        ] {
            let ts = age.map(|days| {
                (today - Days::new(days))
                    .and_hms_opt(12, 0, 0)
                    .unwrap()
                    .and_local_timezone(Local)
                    .unwrap()
                    .timestamp_millis()
            });
            db.execute(
                "INSERT INTO sessions VALUES(?,?,?,?,?,?,NULL,?,?,NULL)",
                rusqlite::params![i, provider, project, id, parent, source, ts, ts],
            )
            .unwrap();
            db.execute(
                "INSERT INTO token_usage VALUES(?,?,?,0,0,0,1,0)",
                [i, cost, cost],
            )
            .unwrap();
        }
        db.execute_batch("UPDATE token_usage SET cache_write_reported = NULL,cache_write_unreported = NULL WHERE session_id=7;
                          UPDATE token_usage SET cache_write_reported = 0,cache_write_unreported = 1 WHERE session_id=3;").unwrap();
        let h = aggregate(&db, today, None, "halcyon").unwrap();
        use scriber::types::CacheWriteCoverage;
        assert_eq!(h.hosts.len(), 1);
        assert_eq!(h.hosts[0].display_name, "halcyon");
        assert!(h.hosts[0].is_local);
        assert_eq!(
            h.total(Period::Week, &h.combined).coverage,
            CacheWriteCoverage {
                reported: 2,
                unreported: 1,
                unknown: 0
            }
        );
        assert_eq!(
            h.total(Period::All, &h.combined).coverage,
            CacheWriteCoverage {
                reported: 4,
                unreported: 1,
                unknown: 1
            }
        );
        let sum = |p| {
            let u = h.total(p, &h.combined);
            (u.sessions, u.cost_usd)
        };
        assert_eq!(sum(Period::Week), (3, 12.));
        assert_eq!(sum(Period::Fortnight), (3, 14.));
        assert_eq!(sum(Period::All), (4, 32.));
        assert_eq!(sum(Period::Custom(today, today - Days::new(20))), (3, 24.));
        assert_eq!(h.total(Period::Week, &h.combined).tokens, [12, 0, 0, 0]);
        assert_eq!(h.total(Period::All, &h.combined).tokens, [32, 0, 0, 0]);
        assert_eq!(h.providers.len(), 3);
    }

    #[test]
    fn multihost_history_isolates_repeats_and_ranks_codex_across_hosts() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("
        CREATE TABLE sessions(id INTEGER,host TEXT NOT NULL DEFAULT '',provider,project_name,session_id,parent_session_id,source_key,file_path,first_timestamp,last_timestamp,superseded_by);
        CREATE TABLE token_usage(session_id,cost_usd,input_tokens,output_tokens,cache_creation_tokens,cache_read_tokens,cache_write_reported,cache_write_unreported);
        ").unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 30).unwrap();
        let ts = |age: u64| {
            (today - Days::new(age))
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(Local)
                .unwrap()
                .timestamp_millis()
        };
        for (i, host, provider, project, sid, parent, source, age, cost) in [
            (1, "", "claude", "p", "s1", None, None, 2, 10),
            (2, "", "claude", "p", "s2", Some("s1"), None, 0, 5),
            (3, "hal9000", "claude", "p", "s3", Some("s1"), None, 1, 7),
            (
                4,
                "hal9000",
                "codex",
                "p",
                "cx1",
                None,
                Some("roll1"),
                0,
                20,
            ),
            (5, "", "codex", "p", "cx1", None, Some("roll1"), 0, 3),
        ] {
            db.execute(
                "INSERT INTO sessions VALUES(?,?,?,?,?,?,?,NULL,?,?,NULL)",
                rusqlite::params![
                    i,
                    host,
                    provider,
                    project,
                    sid,
                    parent,
                    source,
                    ts(age),
                    ts(age)
                ],
            )
            .unwrap();
            db.execute(
                "INSERT INTO token_usage VALUES(?,?,?,0,0,0,1,0)",
                [i, cost, cost],
            )
            .unwrap();
        }
        let all = aggregate(&db, today, None, "halcyon").unwrap();
        assert_eq!(all.hosts.len(), 2);
        assert_eq!(all.total(Period::Week, &all.combined).cost_usd, 42.);

        let remote = aggregate(&db, today, Some("hal9000"), "halcyon").unwrap();
        assert_eq!(remote.host_filter.as_deref(), Some("hal9000"));
        assert_eq!(remote.total(Period::Week, &remote.combined).cost_usd, 27.);
        assert_eq!(remote.total(Period::Week, &remote.combined).sessions, 2);

        let local = aggregate(&db, today, Some(""), "halcyon").unwrap();
        assert_eq!(local.total(Period::Week, &local.combined).cost_usd, 15.);
    }

    #[test]
    fn v14_rollups_match_legacy_aggregation_across_hosts_and_new_harnesses() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("index.db");
        let mut store = scriber::index::IndexStore::open_at(&db_path).unwrap();
        let db = Connection::open(&db_path).unwrap();
        assert!(has_v14_rollups(&db));

        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let ts = |age: u64| {
            (today - Days::new(age))
                .and_hms_opt(12, 0, 0)
                .unwrap()
                .and_local_timezone(Local)
                .unwrap()
                .timestamp_millis()
        };
        // Includes: child session, multi-host, winning/losing Codex copies, new harnesses
        // (qwen/continue/aider), a multi-day session crossing the 7-day window edge
        // (first_ts 10d ago, last_ts today), a superseded row, an undated row with unknown
        // cache-write coverage, and a tokenless row.
        for (id, host, provider, project, sid, parent, source, first_age, last_age, sup) in [
            (1, "", "qwen", "p", "q1", None, None, Some(2), Some(2), None),
            (
                2,
                "",
                "qwen",
                "p",
                "q2",
                Some("q1"),
                None,
                Some(0),
                Some(0),
                None,
            ),
            (
                3,
                "hal9000",
                "continue",
                "p",
                "c1",
                None,
                None,
                Some(1),
                Some(1),
                None,
            ),
            (
                4,
                "hal9000",
                "codex",
                "p",
                "cx1",
                None,
                Some("roll1"),
                Some(0),
                Some(0),
                None,
            ),
            (
                5,
                "",
                "codex",
                "p",
                "cx1",
                None,
                Some("roll1"),
                Some(0),
                Some(0),
                None,
            ),
            (
                6,
                "",
                "aider",
                "p",
                "a1",
                None,
                None,
                Some(10),
                Some(0),
                None,
            ),
            (
                7,
                "",
                "aider",
                "p",
                "a-sup",
                None,
                None,
                Some(0),
                Some(0),
                Some(6),
            ),
            (
                8,
                "",
                "goose",
                "p",
                "g-undated",
                None,
                None,
                None,
                None,
                None,
            ),
            (
                9,
                "",
                "goose",
                "p",
                "g-empty",
                None,
                None,
                Some(1),
                Some(1),
                None,
            ),
        ] {
            db.execute(
                "INSERT INTO sessions(id,host,provider,project_name,session_id,parent_session_id,
                    source_key,file_path,first_timestamp,last_timestamp,superseded_by,file_size,file_mtime,indexed_at)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,0,0,0)",
                rusqlite::params![
                    id,
                    host,
                    provider,
                    project,
                    sid,
                    parent,
                    source,
                    format!("fake-{id}"),
                    first_age.map(&ts),
                    last_age.map(&ts),
                    sup,
                ],
            )
            .unwrap();
        }
        for (id, cost, inp, rep, unrep) in [
            (1, 10.0, 100, Some(1), Some(0)),
            (2, 5.0, 100, Some(0), Some(1)),
            (3, 7.5, 100, Some(1), Some(0)),
            (4, 20.0, 400, Some(1), Some(0)),
            (5, 3.0, 100, Some(1), Some(0)),
            (6, 4.0, 100, Some(1), Some(0)),
            (7, 99.0, 500, Some(1), Some(0)),
            (8, 8.0, 100, None, None),
        ] {
            db.execute(
                "INSERT INTO token_usage(session_id,model,cost_usd,input_tokens,output_tokens,
                    cache_creation_tokens,cache_read_tokens,cache_write_reported,cache_write_unreported)
                 VALUES (?1,'m1',?2,?3,20,10,5,?4,?5)",
                rusqlite::params![id, cost, inp, rep, unrep],
            )
            .unwrap();
        }
        store.repair_rollups().unwrap();

        let v14 = aggregate(&db, today, None, "halcyon").unwrap();
        assert_eq!(v14.hosts.len(), 2);
        assert!(v14.providers.iter().any(|p| p.display_name == "Qwen Code"));
        assert!(v14.providers.iter().any(|p| p.display_name == "Continue"));
        assert!(v14.providers.iter().any(|p| p.display_name == "Aider"));

        // Verify the 7-day chart matches Scriber's query_cost_summary on the exact same window
        // (including row 6 whose first_timestamp was 10d ago but last_timestamp is today).
        let week_start = (today - Days::new(6))
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .timestamp_millis();
        let week_end = today
            .and_hms_milli_opt(23, 59, 59, 999)
            .unwrap()
            .and_local_timezone(Local)
            .latest()
            .unwrap()
            .timestamp_millis();
        let week_filter = scriber::filter::ResolvedFilter {
            since_ms: Some(week_start),
            until_ms: Some(week_end),
            ..Default::default()
        };
        let scriber_week = store.query_cost_summary(None, &week_filter).unwrap();
        let chart_week = v14.total(Period::Week, &v14.combined);
        assert!((chart_week.cost_usd - scriber_week.cost_usd).abs() < 1e-9);
        assert_eq!(chart_week.sessions, scriber_week.session_count);
        assert_eq!(chart_week.coverage, scriber_week.cache_write_coverage);

        // Assert exact parity between Schema v14 fast path and legacy v13 path across
        // combined, per-day, per-provider, and per-host series for every host filter.
        let assert_series_eq = |a: &Series, b: &Series| {
            assert_eq!(a.daily.len(), b.daily.len());
            for (da, db) in a.daily.iter().zip(&b.daily) {
                assert_eq!(da.sessions, db.sessions);
                assert!((da.cost_usd - db.cost_usd).abs() < 1e-9);
                assert_eq!(da.tokens, db.tokens);
                assert_eq!(da.coverage, db.coverage);
            }
            assert_eq!(a.undated.sessions, b.undated.sessions);
            assert!((a.undated.cost_usd - b.undated.cost_usd).abs() < 1e-9);
            assert_eq!(a.undated.coverage, b.undated.coverage);
        };

        for filter in [None, Some(""), Some("hal9000")] {
            db.execute(
                "UPDATE meta SET value = '15' WHERE key = 'schema_version'",
                [],
            )
            .unwrap();
            assert!(has_v14_rollups(&db));
            db.execute(
                "UPDATE meta SET value = '14' WHERE key = 'schema_version'",
                [],
            )
            .unwrap();
            assert!(has_v14_rollups(&db));
            let fast = aggregate(&db, today, filter, "halcyon").unwrap();
            db.execute(
                "UPDATE meta SET value = '13' WHERE key = 'schema_version'",
                [],
            )
            .unwrap();
            assert!(!has_v14_rollups(&db));
            let legacy = aggregate(&db, today, filter, "halcyon").unwrap();

            assert_eq!(fast.first, legacy.first);
            assert_series_eq(&fast.combined, &legacy.combined);
            assert_series_eq(&fast.all_hosts, &legacy.all_hosts);
            assert_eq!(fast.providers.len(), legacy.providers.len());
            for (pa, pb) in fast.providers.iter().zip(&legacy.providers) {
                assert_eq!(pa.display_name, pb.display_name);
                assert_series_eq(&pa.series, &pb.series);
            }
            assert_eq!(fast.hosts.len(), legacy.hosts.len());
            for (ha, hb) in fast.hosts.iter().zip(&legacy.hosts) {
                assert_eq!(ha.raw_host, hb.raw_host);
                assert_series_eq(&ha.series, &hb.series);
            }
            for period in [Period::Week, Period::Fortnight, Period::All] {
                let ua = fast.total(period, &fast.combined);
                let ub = legacy.total(period, &legacy.combined);
                assert_eq!(ua.sessions, ub.sessions);
                assert!((ua.cost_usd - ub.cost_usd).abs() < 1e-9);
                assert_eq!(ua.tokens, ub.tokens);
                assert_eq!(ua.coverage, ub.coverage);
            }
        }
    }
}
