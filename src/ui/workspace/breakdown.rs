//! Fetch the selected breakdown off the UI thread, only after a drag ends.
use super::{History, Period, models, paint::*};
use chrono::{DateTime, Local, NaiveDate};
use egui::*;
use scriber::{filter::ResolvedFilter, index::IndexStore};

use super::{explore, explore_data};
type Key = (Period, Option<usize>, Option<String>, usize);

#[derive(Default)]
pub(super) struct Details {
    key: Option<Key>,
    pending: Option<std::sync::mpsc::Receiver<anyhow::Result<Content>>>,
    content: Option<Content>,
    expanded: Option<usize>,
    browser: explore::Browser,
    pinned: Option<History>,
}
impl Details {
    // While drilling down, the catalog, dates and provider indexes must stay
    // together. Pin at most one previous series until Back returns to the list.
    pub(super) fn history_changed(&mut self, previous: Option<History>) {
        if self.browser.is_open() {
            if self.pinned.is_none() {
                self.pinned = previous;
            }
        } else {
            self.invalidate();
        }
    }
    pub(super) fn browsing(&self) -> bool {
        self.browser.is_open()
    }
    pub(super) fn invalidate(&mut self) {
        self.pinned = None;
        self.key = None;
        self.content = None;
        self.expanded = None;
        self.browser = Default::default();
        // Keep the receiver until the old worker exits, even on history reload.
    }

    // Wait for the active query, then reconcile with the latest selection.
    // Intermediate tab, provider and date changes never create queued jobs.
    fn waiting(&mut self, requested: Key) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(result) if self.key == Some(requested) => {
                self.content = Some(match result {
                    Ok(content) => content,
                    Err(err) => {
                        let rendered = format!("{err:#}");
                        let message = if crate::insights::is_newer_scriber_schema(&rendered) {
                            rendered
                        } else {
                            "Breakdown unavailable".to_string()
                        };
                        Content::Error(message)
                    }
                });
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            _ => self.content = None,
        }
        self.pending = None;
        false
    }
}

enum Content {
    Catalog(explore_data::Catalog),
    Rows(Vec<Row>),
    Sessions(Vec<Session>),
    Activity(Box<[(&'static str, String); 8]>),
    Error(String),
}

fn filter(
    providers: Vec<String>,
    hosts: Vec<String>,
    bounds: Option<(NaiveDate, NaiveDate)>,
) -> anyhow::Result<ResolvedFilter> {
    let mut filter = ResolvedFilter {
        providers,
        hosts,
        ..Default::default()
    };
    if let Some((a, b)) = bounds {
        let midnight = |d: NaiveDate| {
            d.and_hms_opt(0, 0, 0)
                .and_then(|dt| dt.and_local_timezone(Local).earliest())
                .map(|dt| dt.timestamp_millis())
                .ok_or_else(|| anyhow::anyhow!("Invalid local midnight"))
        };
        filter.since_ms = Some(midnight(a)?);
        filter.until_ms = Some(
            midnight(
                b.succ_opt()
                    .ok_or_else(|| anyhow::anyhow!("Invalid end date"))?,
            )? - 1,
        );
    }
    Ok(filter)
}
fn query(f: &ResolvedFilter, tab: usize) -> anyhow::Result<Content> {
    if tab < 2 {
        return Ok(Content::Catalog(explore_data::load(f)?));
    }
    // Open via `Scriber::with_config` rather than raw `IndexStore::open()` so
    // configured `pricing_overrides` from `~/.scriber/config.json` are loaded
    // before opening the index (otherwise Scriber sees an empty override
    // fingerprint and reverts override-priced rows back to $0 / built-in rates).
    let client = scriber::api::Scriber::with_config(scriber::api::ScriberConfig::default())
        .map_err(crate::insights::map_index_open_error)?;
    let db = client.index();
    let rows = match tab {
        2 => {
            let mut tools = std::collections::BTreeMap::new();
            for row in db.query_tools_aggregate(None, f, 256)? {
                *tools
                    .entry(scriber::stats::canonical_tool_name(&row.tool_name))
                    .or_insert(0i64) += row.count;
            }
            let mut rows: Vec<_> = tools
                .into_iter()
                .map(|(tool, n)| Row {
                    name: tool.into(),

                    activity: count(n, "call"),
                    value: n as f64,
                })
                .collect();
            rows.sort_by(|a, b| b.value.total_cmp(&a.value));
            rows
        }
        3 => {
            let t = db.query_cost_summary(None, f)?;
            let s = db.query_summary(f)?;
            let hit = models::cache_hit_rate_pct(
                t.input_tokens,
                t.cache_creation_tokens,
                t.cache_read_tokens,
            );
            return Ok(Content::Activity(Box::new([
                ("Input tokens", tokens(t.input_tokens)),
                ("Output tokens", tokens(t.output_tokens)),
                ("Cache reads", tokens(t.cache_read_tokens)),
                (
                    "Cache writes",
                    writes(t.cache_creation_tokens, t.cache_write_coverage),
                ),
                (
                    "Cache hit rate",
                    hit.map_or_else(|| "—".into(), |v| format!("{v:.1}%")),
                ),
                (
                    "Median turn",
                    s.median_turn_duration_ms
                        .map_or_else(|| "—".into(), |v| format!("{:.1} s", v / 1000.)),
                ),
                ("Files modified", s.files_modified_count.to_string()),
                ("Pull requests", s.pr_count.to_string()),
            ])));
        }
        _ => return Ok(Content::Sessions(ranked(db, f)?)),
    };
    Ok(Content::Rows(rows))
}

struct Row {
    name: String,

    activity: String,
    value: f64,
}

fn count(n: i64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

// Scriber can fall back to a full path for projects without a repository label.
pub(super) fn project_name(raw: &str) -> &str {
    let path = raw.split(['?', '#']).next().unwrap_or_default();
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .filter(|part| !part.contains('@'))
        .unwrap_or("Unnamed project")
}

pub(super) fn model_name(raw: &str) -> &str {
    if raw.contains("://") || raw.starts_with(['/', '~']) || raw.contains('\\') || raw.contains('@')
    {
        return "Custom model";
    }
    raw.split(['?', '#']).next().unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut Ui,
    rect: Rect,
    report: &History,
    index: Option<usize>,
    host_filter: Option<&str>,
    period: Period,
    tab: &mut usize,
    details: &mut Details,
) {
    let provider = index.and_then(|i| report.providers.get(i));
    let p = ui.painter();
    box_fill(p, rect, 14, palette().panel);
    let y = rect.top() + 31.;
    let end = bold(
        p,
        rect.left() + 22.,
        y,
        report.caption(period),
        17.,
        palette().text,
    )
    .right();
    let host_display = host_filter.map(|raw| {
        if raw.is_empty() {
            report.local_host.as_str()
        } else {
            raw
        }
    });
    let scope_text = match (provider, host_display) {
        (Some(v), Some(h)) => format!("{} · {h}", v.display_name),
        (Some(v), None) => v.display_name.clone(),
        (None, Some(h)) => format!("All providers · {h}"),
        (None, None) => "All providers".to_string(),
    };
    let tabs_left = rect.right() - 478.;
    let scope_max_w = (tabs_left - (end + 16.) - 12.).max(20.);
    let mut scope_job = egui::text::LayoutJob::simple_singleline(
        scope_text,
        FontId::proportional(14.),
        palette().soft,
    );
    scope_job.wrap = egui::text::TextWrapping::truncate_at_width(scope_max_w);
    let scope_galley = p.layout_job(scope_job);
    p.galley(
        pos2(end + 16., y - scope_galley.size().y * 0.5),
        scope_galley,
        palette().soft,
    );
    *tab = segment(
        ui,
        area(tabs_left, y - 17., 460., 34.),
        "breakdown",
        &["Projects", "Models", "Tools", "Activity", "Sessions"],
        *tab,
    );
    let list = Rect::from_min_max(rect.min + vec2(20., 60.), rect.max - vec2(20., 12.));
    line(p, list.left_top(), list.right_top(), palette().rule);
    let key = (
        period,
        index,
        host_filter.map(str::to_string),
        if *tab == 1 { 0 } else { *tab },
    );
    if details.waiting(key.clone()) {
        centered(
            p,
            list.center(),
            "Reading local index…",
            14.,
            palette().soft,
        );
        return;
    }
    if details.key.as_ref() != Some(&key) {
        let (tx, rx) = std::sync::mpsc::channel();
        let tab_kind = key.3;
        *details = Details {
            key: Some(key),
            pending: Some(rx),
            ..Default::default()
        };
        let providers = provider.map_or_else(Vec::new, |v| v.ids.clone());
        // Pass `"local"` for the local host sentinel `""` so Scriber resolves
        // it to `host = ''` even if HOSTNAME / gethostname differ.
        let hosts = host_filter
            .map(|raw| {
                if raw.is_empty() {
                    vec!["local".to_string()]
                } else {
                    vec![raw.to_string()]
                }
            })
            .unwrap_or_default();
        let span = report.span(period);
        let bounds =
            (period != Period::All).then(|| (report.date(span.start), report.date(span.end)));
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let result = filter(providers, hosts, bounds).and_then(|f| query(&f, tab_kind));
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        centered(
            p,
            list.center(),
            "Reading local index…",
            14.,
            palette().soft,
        );
        return;
    }
    let multi_host = report.hosts.len() > 1;
    let rows = match &details.content {
        Some(Content::Catalog(c)) => {
            return details.browser.list(ui, list, c, *tab == 1, period);
        }
        Some(Content::Rows(rows)) => rows,
        Some(Content::Activity(values)) => return activity(p, list, values),
        Some(Content::Sessions(rows)) => {
            return sessions(ui, list, rows, multi_host, &mut details.expanded);
        }
        Some(Content::Error(msg)) => {
            centered(p, list.center(), msg, 14., palette().soft);
            return;
        }
        None => {
            centered(
                p,
                list.center(),
                "Breakdown unavailable",
                14.,
                palette().soft,
            );
            return;
        }
    };
    if rows.is_empty() {
        centered(
            p,
            list.center(),
            "No activity in this range",
            14.,
            palette().soft,
        );
        return;
    }
    let peak = rows[0].value.max(1.);
    super::accounts::scroll(ui, list, "tool-usage", |ui| {
        for row in rows {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let y = r.center().y;
            let x = r.left() + r.width() * 0.33;
            let width = r.width() * 0.49;
            let p = ui.painter();
            bold(
                &p.with_clip_rect(area(r.left(), r.top(), r.width() * 0.32, 42.)),
                r.left() + 6.,
                y,
                &row.name,
                14.,
                palette().text,
            );
            p.rect_filled(area(x, y - 3., width, 6.), 3, palette().rule);
            p.rect_filled(
                area(x, y - 3., width * (row.value / peak) as f32, 6.),
                3,
                palette().mint,
            );
            right(p, r.right() - 12., y, &row.activity, 14., palette().text);
        }
    });
}

impl Details {
    pub(super) fn detail(&mut self, ui: &mut Ui, rect: Rect, history: Option<&History>) -> bool {
        if self.pinned.is_some() && !self.browser.is_open() {
            self.invalidate();
        }
        let Some(h) = self.pinned.as_ref().or(history) else {
            return false;
        };
        if let (Some((period, index, _, _)), Some(Content::Catalog(c))) = (&self.key, &self.content)
        {
            return self.browser.detail(ui, rect, c, h, *period, *index);
        }
        false
    }
}

pub(super) const WRITE_NOTE: &str = "Only reported cache writes are counted. A partial count excludes missing samples. Unknown means older records lack coverage data.";

pub(super) fn writes(n: i64, coverage: scriber::types::CacheWriteCoverage) -> String {
    if coverage.unknown == 0 && coverage.unreported == 0 && coverage.reported > 0 {
        return tokens(n);
    }
    if n > 0 {
        return format!("≥{}", tokens(n));
    }
    if coverage.reported > 0 {
        "0 (partial)".into()
    } else if coverage.unknown > 0 {
        "Unknown".into()
    } else if coverage.unreported > 0 {
        "Not reported".into()
    } else {
        "—".into()
    }
}

pub(super) fn tokens(n: i64) -> String {
    for (scale, unit) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if n >= scale {
            return format!("{:.2}{unit}", n as f64 / scale as f64);
        }
    }
    n.to_string()
}

fn activity(p: &Painter, r: Rect, values: &[(&str, String); 8]) {
    for (i, (title, value)) in values.iter().enumerate() {
        let x = r.left() + 5. + (i % 4) as f32 * r.width() / 4.;
        let y = r.top() + if i < 4 { 0.25 } else { 0.75 } * r.height();
        label(p, x, y - 14., title, 13., palette().soft);
        bold(p, x, y + 12., value, 21., palette().text);
    }
}

// Fetch only ranked metadata from the same local index that produced the report.
// Do not retain transcript text, raw paths, or session identifiers in UI state.
struct Session {
    host: String,
    project: String,
    provider: String,
    started: String,
    models: String,
    usage: [String; 4],
    cost: f64,
}
fn ranked(db: &IndexStore, filter: &ResolvedFilter) -> anyhow::Result<Vec<Session>> {
    let rows = db.query_cost_per_session(None, filter, 10)?;
    Ok(rows
        .into_iter()
        .map(|s| Session {
            host: s.host,
            project: project_name(&s.project).to_string(),
            provider: s.provider.clone(),
            started: s
                .first_timestamp_ms
                .and_then(DateTime::from_timestamp_millis)
                .map(|d| {
                    d.with_timezone(&Local)
                        .format("%b %-d %Y, %-I:%M %p")
                        .to_string()
                })
                .unwrap_or_else(|| "Undated".into()),
            models: s
                .models
                .iter()
                .map(|m| model_name(m))
                .collect::<Vec<_>>()
                .join(", "),
            usage: [
                tokens(s.input_tokens),
                tokens(s.output_tokens),
                tokens(s.cache_read_tokens),
                writes(s.cache_creation_tokens, s.cache_write_coverage),
            ],
            cost: s.cost_usd,
        })
        .collect())
}
fn sessions(
    ui: &mut Ui,
    list: Rect,
    rows: &[Session],
    multi_host: bool,
    expanded: &mut Option<usize>,
) {
    if rows.is_empty() {
        centered(
            ui.painter(),
            list.center(),
            "No sessions with token usage in this range",
            14.,
            palette().soft,
        );
        return;
    }
    label(
        ui.painter(),
        list.left() + 5.,
        list.top() + 19.,
        "Top 10 sessions by estimated API equivalent",
        13.,
        palette().soft,
    );
    super::accounts::scroll(
        ui,
        Rect::from_min_max(list.min + vec2(0., 38.), list.max),
        "ranked-sessions",
        |ui| {
            for (i, s) in rows.iter().enumerate() {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::click());
                focus_row(ui, &resp);
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.clicked() {
                    *expanded = (*expanded != Some(i)).then_some(i);
                }
                let p = ui.painter();
                if resp.hovered() || *expanded == Some(i) {
                    p.rect_filled(r, 7, palette().hover);
                }
                let y = r.center().y;
                let x = |f: f32| r.left() + f * r.width();
                let clip =
                    |a: f32, b: f32| p.with_clip_rect(area(x(a), r.top(), x(b) - x(a) - 8., 44.));
                bold(
                    &clip(0., 0.25),
                    x(0.) + 6.,
                    y,
                    &s.project,
                    14.,
                    palette().text,
                );
                label(
                    &clip(0.25, 0.40),
                    x(0.25),
                    y,
                    &s.provider,
                    14.,
                    palette().soft,
                );
                label(
                    &clip(0.40, 0.59),
                    x(0.40),
                    y,
                    &s.started,
                    14.,
                    palette().soft,
                );
                label(
                    &clip(0.59, 0.82),
                    x(0.59),
                    y,
                    &s.models,
                    14.,
                    palette().soft,
                );
                right(p, r.right() - 42., y, money(s.cost), 14., palette().text);
                resp.widget_info(|| {
                    WidgetInfo::selected(
                        Role::Button,
                        true,
                        *expanded == Some(i),
                        format!("{}, {}, {}", s.project, s.started, money(s.cost)),
                    )
                });
                if *expanded == Some(i) {
                    let center = r.right_center() - vec2(18., 0.);
                    for dx in [-4., 4.] {
                        line(
                            p,
                            center + vec2(dx, -2.),
                            center + vec2(0., 2.),
                            palette().peach,
                        );
                    }
                    let (detail, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 90.), Sense::hover());
                    let p = ui.painter();
                    let detail_header = if multi_host && !s.host.is_empty() {
                        format!("Host: {}  ·  {}", s.host, s.models)
                    } else {
                        s.models.clone()
                    };
                    label(
                        &p.with_clip_rect(detail),
                        detail.left() + 8.,
                        detail.top() + 16.,
                        detail_header,
                        13.,
                        palette().soft,
                    );
                    for (j, name) in [
                        "Input tokens",
                        "Output tokens",
                        "Cache reads",
                        "Cache writes",
                    ]
                    .iter()
                    .enumerate()
                    {
                        let left = x(j as f32 / 4.) + 8.;
                        label(p, left, detail.top() + 41., name, 12., palette().soft);
                        bold(
                            p,
                            left,
                            detail.top() + 63.,
                            &s.usage[j],
                            17.,
                            palette().peach,
                        );
                    }
                    if resp.clicked() {
                        ui.scroll_to_rect(r.union(detail), None);
                    }
                } else {
                    glyph(p, r.right_center() - vec2(18., 0.), 4, palette().soft);
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_counts_distinguish_absent_legacy_partial_and_explicit_zero() {
        use scriber::types::CacheWriteCoverage;
        let fmt = |n, reported, unreported, unknown| {
            writes(
                n,
                CacheWriteCoverage {
                    reported,
                    unreported,
                    unknown,
                },
            )
        };
        assert_eq!(fmt(0, 1, 0, 0), "0");
        assert_eq!(fmt(0, 0, 1, 0), "Not reported");
        assert_eq!(fmt(0, 0, 0, 1), "Unknown");
        assert_eq!(fmt(0, 1, 1, 0), "0 (partial)");
        assert_eq!(fmt(0, 0, 0, 0), "—");
        assert_eq!(fmt(2500, 2, 0, 0), "2.50K");
        assert_eq!(fmt(2500, 2, 0, 1), "≥2.50K");
        assert_eq!(fmt(2500, 2, 1, 0), "≥2.50K");
    }
    #[test]
    fn stale_results_are_discarded_before_the_next_request() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut details = Details {
            key: Some((Period::All, None, None, 0)),
            pending: Some(rx),
            ..Default::default()
        };
        let requested = (Period::Week, Some(2), None, 1);
        assert!(details.waiting(requested.clone()));
        assert!(details.waiting((Period::Week, None, None, 3)));
        tx.send(Ok(Content::Rows(vec![]))).unwrap();
        assert!(!details.waiting(requested));
        assert!(details.content.is_none());
        assert!(details.pending.is_none());
    }
    #[test]
    fn invalidating_history_rejects_a_late_result_for_the_same_range() {
        let (tx, rx) = std::sync::mpsc::channel();
        let selection = (Period::Week, None, None, 0);
        let mut details = Details {
            key: Some(selection.clone()),
            pending: Some(rx),
            ..Default::default()
        };
        details.invalidate();
        assert!(details.waiting(selection.clone()));
        tx.send(Ok(Content::Rows(vec![]))).unwrap();
        assert!(!details.waiting(selection));
        assert!(details.content.is_none());
        assert!(details.key.is_none());
    }
    #[test]
    fn keep_qualified_model_names_without_showing_paths() {
        assert_eq!(model_name("provider/model"), "provider/model");
        assert_eq!(model_name("/private/models/weights"), "Custom model");
        assert_eq!(
            model_name("https://example.org/endpoint?secret"),
            "Custom model"
        );
    }
    #[test]
    fn only_display_project_basename() {
        assert_eq!(project_name("/private/dev/thing/"), "thing");
        assert_eq!(
            project_name("https://user:token@example.com/team/project?auth=x"),
            "project"
        );
        assert_eq!(project_name(r"C:\work\project"), "project");
        assert_eq!(project_name(""), "Unnamed project");
    }

    #[test]
    fn replacing_history_drops_stale_provider_details() {
        use super::super::Workspace;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut workspace = Workspace {
            source: Some(1),
            details: Details {
                key: Some((Period::Week, Some(1), None, 0)),
                content: Some(Content::Rows(vec![])),
                ..Default::default()
            },
            pending: Some(rx),
            ..Default::default()
        };
        tx.send(Some(History {
            local_host: "local".into(),
            host_filter: None,
            hosts: vec![],
            all_hosts: Default::default(),
            providers: vec![],
            first: Local::now().date_naive(),
            combined: Default::default(),
        }))
        .unwrap();
        workspace.poll_history(&Context::default(), true, true);
        assert!(workspace.details.key.is_none());
        assert!(workspace.details.content.is_none());
        assert!(workspace.source.is_none());
    }

    #[test]
    fn breakdown_query_preserves_configured_pricing_overrides() {
        let state = tempfile::tempdir().unwrap();
        std::fs::write(
            state.path().join("config.json"),
            r#"{"pricing_overrides":{"homelab/*":{"input_per_mtok":10.0,"output_per_mtok":20.0,"cache_write_per_mtok":0.0,"cache_read_per_mtok":0.0}}}"#,
        )
        .unwrap();

        struct ResetOverrides;
        impl Drop for ResetOverrides {
            fn drop(&mut self) {
                scriber::types::set_pricing_overrides(&std::collections::BTreeMap::new());
            }
        }

        crate::insights::test_support::with_scriber_env(Some(state.path()), None, || {
            let _reset = ResetOverrides;
            // Seed an OpenCode row priced via the user's `homelab/*` override.
            let _client =
                scriber::api::Scriber::with_config(scriber::api::ScriberConfig::default()).unwrap();
            let db = rusqlite::Connection::open(state.path().join("index.db")).unwrap();
            let now_ms = chrono::Utc::now().timestamp_millis();
            db.execute(
                "INSERT INTO sessions(provider, host, project_name, session_id, file_path,
                    first_timestamp, last_timestamp, file_size, file_mtime, indexed_at)
                 VALUES ('opencode', '', '/work/demo', 'oc-ov-1', '/tmp/oc-ov-1.json',
                         ?1, ?1, 100, 1, 1)",
                [now_ms],
            )
            .unwrap();
            let row_id = db.last_insert_rowid();
            db.execute(
                "INSERT INTO token_usage(session_id, model, cost_usd, cost_source,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens)
                 VALUES (?1, 'homelab/custom-llm', 2.0, 'computed', 100000, 50000, 0, 0)",
                [row_id],
            )
            .unwrap();
            drop(db);

            // Simulate a fresh GUI process that has not yet loaded overrides in-process.
            scriber::types::set_pricing_overrides(&std::collections::BTreeMap::new());

            // Opening Tools, Activity, and Sessions tabs must preserve the override cost.
            for tab in [2usize, 3, 4] {
                let _ = query(&ResolvedFilter::default(), tab).unwrap();
            }

            let db = rusqlite::Connection::open(state.path().join("index.db")).unwrap();
            let (cost, source): (f64, String) = db
                .query_row(
                    "SELECT cost_usd, cost_source FROM token_usage WHERE session_id = ?1",
                    [row_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert!(
                (cost - 2.0).abs() < 1e-6 && source == "computed",
                "expected breakdown query to preserve override cost 2.0/computed, got {cost}/{source}"
            );
        });
    }

    #[test]
    fn waiting_preserves_newer_schema_error_and_redacts_generic_failures() {
        let key = (Period::Week, None, None, 2);

        let (tx, rx) = std::sync::mpsc::channel();
        let mut details = Details {
            key: Some(key.clone()),
            pending: Some(rx),
            ..Default::default()
        };
        let msg = "Update Burnrate to read the newer Scriber index (schema v16; this build supports up to v15).";
        tx.send(Err(anyhow::anyhow!(msg))).unwrap();
        assert!(!details.waiting(key.clone()));
        assert!(matches!(&details.content, Some(Content::Error(text)) if text == msg));

        let (tx, rx) = std::sync::mpsc::channel();
        let mut details = Details {
            key: Some(key.clone()),
            pending: Some(rx),
            ..Default::default()
        };
        tx.send(Err(anyhow::anyhow!(
            "SQLite error at /Users/secret/index.db"
        )))
        .unwrap();
        assert!(!details.waiting(key));
        assert!(
            matches!(&details.content, Some(Content::Error(text)) if text == "Breakdown unavailable")
        );
    }
}
