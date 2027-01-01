//! A single read-only snapshot behind both sides of the project/model browser.
//! Group on exact indexed identities and sanitize only after forming all links.
use super::{
    breakdown::{model_name, project_name},
    history::{Usage, has_host_column, has_v14_rollups},
};
use chrono::{Local, NaiveDate};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use scriber::filter::ResolvedFilter;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct Catalog {
    pub projects: Vec<Item>,
    pub models: Vec<Item>,
    /// Filtered project/model intersections keyed by ranked indices.
    pub pairs: BTreeMap<(usize, usize), Item>,
}

#[derive(Debug, Default)]
pub struct Item {
    pub name: String,
    pub total: Usage,
    pub providers: Vec<(String, Usage)>,
    pub hosts: Vec<(String, Usage)>,
    pub worktrees: Vec<(String, Usage)>,
    /// Sparse local start dates. All-time totals may include undated sessions.
    pub daily: BTreeMap<NaiveDate, Usage>,
    /// Index into the opposite list and usage specific to this pair. A single
    /// session can span several models, so session counts are not additive.
    pub related: Vec<(usize, Usage)>,
}

pub fn load(f: &ResolvedFilter) -> anyhow::Result<Catalog> {
    // Scriber's scriber_dir() can migrate legacy state or create a directory.
    // Follow its search order read-only without changing the filesystem.
    let dir = crate::insights::scriber_dir_readonly()
        .ok_or_else(|| anyhow::anyhow!("Missing Scriber directory"))?;
    let db = Connection::open_with_flags(dir.join("index.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let _ = db.pragma_update(None, "cache_size", -512);
    let _ = db.pragma_update(None, "mmap_size", 0);
    let local_host = crate::insights::local_host_readonly();
    aggregate(&db, f, Local::now().date_naive(), &local_host)
}

// Schema v14 fast path: `sessions.is_usage_primary` and `logical_session_key`
// are precomputed and kept ACID-consistent by Scriber 0.21+ triggers, avoiding
// both the correlated `token_usage` subquery and `ROW_NUMBER()` ranking scan.
const QUERY_V14_WITH_HOST: &str = r#"
WITH selected AS (
    SELECT DENSE_RANK() OVER (ORDER BY s.provider, s.project_name, s.logical_session_key) logical,
           s.id, s.host, s.provider, s.project_name, s.worktree_name, s.is_usage_primary,
           CASE WHEN COALESCE(s.last_timestamp, s.first_timestamp) >= 0
                 AND date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') <= ?
                THEN date(COALESCE(s.last_timestamp, s.first_timestamp)/1000,'unixepoch','localtime') END day
    FROM sessions s WHERE 1=1 {predicates}
)
SELECT s.logical, s.provider, s.project_name, s.worktree_name, s.day,
       CASE WHEN t.session_id IS NOT NULL THEN COALESCE(t.model,'') END AS model_id,
       COALESCE(SUM(t.cost_usd),0), COALESCE(SUM(t.input_tokens),0), COALESCE(SUM(t.output_tokens),0),
       COALESCE(SUM(t.cache_read_tokens),0), COALESCE(SUM(t.cache_creation_tokens),0),
       SUM(t.cache_write_reported), SUM(t.cache_write_unreported),
       COUNT(t.session_id) - COUNT(t.cache_write_reported),
       s.host
FROM selected s LEFT JOIN token_usage t ON s.is_usage_primary = 1 AND t.session_id = s.id
GROUP BY s.logical, s.host, s.provider, s.project_name, s.worktree_name, s.day, model_id
ORDER BY s.logical
"#;

// Legacy v13/pre-v13 fallbacks: keep Codex copy ranking ahead of date and host
// filters, as in Scriber's query_model_usage. A losing copy or tokenless
// session can count towards project activity but contributes no usage or model.
const QUERY_WITH_HOST: &str = r#"
WITH ranked AS (
    SELECT s.id, s.host, s.provider, s.project_name, s.worktree_name,
           s.first_timestamp, s.last_timestamp,
           s.present_on_disk, s.archived_at, s.superseded_by,
           COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END,
                    s.session_id, s.file_path) logical_id,
           CASE WHEN s.provider = 'codex' THEN ROW_NUMBER() OVER (
               PARTITION BY s.provider, s.project_name, COALESCE(s.source_key, s.session_id, s.file_path)
               ORDER BY COALESCE((SELECT SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens)
                                  FROM token_usage WHERE session_id = s.id), 0) DESC,
                        COALESCE(s.last_timestamp, s.first_timestamp, 0) DESC, s.id DESC
           ) ELSE 1 END AS usage_rank
    FROM sessions s WHERE 1=1 {scope}
), selected AS (
    SELECT DENSE_RANK() OVER (ORDER BY provider, project_name, logical_id) logical,
           s.id, s.host, s.provider, s.project_name, s.worktree_name, s.usage_rank,
           CASE WHEN COALESCE(last_timestamp, first_timestamp) >= 0
                 AND date(COALESCE(last_timestamp, first_timestamp)/1000,'unixepoch','localtime') <= ?
                THEN date(COALESCE(last_timestamp, first_timestamp)/1000,'unixepoch','localtime') END day
    FROM ranked s WHERE 1=1 {predicates}
)
SELECT s.logical, s.provider, s.project_name, s.worktree_name, s.day,
       CASE WHEN t.session_id IS NOT NULL THEN COALESCE(t.model,'') END AS model_id,
       COALESCE(SUM(t.cost_usd),0), COALESCE(SUM(t.input_tokens),0), COALESCE(SUM(t.output_tokens),0),
       COALESCE(SUM(t.cache_read_tokens),0), COALESCE(SUM(t.cache_creation_tokens),0),
       SUM(t.cache_write_reported), SUM(t.cache_write_unreported),
       COUNT(t.session_id) - COUNT(t.cache_write_reported),
       s.host
FROM selected s LEFT JOIN token_usage t ON s.usage_rank = 1 AND t.session_id = s.id
GROUP BY s.logical, s.host, s.provider, s.project_name, s.worktree_name, s.day, model_id
ORDER BY s.logical
"#;

const QUERY_NO_HOST: &str = r#"
WITH ranked AS (
    SELECT s.id, '' AS host, s.provider, s.project_name, s.worktree_name,
           s.first_timestamp, s.last_timestamp,
           s.present_on_disk, s.archived_at, s.superseded_by,
           COALESCE(CASE WHEN s.provider <> 'codex' THEN s.parent_session_id END,
                    s.session_id, s.file_path) logical_id,
           CASE WHEN s.provider = 'codex' THEN ROW_NUMBER() OVER (
               PARTITION BY s.provider, s.project_name, COALESCE(s.source_key, s.session_id, s.file_path)
               ORDER BY COALESCE((SELECT SUM(input_tokens + output_tokens + cache_read_tokens + cache_creation_tokens)
                                  FROM token_usage WHERE session_id = s.id), 0) DESC,
                        COALESCE(s.last_timestamp, s.first_timestamp, 0) DESC, s.id DESC
           ) ELSE 1 END AS usage_rank
    FROM sessions s WHERE 1=1 {scope}
), selected AS (
    SELECT DENSE_RANK() OVER (ORDER BY provider, project_name, logical_id) logical,
           s.id, s.host, s.provider, s.project_name, s.worktree_name, s.usage_rank,
           CASE WHEN COALESCE(last_timestamp, first_timestamp) >= 0
                 AND date(COALESCE(last_timestamp, first_timestamp)/1000,'unixepoch','localtime') <= ?
                THEN date(COALESCE(last_timestamp, first_timestamp)/1000,'unixepoch','localtime') END day
    FROM ranked s WHERE 1=1 {predicates}
)
SELECT s.logical, s.provider, s.project_name, s.worktree_name, s.day,
       CASE WHEN t.session_id IS NOT NULL THEN COALESCE(t.model,'') END AS model_id,
       COALESCE(SUM(t.cost_usd),0), COALESCE(SUM(t.input_tokens),0), COALESCE(SUM(t.output_tokens),0),
       COALESCE(SUM(t.cache_read_tokens),0), COALESCE(SUM(t.cache_creation_tokens),0),
       SUM(t.cache_write_reported), SUM(t.cache_write_unreported),
       COUNT(t.session_id) - COUNT(t.cache_write_reported),
       s.host
FROM selected s LEFT JOIN token_usage t ON s.usage_rank = 1 AND t.session_id = s.id
GROUP BY s.logical, s.host, s.provider, s.project_name, s.worktree_name, s.day, model_id
ORDER BY s.logical
"#;

#[derive(Default)]
struct Counter {
    last: i64,
    usage: Usage,
}
impl Counter {
    // Logical identifiers start at one and arrive in ascending order, so
    // each subtotal can deduplicate sessions without retaining a set of IDs.
    fn add(&mut self, logical: i64, usage: Usage) {
        self.usage += usage;
        if self.last != logical {
            self.usage.sessions += 1;
            self.last = logical;
        }
    }
}

#[derive(Default)]
struct Group {
    total: Counter,
    daily: BTreeMap<NaiveDate, Counter>,
    providers: BTreeMap<String, Counter>,
    hosts: BTreeMap<String, Counter>,
    worktrees: BTreeMap<String, Counter>,
}

impl Group {
    fn add(
        &mut self,
        logical: i64,
        day: Option<NaiveDate>,
        provider: &str,
        host: &str,
        usage: Usage,
    ) {
        self.total.add(logical, usage);
        if let Some(date) = day {
            self.daily.entry(date).or_default().add(logical, usage);
        }
        self.providers
            .entry(provider.to_owned())
            .or_default()
            .add(logical, usage);
        self.hosts
            .entry(host.to_owned())
            .or_default()
            .add(logical, usage);
    }
    fn finish(self, name: String) -> Item {
        let mut providers: Vec<_> = self
            .providers
            .into_iter()
            .map(|(id, c)| (id, c.usage))
            .collect();
        let mut hosts: Vec<_> = self.hosts.into_iter().map(|(h, c)| (h, c.usage)).collect();
        let mut names = BTreeMap::new();
        let mut worktrees: Vec<_> = self
            .worktrees
            .into_iter()
            .map(|(label, c)| (unique_name(&mut names, project_name(&label)), c.usage))
            .collect();
        sort_usage(&mut providers);
        sort_usage(&mut hosts);
        sort_usage(&mut worktrees);
        Item {
            name,
            total: self.total.usage,
            daily: self
                .daily
                .into_iter()
                .map(|(date, c)| (date, c.usage))
                .collect(),
            providers,
            hosts,
            worktrees,
            related: Vec::new(),
        }
    }
}

fn sort_usage<T>(values: &mut [(T, Usage)]) {
    values.sort_by(|a, b| {
        b.1.cost_usd
            .total_cmp(&a.1.cost_usd)
            .then(b.1.sessions.cmp(&a.1.sessions))
    });
}

// Distinct repositories and worktrees can share a basename. Number them
// in stable key order before sorting by cost, without exposing paths.
fn unique_name(names: &mut BTreeMap<String, usize>, label: &str) -> String {
    let mut candidate = label.to_string();
    while names.contains_key(&candidate) {
        let n = names.entry(label.to_string()).or_insert(1);
        *n += 1;
        candidate = format!("{label} ({n})");
    }
    names.insert(candidate.clone(), 1);
    candidate
}

fn ranked_items(
    groups: BTreeMap<String, Group>,
    display: fn(&str) -> &str,
) -> (Vec<Item>, BTreeMap<String, usize>) {
    let mut names = BTreeMap::new();
    let mut items: Vec<_> = groups
        .into_iter()
        .map(|(raw, g)| {
            let name = unique_name(&mut names, display(&raw));
            (raw, g.finish(name))
        })
        .collect();
    items.sort_by(|a, b| {
        b.1.total
            .cost_usd
            .total_cmp(&a.1.total.cost_usd)
            .then(b.1.total.sessions.cmp(&a.1.total.sessions))
    });
    items
        .into_iter()
        .enumerate()
        .map(|(i, (key, item))| (item, (key, i)))
        .unzip()
}

fn aggregate(
    db: &Connection,
    f: &ResolvedFilter,
    today: NaiveDate,
    local_host: &str,
) -> anyhow::Result<Catalog> {
    let has_v14 = has_v14_rollups(db);
    let has_host = has_v14 || has_host_column(db);
    // Provider is a partition key, so it can safely narrow the ranking scan.
    // Date, host, model, and retention filters must apply after ranking.
    let mut selection = f.clone();
    if !has_host && !selection.hosts.is_empty() {
        if !selection.includes_host("", local_host) {
            return Ok(Catalog::default());
        }
        selection.hosts.clear();
    }
    let (sql, binds) = if has_v14 {
        let (pred, params) = selection.sql_predicates_for_local_host("s", local_host);
        let mut binds = Vec::with_capacity(1 + params.len());
        binds.push(today.to_string().into());
        binds.extend(params);
        (QUERY_V14_WITH_HOST.replace("{predicates}", &pred), binds)
    } else {
        let (scope, mut binds) = ResolvedFilter {
            providers: std::mem::take(&mut selection.providers),
            ..Default::default()
        }
        .sql_predicates_for_local_host("s", local_host);
        let (pred, params) = selection.sql_predicates_for_local_host("s", local_host);
        let template = if has_host {
            QUERY_WITH_HOST
        } else {
            QUERY_NO_HOST
        };
        let sql = template
            .replace("{scope}", &scope)
            .replace("{predicates}", &pred);
        binds.push(today.to_string().into());
        binds.extend(params);
        (sql, binds)
    };
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(binds))?;
    let mut projects = BTreeMap::<String, Group>::new();
    let mut models = BTreeMap::<String, Group>::new();
    let mut pairs = BTreeMap::<(String, String), Group>::new();
    while let Some(row) = rows.next()? {
        let logical = row.get(0)?;
        let provider: String = row.get(1)?;
        let project: String = row.get(2)?;
        let worktree: Option<String> = row.get(3)?;
        let day = row
            .get::<_, Option<String>>(4)?
            .map(|s| s.parse::<NaiveDate>())
            .transpose()?;
        let model: Option<String> = row.get(5)?;
        let raw_host: String = row.get(14)?;
        let host = if raw_host.is_empty() {
            local_host
        } else {
            raw_host.as_str()
        };
        let usage = Usage {
            cost_usd: row.get(6)?,
            tokens: [row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?],
            sessions: 0,
            coverage: super::history::read_coverage(row, 11)?,
        };
        let group = projects.entry(project.clone()).or_default();
        group.add(logical, day, &provider, host, usage);
        let worktree = worktree.filter(|s| !s.is_empty());
        if let Some(wt) = &worktree {
            group
                .worktrees
                .entry(wt.clone())
                .or_default()
                .add(logical, usage);
        }
        // As in query_model_usage, aggregate by exact indexed model, not by
        // pricing family. Family names combine distinct models and revisions.
        if let Some(model) = model {
            models
                .entry(model.clone())
                .or_default()
                .add(logical, day, &provider, host, usage);
            let pair = pairs.entry((project, model)).or_default();
            pair.add(logical, day, &provider, host, usage);
            if let Some(wt) = worktree {
                pair.worktrees.entry(wt).or_default().add(logical, usage);
            }
        }
    }
    let (mut projects, by_project) = ranked_items(projects, project_name);
    let (mut models, by_model) = ranked_items(models, |raw| {
        let label = model_name(raw);
        if label.is_empty() {
            "Unknown model"
        } else {
            label
        }
    });
    let mut ranked_pairs = BTreeMap::new();
    for ((project, model), group) in pairs {
        let p = by_project[&project];
        let m = by_model[&model];
        let pair = group.finish(projects[p].name.clone());
        projects[p].related.push((m, pair.total));
        models[m].related.push((p, pair.total));
        ranked_pairs.insert((p, m), pair);
    }
    for item in projects.iter_mut().chain(&mut models) {
        sort_usage(&mut item.related);
    }
    Ok(Catalog {
        models,
        projects,
        pairs: ranked_pairs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scriber::index::IndexStore;

    #[test]
    fn links_match_scriber_even_with_copies_children_and_same_name_projects() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("fixture.db");
        let mut store = IndexStore::open_at(&path)?;
        let db = Connection::open(&path)?;
        let today = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let noon = today
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .timestamp_millis();
        let yesterday = noon - 86_400_000;
        for (id, provider, project, session, parent, source, wt, date) in [
            (
                1,
                "claude",
                "/a/demo",
                "a",
                None,
                None,
                "/a/feature",
                Some(noon),
            ),
            (
                2,
                "claude",
                "/a/demo",
                "b",
                Some("a"),
                None,
                "/b/feature",
                Some(yesterday),
            ),
            (3, "claude", "/b/demo", "a", None, None, "", Some(noon)),
            (
                4,
                "codex",
                "/a/demo",
                "c",
                None,
                Some("copy"),
                "",
                Some(noon),
            ),
            (
                5,
                "codex",
                "/a/demo",
                "c",
                None,
                Some("copy"),
                "",
                Some(yesterday),
            ),
            (
                6,
                "codex",
                "/a/demo",
                "d",
                Some("c"),
                Some("fork"),
                "",
                Some(noon),
            ),
            (7, "goose", "/a/demo", "e", None, None, "", None),
            (8, "goose", "/a/demo", "f", None, None, "", None),
        ] {
            db.execute(
                "INSERT INTO sessions(id,provider,project_name,session_id,parent_session_id,
                     source_key,worktree_name,first_timestamp,file_path,file_size,file_mtime,indexed_at)
                 VALUES (?,?,?,?,?,?,?,?,?,0,0,0)",
                rusqlite::params![id, provider, project, session, parent, source, wt, date, format!("fake-{id}")],
            )?;
        }
        db.execute_batch("INSERT INTO token_usage(session_id,model,cost_usd,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens) VALUES
            (1,'opus-v1',8,10,20,30,40),
            (1,'opus-v2',2,2,2,2,2),
            (2,'opus-v1',5,1,1,1,1),
            (3,'opus-v1',6,0,1,2,3),
            (4,'losing-copy',90,1,1,1,1),
            (5,'test-model',15,100,2,3,4),
            (6,'test-model',12,20,2,3,4),
            (7,NULL,1,1,1,1,1);
            UPDATE token_usage SET cache_write_reported=2,cache_write_unreported=1 WHERE session_id IN (1,4,5);")?;
        store.repair_rollups()?;
        assert!(has_v14_rollups(&db));
        let f = ResolvedFilter::default();
        let local_host = store.local_host().to_string();
        let catalog = aggregate(&db, &f, today, &local_host)?;
        assert_eq!(catalog.projects.len(), 2);
        let project = &catalog.projects[0];
        assert_eq!(
            (
                project.name.as_str(),
                project.total.sessions,
                project.total.cost_usd
            ),
            ("demo", 5, 43.)
        );
        assert_eq!(catalog.projects[1].name, "demo (2)");
        assert_eq!(project.daily[&today].sessions, 3);
        assert_eq!(project.daily[&today].cost_usd, 22.);
        assert_eq!(project.worktrees[0].1.sessions, 1);
        assert_ne!(project.worktrees[0].0, project.worktrees[1].0);
        assert_eq!(project.providers[0].0, "codex");
        assert_eq!(project.providers[0].1.sessions, 2);
        assert_eq!(project.related[0].1.cost_usd, 27.);
        let model = &catalog.models[1];
        assert_eq!(model.name, "opus-v1");
        assert_eq!(model.related[0].0, 0);
        assert_eq!(model.related[0].1.tokens, [11, 21, 31, 41]);
        assert_eq!(model.related[1].0, 1);
        assert_eq!(model.related[1].1.cost_usd, 6.);
        assert_eq!(model.total.sessions, 2);
        let linked = &catalog.pairs[&(0, 1)];
        assert_eq!(linked.total.tokens, model.related[0].1.tokens);
        assert_eq!(
            linked.total.coverage,
            scriber::types::CacheWriteCoverage {
                reported: 2,
                unreported: 1,
                unknown: 1
            }
        );
        assert_eq!(linked.total.cost_usd, model.related[0].1.cost_usd);
        assert_eq!(linked.total.sessions, 1);
        assert_eq!(linked.providers.len(), 1);
        assert_eq!(linked.providers[0].1.tokens, linked.total.tokens);
        assert_eq!(
            linked.daily.values().map(|v| v.cost_usd).sum::<f64>(),
            linked.total.cost_usd
        );
        assert!(!format!("{catalog:?}").contains("/a/"));
        for f in [
            f,
            ResolvedFilter {
                providers: vec!["claude".into(), "goose".into()],
                model: Some("opus".into()),
                on_disk_only: true,
                ..Default::default()
            },
            ResolvedFilter {
                providers: vec!["codex".into()],
                since_ms: Some(noon),
                until_ms: Some(noon),
                ..Default::default()
            },
            ResolvedFilter {
                hosts: vec![local_host.clone()],
                ..Default::default()
            },
        ] {
            let c = aggregate(&db, &f, today, &local_host)?;
            let expected = store.query_model_usage(None, &f)?;
            assert_eq!(expected.len(), c.models.len());
            for (reference, model) in expected.into_iter().zip(c.models) {
                assert_eq!(reference.cost_usd, model.total.cost_usd);
                assert_eq!(reference.cache_write_coverage, model.total.coverage);
                assert_eq!(reference.session_count, model.total.sessions);
                assert_eq!(
                    [
                        reference.input_tokens,
                        reference.output_tokens,
                        reference.cache_read_tokens,
                        reference.cache_creation_tokens
                    ],
                    model.total.tokens
                );
            }
            let expected = store.query_projects(None, &f, 0)?;
            assert_eq!(expected.len(), c.projects.len());
            for (reference, project) in expected.into_iter().zip(c.projects) {
                assert_eq!(reference.cost_usd, project.total.cost_usd);
                assert_eq!(reference.session_count, project.total.sessions);
            }
        }

        // Verify legacy v13 (`QUERY_WITH_HOST`) and pre-v13 (`QUERY_NO_HOST`) fallback paths
        // as well as a multi-day session crossing the window edge (`first_timestamp` before
        // `since_ms`, `last_timestamp` inside the window).
        let ten_days_ago = noon - 10 * 86_400_000;
        db.execute(
            "INSERT INTO sessions(id,provider,project_name,session_id,worktree_name,
                 first_timestamp,last_timestamp,file_path,file_size,file_mtime,indexed_at)
             VALUES (9,'aider','/a/demo','cross-window','',?,?, 'fake-9',0,0,0)",
            rusqlite::params![ten_days_ago, noon],
        )?;
        db.execute(
            "INSERT INTO token_usage(session_id,model,cost_usd,input_tokens,output_tokens,
                cache_read_tokens,cache_creation_tokens,cache_write_reported,cache_write_unreported)
             VALUES (9,'cross-model',11,50,10,0,0,1,0)",
            [],
        )?;
        store.repair_rollups()?;

        let today_filter = ResolvedFilter {
            since_ms: Some(noon),
            until_ms: Some(noon),
            ..Default::default()
        };
        let v14_today = aggregate(&db, &today_filter, today, &local_host)?;
        let expected_today = store.query_cost_summary(None, &today_filter)?;
        let v14_sum: f64 = v14_today.projects.iter().map(|p| p.total.cost_usd).sum();
        assert!((v14_sum - expected_today.cost_usd).abs() < 1e-9);
        // The cross-window session must land on `today` in the item's daily graph (not 10 days ago).
        let cross_model = v14_today
            .models
            .iter()
            .find(|m| m.name == "cross-model")
            .expect("cross-window session included in today filter");
        assert!(cross_model.daily.contains_key(&today));
        assert_eq!(cross_model.daily.len(), 1);

        // Exercise `QUERY_WITH_HOST` (schema_version = 13).
        db.execute(
            "UPDATE meta SET value = '13' WHERE key = 'schema_version'",
            [],
        )?;
        assert!(!has_v14_rollups(&db));
        let v13_today = aggregate(&db, &today_filter, today, &local_host)?;
        let v13_sum: f64 = v13_today.projects.iter().map(|p| p.total.cost_usd).sum();
        assert!((v13_sum - v14_sum).abs() < 1e-9);
        assert_eq!(v13_today.models.len(), v14_today.models.len());

        // Exercise `QUERY_NO_HOST` (pre-v13 schema without `host` column).
        let no_host_db = Connection::open_in_memory()?;
        no_host_db.execute_batch(
            "CREATE TABLE sessions(id INTEGER,provider TEXT,project_name TEXT,session_id TEXT,
                parent_session_id TEXT,source_key TEXT,worktree_name TEXT,first_timestamp INTEGER,
                last_timestamp INTEGER,file_path TEXT,present_on_disk INTEGER DEFAULT 1,
                archived_at INTEGER,superseded_by INTEGER);
             CREATE TABLE token_usage(session_id INTEGER,model TEXT,cost_usd REAL,
                input_tokens INTEGER,output_tokens INTEGER,cache_read_tokens INTEGER,
                cache_creation_tokens INTEGER,cache_write_reported INTEGER,
                cache_write_unreported INTEGER);",
        )?;
        no_host_db.execute(
            "INSERT INTO sessions VALUES (1,'aider','/a/demo','s1',NULL,NULL,'',?,?, 'f1',1,NULL,NULL)",
            rusqlite::params![ten_days_ago, noon],
        )?;
        no_host_db.execute(
            "INSERT INTO token_usage VALUES (1,'cross-model',11,50,10,0,0,1,0)",
            [],
        )?;
        assert!(!has_host_column(&no_host_db));
        let no_host_cat = aggregate(&no_host_db, &today_filter, today, &local_host)?;
        assert_eq!(no_host_cat.projects.len(), 1);
        assert!((no_host_cat.projects[0].total.cost_usd - 11.0).abs() < 1e-9);
        assert!(no_host_cat.projects[0].daily.contains_key(&today));
        Ok(())
    }
}
