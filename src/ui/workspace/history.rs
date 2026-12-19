//! Daily totals by local session start. Scriber 0.18's timeline groups by last
//! activity in UTC, whereas project, model and session queries filter by start.
//! Use a read-only aggregate to keep the chart and those queries on one basis.
use super::*;
use chrono::{Days, NaiveDate};
use models::ProviderKind;
use rusqlite::{Connection, OpenFlags};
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
pub struct History {
    pub first: NaiveDate,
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

// Match Scriber 0.18's ranked_usage_sessions logic. Rank Codex rollout copies
// before filtering by day. Forks have their own source keys and remain billable.
// Only date, provider, count and sum leave SQLite.
const DAILY: &str = r#"
WITH usage AS (
    SELECT session_id, SUM(cost_usd) cost, SUM(input_tokens) inp, SUM(output_tokens) outp,
           SUM(cache_read_tokens) reads, SUM(cache_creation_tokens) writes,
           SUM(cache_write_reported) reported, SUM(cache_write_unreported) unreported,
           COUNT(*) - COUNT(cache_write_reported) unknown_rows,
           SUM(input_tokens+output_tokens+cache_creation_tokens+cache_read_tokens) tokens
    FROM token_usage GROUP BY session_id
), ranked AS (
    SELECT s.provider, s.project_name,
           CASE WHEN s.first_timestamp >= 0 AND date(s.first_timestamp/1000,'unixepoch','localtime') <= ?1
           THEN date(s.first_timestamp/1000,'unixepoch','localtime') END day,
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

pub fn load() -> anyhow::Result<History> {
    // Read the last committed snapshot, even while Scriber is updating it.
    let db = Connection::open_with_flags(
        scriber::scriber_dir()?.join("index.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    // A short-lived aggregate: do not keep a large page cache or mapping around.
    let _ = db.pragma_update(None, "cache_size", -512);
    let _ = db.pragma_update(None, "mmap_size", 0);
    aggregate(&db, Local::now().date_naive())
}
fn aggregate(db: &Connection, today: NaiveDate) -> anyhow::Result<History> {
    let mut stmt = db.prepare(DAILY)?;
    let rows = stmt.query_map([today.to_string()], |row| {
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
    })?;
    let mut first = today - Days::new(13);
    let mut values = Vec::new();
    for row in rows {
        let (id, day, usage, prior) = row?;
        let date = day.map(|s| s.parse::<NaiveDate>()).transpose()?;
        let prior = prior.map(|s| s.parse::<NaiveDate>()).transpose()?;
        if let Some(d) = date {
            first = first.min(d);
        }
        values.push((id, date, usage, prior));
    }
    let n = (today - first).num_days() as usize + 1;
    let empty = || Series {
        daily: vec![Usage::default(); n],
        ..Default::default()
    };
    let mut combined = empty();
    let mut map = BTreeMap::new();
    for (id, date, usage, prior) in values {
        let key = provider_id(&id).to_owned();
        let source = map.entry(key.clone()).or_insert_with(|| {
            let provider = ProviderKind::ALL
                .iter()
                .copied()
                .find(|p| p.as_str() == key);
            let name = provider.map_or_else(
                || match key.as_str() {
                    "openhands" => "OpenHands".to_owned(),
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
        for s in [&mut source.series, &mut combined] {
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
    }
    Ok(History {
        first,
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
        let h = aggregate(&db, today).unwrap();
        use scriber::types::CacheWriteCoverage;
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
}
