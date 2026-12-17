//! Fetch the selected breakdown off the UI thread, only after a drag ends.
use super::{History, Period, models, paint::*};
use chrono::{DateTime, Local, NaiveDate};
use egui::*;
use scriber::{filter::ResolvedFilter, index::IndexStore};

#[derive(Default)]
pub(super) struct Details {
    key: Option<(Period, Option<usize>, usize)>,
    pending: Option<std::sync::mpsc::Receiver<anyhow::Result<Content>>>,
    content: Option<Content>,
    expanded: Option<usize>,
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
            .map(|v| Row {
                name: project_name(if v.label.is_empty() {
                    &v.project
                } else {
                    &v.label
                })
                .into(),
                context: count(v.worktree_count as i64, "worktree"),
                activity: count(v.session_count, "session"),
                value: v.cost_usd,
            })
            .collect(),
        1 => db
            .query_model_usage(None, f)?
            .into_iter()
            .map(|m| Row {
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

struct Row {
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
    }
    if let Some(rx) = &details.pending {
        match rx.try_recv() {
            Ok(result) => {
                details.content = result.ok();
                details.pending = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                centered(p, list.center(), "Reading local index…", 14., SOFT);
                return;
            }
            Err(_) => details.pending = None,
        }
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
    let peak = rows.iter().map(|row| row.value).fold(0., f64::max);
    let height = (list.height() / 5.).clamp(32., 50.);
    let mut child = ui.new_child(UiBuilder::new().max_rect(list));
    child.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt(("breakdown", *tab, index, period))
        .show(&mut child, |ui| {
            for row in rows {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let p = ui.painter();
                let y = r.center().y;
                let x = |fraction| r.left() + r.width() * fraction;
                if resp.hovered() {
                    p.rect_filled(r, 6, HOVER);
                }
                let name = p.with_clip_rect(area(r.left(), r.top(), r.width() * 0.315, height));
                bold(&name, r.left() + 5., y, &row.name, 14., TEXT);
                label(p, x(0.33), y, &row.context, 13., SOFT);
                let tools = *tab == 2;
                let start = x(if tools { 0.33 } else { 0.5 });
                let end = x(if tools { 0.83 } else { 0.70 });
                let width = end - start;
                p.rect_filled(area(start, y - 3., width, 6.), 3, RULE);
                if peak > 0. && row.value > 0. {
                    p.rect_filled(
                        area(start, y - 3., width * (row.value / peak) as f32, 6.),
                        3,
                        if tools { MINT } else { PEACH },
                    );
                }
                let edge = r.right() - 12.;
                right(
                    p,
                    if tools { edge } else { x(0.835) },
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

fn tokens(n: i64) -> String {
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
        label(p, x, y - 14., title, 13., SOFT);
        bold(p, x, y + 12., value, 21., TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        "Top 10 sessions by estimated cost",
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
