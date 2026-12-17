//! Fetch the selected breakdown off the UI thread, only after a drag ends.
use super::{History, Period, models, paint::*};
use chrono::{DateTime, Local, NaiveDate};
use egui::*;
use scriber::{filter::ResolvedFilter, index::IndexStore};

type Key = (Period, Option<usize>, usize);

#[derive(Default)]
pub(super) struct Details {
    key: Option<Key>,
    pending: Option<std::sync::mpsc::Receiver<anyhow::Result<Content>>>,
    content: Option<Content>,
    expanded: Option<usize>,
}
impl Details {
    pub(super) fn invalidate(&mut self) {
        self.key = None;
        self.content = None;
        self.expanded = None;
        // Keep the receiver until the old worker exits, even on history reload.
    }

    // Wait for the active query, then reconcile with the latest selection.
    // Intermediate tab, provider and date changes never create queued jobs.
    fn waiting(&mut self, requested: Key) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(result) if self.key == Some(requested) => self.content = result.ok(),
            Err(std::sync::mpsc::TryRecvError::Empty) => return true,
            _ => self.content = None,
        }
        self.pending = None;
        false
    }
}

enum Content {
    Rows(Vec<Row>),
    Sessions(Vec<Session>),
    Activity(Box<[(&'static str, String); 8]>),
}

fn filter(
    providers: Vec<String>,
    bounds: Option<(NaiveDate, NaiveDate)>,
) -> anyhow::Result<ResolvedFilter> {
    let mut filter = ResolvedFilter {
        providers,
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
    let db = IndexStore::open()?;
    let rows = match tab {
        0 => db
            .query_projects(None, f, 10)?
            .into_iter()
            .map(project_row)
            .collect(),
        1 => db
            .query_model_usage(None, f)?
            .into_iter()
            .map(|m| Row {
                project: None,
                name: model_name(&m.model).into(),
                context: format!("{} output", tokens(m.output_tokens)),
                activity: count(m.session_count, "session"),
                value: m.cost_usd,
            })
            .collect(),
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
                    project: None,
                    name: tool.into(),
                    context: String::new(),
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
                ("Cache writes", tokens(t.cache_creation_tokens)),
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
        _ => return Ok(Content::Sessions(ranked(&db, f)?)),
    };
    Ok(Content::Rows(rows))
}

// Keep a presentation-only copy of this exact filtered project. A follow-up
// substring search could accidentally combine similarly named repositories.
struct Project {
    usage: [i64; 4],
    providers: String,
    models: String,
    worktrees: Vec<(String, i64, f64)>,
}

fn project_row(v: scriber::index::ProjectSummaryRow) -> Row {
    let mut seen = std::collections::HashMap::new();
    Row {
        name: project_name(if v.label.is_empty() {
            &v.project
        } else {
            &v.label
        })
        .into(),
        context: count(v.worktree_count as i64, "worktree"),
        activity: count(v.session_count, "session"),
        value: v.cost_usd,
        project: Some(Box::new(Project {
            usage: [
                v.input_tokens,
                v.output_tokens,
                v.cache_read_tokens,
                v.cache_creation_tokens,
            ],
            providers: v.providers.join(", "),
            models: v
                .models
                .iter()
                .map(|m| model_name(m))
                .collect::<Vec<_>>()
                .join(", "),
            worktrees: v
                .worktrees
                .into_iter()
                .map(|w| {
                    let name = project_name(&w.worktree);
                    let n = seen.entry(name.to_string()).or_insert(0);
                    *n += 1;
                    (
                        if *n == 1 {
                            name.to_string()
                        } else {
                            format!("{name} ({n})")
                        },
                        w.session_count,
                        w.cost_usd,
                    )
                })
                .collect(),
        })),
    }
}

struct Row {
    project: Option<Box<Project>>,
    name: String,
    context: String,
    activity: String,
    value: f64,
}

fn count(n: i64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

// Scriber can fall back to a full path for projects without a repository label.
fn project_name(raw: &str) -> &str {
    let path = raw.split(['?', '#']).next().unwrap_or_default();
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .filter(|part| !part.contains('@'))
        .unwrap_or("Unnamed project")
}

fn model_name(raw: &str) -> &str {
    if raw.contains("://") || raw.starts_with(['/', '~']) || raw.contains('\\') || raw.contains('@')
    {
        return "Custom model";
    }
    raw.split(['?', '#']).next().unwrap_or_default()
}

pub(super) fn show(
    ui: &mut Ui,
    rect: Rect,
    report: &History,
    index: Option<usize>,
    period: Period,
    tab: &mut usize,
    details: &mut Details,
) {
    let provider = index.and_then(|i| report.providers.get(i));
    let p = ui.painter();
    box_fill(p, rect, 14, PANEL);
    let y = rect.top() + 31.;
    let end = bold(p, rect.left() + 22., y, report.caption(period), 17., TEXT).right();
    label(
        p,
        end + 16.,
        y,
        provider.map_or("All providers", |v| &v.display_name),
        14.,
        SOFT,
    );
    *tab = segment(
        ui,
        area(rect.right() - 478., y - 17., 460., 34.),
        "breakdown",
        &["Projects", "Models", "Tools", "Activity", "Sessions"],
        *tab,
    );
    let list = Rect::from_min_max(rect.min + vec2(20., 60.), rect.max - vec2(20., 12.));
    line(p, list.left_top(), list.right_top(), RULE);
    let key = (period, index, *tab);
    if details.waiting(key) {
        centered(p, list.center(), "Reading local index…", 14., SOFT);
        return;
    }
    if details.key != Some(key) {
        let (tx, rx) = std::sync::mpsc::channel();
        *details = Details {
            key: Some(key),
            pending: Some(rx),
            ..Default::default()
        };
        let providers = provider.map_or_else(Vec::new, |v| v.ids.clone());
        let span = report.span(period);
        let bounds =
            (period != Period::All).then(|| (report.date(span.start), report.date(span.end)));
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let result = filter(providers, bounds).and_then(|f| query(&f, key.2));
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        centered(p, list.center(), "Reading local index…", 14., SOFT);
        return;
    }
    let rows = match &details.content {
        Some(Content::Rows(rows)) => rows,
        Some(Content::Activity(values)) => return activity(p, list, values),
        Some(Content::Sessions(rows)) => return sessions(ui, list, rows, &mut details.expanded),
        None => {
            centered(p, list.center(), "Breakdown unavailable", 14., SOFT);
            return;
        }
    };
    if rows.is_empty() {
        centered(p, list.center(), "No activity in this range", 14., SOFT);
        return;
    }
    if let Some(i) = details.expanded
        && let Some(row) = rows.get(i)
        && let Some(project) = &row.project
    {
        if project_view(ui, list, row, project, i) {
            details.expanded = None;
            ui.ctx().request_repaint();
        }
        return;
    }
    let list = if *tab < 2 {
        let y = list.top() + 15.;
        label(
            p,
            list.left() + 5.,
            y,
            if *tab == 0 { "Top projects" } else { "Models" },
            12.,
            SOFT,
        );
        right(
            p,
            list.right() - if *tab == 0 { 36. } else { 12. },
            y,
            "Est. API equivalent",
            12.,
            SOFT,
        );
        Rect::from_min_max(list.min + vec2(0., 27.), list.max)
    } else {
        list
    };
    let peak = rows.iter().map(|row| row.value).fold(0., f64::max);
    let height = (list.height() / (list.height() / 41.).round().max(1.)).clamp(32., 50.);
    let mut child = ui.new_child(UiBuilder::new().max_rect(list));
    child.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt(("breakdown", *tab, index, period))
        .show(&mut child, |ui| {
            for (i, row) in rows.iter().enumerate() {
                let project = row.project.is_some();
                let sense = if project {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let p = ui.painter();
                let y = r.center().y;
                let x = |fraction| r.left() + r.width() * fraction;
                let active = resp.hovered() || resp.has_focus();
                if active {
                    p.rect_filled(r, 6, HOVER);
                }
                if project {
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    resp.widget_info(|| {
                        WidgetInfo::labeled(
                            Role::Button,
                            true,
                            format!(
                                "Explore {}, {}, API equivalent {}",
                                row.name,
                                row.activity,
                                money(row.value)
                            ),
                        )
                    });
                    glyph(
                        p,
                        r.right_center() - vec2(15., 0.),
                        4,
                        if active { PEACH } else { SOFT },
                    );
                    if resp.clicked() {
                        details.expanded = Some(i);
                        ui.ctx().request_repaint();
                    }
                    resp.on_hover_text(format!("Explore {} usage", row.name));
                }
                let name = p.with_clip_rect(area(r.left(), r.top(), r.width() * 0.315, height));
                bold(&name, r.left() + 5., y, &row.name, 14., TEXT);
                label(p, x(0.33), y, &row.context, 13., SOFT);
                let tools = *tab == 2;
                let start = x(if tools { 0.33 } else { 0.5 });
                let end = x(if tools { 0.83 } else { 0.66 });
                let width = end - start;
                p.rect_filled(area(start, y - 3., width, 6.), 3, RULE);
                if peak > 0. && row.value > 0. {
                    p.rect_filled(
                        area(start, y - 3., width * (row.value / peak) as f32, 6.),
                        3,
                        if tools { MINT } else { PEACH },
                    );
                }
                let edge = r.right() - if project { 36. } else { 12. };
                right(
                    p,
                    if tools { edge } else { x(0.8) },
                    y,
                    &row.activity,
                    14.,
                    if tools { TEXT } else { SOFT },
                );
                if !tools {
                    right(p, edge, y, money(row.value), 15., TEXT);
                }
            }
        });
}

pub(super) fn tokens(n: i64) -> String {
    for (scale, unit) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
        if n >= scale {
            return format!("{:.2}{unit}", n as f64 / scale as f64);
        }
    }
    n.to_string()
}

fn project_view(ui: &mut Ui, r: Rect, row: &Row, project: &Project, index: usize) -> bool {
    let p = ui.painter();
    let y = r.top() + 24.;
    let back = area(r.left(), y - 15., 104., 30.);
    let resp = click(ui, back, "back-projects");
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Back to projects"));
    p.rect_filled(back, 8, if resp.hovered() { HOVER } else { BAR });
    let arrow = back.left_center() + vec2(13., 0.);
    for dy in [-4., 4.] {
        line(p, arrow, arrow + vec2(4., dy), PEACH);
    }
    bold(p, back.left() + 26., y, "Projects", 14., PEACH);
    let name = p.with_clip_rect(area(back.right() + 14., r.top(), r.width() - 605., 48.));
    bold(&name, back.right() + 16., y, &row.name, 17., TEXT);
    right(
        p,
        r.right() - 268.,
        y,
        format!("{}   ·   {}", row.activity, row.context),
        13.,
        SOFT,
    );
    right(
        p,
        r.right() - 8.,
        y,
        format!("Est. API equivalent   {}", money(row.value)),
        15.,
        PEACH,
    );

    let body = Rect::from_min_max(r.min + vec2(0., 48.), r.max);
    super::accounts::scroll(
        ui,
        body,
        &format!("project-usage-{index}-{}", row.name),
        |ui| {
            let (strip, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
            let p = ui.painter();
            p.rect_filled(strip, 9, BAR);
            for (i, name) in [
                "Input tokens",
                "Output tokens",
                "Cache reads",
                "Cache writes",
            ]
            .iter()
            .enumerate()
            {
                let left = strip.left() + strip.width() * i as f32 / 4.;
                let y = strip.center().y;
                if i > 0 {
                    line(p, pos2(left, y - 15.), pos2(left, y + 15.), RULE);
                }
                label(p, left + 14., y - 11., name, 12., SOFT);
                bold(p, left + 14., y + 10., tokens(project.usage[i]), 18., TEXT);
            }
            ui.add_space(7.);
            for (name, items) in [
                ("Providers", project.providers.as_str()),
                ("Models", project.models.as_str()),
            ] {
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::hover());
                let p = ui.painter().with_clip_rect(rect);
                let y = rect.center().y;
                label(&p, rect.left() + 5., y, name, 13., SOFT);
                let items = if items.is_empty() { "—" } else { items };
                label(&p, rect.left() + 120., y, items, 14., TEXT);
                resp.on_hover_text(items);
            }
            if !project.worktrees.is_empty() {
                ui.add_space(6.);
                let (header, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::hover());
                let p = ui.painter();
                line(p, header.left_top(), header.right_top(), RULE);
                bold(
                    p,
                    header.left() + 5.,
                    header.center().y,
                    "Worktrees",
                    14.,
                    TEXT,
                );
                right(
                    p,
                    header.right() - 12.,
                    header.center().y,
                    "API equivalent",
                    13.,
                    SOFT,
                );
                for (name, n, cost) in &project.worktrees {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let p = ui.painter();
                    let y = r.center().y;
                    let clip =
                        p.with_clip_rect(area(r.left(), r.top(), r.width() - 350., r.height()));
                    label(&clip, r.left() + 5., y, name, 14., TEXT);
                    right(p, r.right() - 200., y, count(*n, "session"), 13., SOFT);
                    right(p, r.right() - 12., y, money(*cost), 14., TEXT);
                }
            }
        },
    );
    resp.clicked() || ui.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Escape))
}

fn activity(p: &Painter, r: Rect, values: &[(&str, String); 8]) {
    for (i, (title, value)) in values.iter().enumerate() {
        let x = r.left() + 5. + (i % 4) as f32 * r.width() / 4.;
        let y = r.top() + if i < 4 { 0.25 } else { 0.75 } * r.height();
        label(p, x, y - 14., title, 13., SOFT);
        bold(p, x, y + 12., value, 21., TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_results_are_discarded_before_the_next_request() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut details = Details {
            key: Some((Period::All, None, 0)),
            pending: Some(rx),
            ..Default::default()
        };
        let requested = (Period::Week, Some(2), 1);
        assert!(details.waiting(requested));
        assert!(details.waiting((Period::Week, None, 3)));
        tx.send(Ok(Content::Rows(vec![]))).unwrap();
        assert!(!details.waiting(requested));
        assert!(details.content.is_none());
        assert!(details.pending.is_none());
    }
    #[test]
    fn invalidating_history_rejects_a_late_result_for_the_same_range() {
        let (tx, rx) = std::sync::mpsc::channel();
        let selection = (Period::Week, None, 0);
        let mut details = Details {
            key: Some(selection),
            pending: Some(rx),
            ..Default::default()
        };
        details.invalidate();
        assert!(details.waiting(selection));
        tx.send(Ok(Content::Rows(vec![]))).unwrap();
        assert!(!details.waiting(selection));
        assert!(details.content.is_none());
        assert!(details.key.is_none());
    }
    #[test]
    fn project_detail_uses_only_the_selected_summary() {
        let row = project_row(scriber::index::ProjectSummaryRow {
            project: "/private/example".into(),
            label: String::new(),
            repo_remote: None,
            session_count: 3,
            worktree_count: 1,
            worktrees: vec![scriber::index::WorktreeSummaryRow {
                worktree: "/private/example/topic".into(),
                raw_cwd: "/private/path".into(),
                session_count: 2,
                cost_usd: 5.,
                last_timestamp_ms: None,
            }],
            providers: vec!["codex".into()],
            models: vec!["sample".into()],
            input_tokens: 1,
            output_tokens: 2,
            cache_read_tokens: 3,
            cache_creation_tokens: 4,
            cost_usd: 6.,
            last_timestamp_ms: None,
        });
        assert_eq!(row.name, "example");
        assert_eq!(row.activity, "3 sessions");
        assert_eq!(row.value, 6.);
        let project = row.project.unwrap();
        assert_eq!(project.usage, [1, 2, 3, 4]);
        assert_eq!(project.worktrees, vec![("topic".into(), 2, 5.)]);
        assert_eq!(project.providers, "codex");
        assert_eq!(project.models, "sample");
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
}

// Fetch only ranked metadata from the same local index that produced the report.
// Do not retain transcript text, raw paths, or session identifiers in UI state.
struct Session {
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
            project: project_name(&s.project).to_string(),
            provider: s.provider,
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
                tokens(s.cache_creation_tokens),
            ],
            cost: s.cost_usd,
        })
        .collect())
}
fn sessions(ui: &mut Ui, list: Rect, rows: &[Session], expanded: &mut Option<usize>) {
    if rows.is_empty() {
        centered(
            ui.painter(),
            list.center(),
            "No sessions with token usage in this range",
            14.,
            SOFT,
        );
        return;
    }
    label(
        ui.painter(),
        list.left() + 5.,
        list.top() + 19.,
        "Top 10 sessions by estimated API equivalent",
        13.,
        SOFT,
    );
    super::accounts::scroll(
        ui,
        Rect::from_min_max(list.min + vec2(0., 38.), list.max),
        "ranked-sessions",
        |ui| {
            for (i, s) in rows.iter().enumerate() {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::click());
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.clicked() {
                    *expanded = (*expanded != Some(i)).then_some(i);
                }
                let p = ui.painter();
                if resp.hovered() || *expanded == Some(i) {
                    p.rect_filled(r, 7, HOVER);
                }
                let y = r.center().y;
                let x = |f: f32| r.left() + f * r.width();
                let clip =
                    |a: f32, b: f32| p.with_clip_rect(area(x(a), r.top(), x(b) - x(a) - 8., 44.));
                bold(&clip(0., 0.25), x(0.) + 6., y, &s.project, 14., TEXT);
                label(&clip(0.25, 0.40), x(0.25), y, &s.provider, 14., SOFT);
                label(&clip(0.40, 0.59), x(0.40), y, &s.started, 14., SOFT);
                label(&clip(0.59, 0.82), x(0.59), y, &s.models, 14., SOFT);
                right(p, r.right() - 42., y, money(s.cost), 14., TEXT);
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
                        line(p, center + vec2(dx, -2.), center + vec2(0., 2.), PEACH);
                    }
                    let (detail, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 90.), Sense::hover());
                    let p = ui.painter();
                    label(
                        &p.with_clip_rect(detail),
                        detail.left() + 8.,
                        detail.top() + 16.,
                        &s.models,
                        13.,
                        SOFT,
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
                        label(p, left, detail.top() + 41., name, 12., SOFT);
                        bold(p, left, detail.top() + 63., &s.usage[j], 17., PEACH);
                    }
                    if resp.clicked() {
                        ui.scroll_to_rect(r.union(detail), None);
                    }
                } else {
                    glyph(p, r.right_center() - vec2(18., 0.), 4, SOFT);
                }
            }
        },
    );
}
