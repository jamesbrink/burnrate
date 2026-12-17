//! Local month-to-date summaries. The chart's date ranges do not apply here.
use super::{LocalUsageReport, models::ProviderLocalUsage, paint::*};
use egui::*;

struct Row<'a> {
    name: &'a str,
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
    report: &LocalUsageReport,
    provider: Option<&ProviderLocalUsage>,
    tab: &mut usize,
    costs: &mut Costs,
) {
    let p = ui.painter();
    box_fill(p, rect, 14, PANEL);
    let y = rect.top() + 31.;
    let end = bold(p, rect.left() + 22., y, "Month to date", 17., TEXT).right();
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
    if *tab == 4 {
        costs.show(ui, list, report, provider);
        return;
    }
    if *tab == 3 {
        activity(p, list, report, provider);
        return;
    }
    let rows: Vec<Row<'_>> = match *tab {
        0 => provider
            .map_or(&report.top_projects, |v| &v.top_projects)
            .iter()
            .map(|project| Row {
                name: project_name(&project.project),
                context: count(project.worktree_count as i64, "worktree"),
                activity: count(project.sessions, "session"),
                value: project.cost_usd,
            })
            .collect(),
        1 => {
            // Each source has a truncated distribution. Keep providers distinct
            // so missing models cannot turn into misleading combined totals.
            let providers = provider.map_or(report.providers.as_slice(), std::slice::from_ref);
            let mut models: Vec<_> = providers
                .iter()
                .flat_map(|source| {
                    source.model_distribution.iter().map(|model| Row {
                        name: model_name(&model.model),
                        context: source.display_name.clone(),
                        activity: count(model.sessions, "session"),
                        value: model.cost_usd,
                    })
                })
                .collect();
            models.sort_by(|a, b| b.value.total_cmp(&a.value));
            models
        }
        _ => provider
            .map_or(&report.top_tools, |v| &v.top_tools)
            .iter()
            .map(|tool| Row {
                name: &tool.tool,
                context: String::new(),
                activity: count(tool.count, "call"),
                value: tool.count as f64,
            })
            .collect(),
    };
    if rows.is_empty() {
        centered(
            p,
            list.center(),
            "No activity recorded this month",
            14.,
            SOFT,
        );
        return;
    }
    let peak = rows.iter().map(|row| row.value).fold(0., f64::max);
    let height = (list.height() / 5.).clamp(32., 50.);
    let mut child = ui.new_child(UiBuilder::new().max_rect(list));
    child.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt(("breakdown", *tab, provider.map(|v| &v.source_id)))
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
                bold(&name, r.left() + 5., y, row.name, 14., TEXT);
                label(p, x(0.33), y, row.context, 13., SOFT);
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
                    row.activity,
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

fn activity(p: &Painter, r: Rect, h: &LocalUsageReport, scope: Option<&ProviderLocalUsage>) {
    let hit = scope.map_or_else(
        || h.cache_hit_rate_pct(),
        ProviderLocalUsage::cache_hit_rate_pct,
    );
    let median = scope.map_or(h.median_turn_duration_ms, |v| v.median_turn_duration_ms);
    let values = [
        (
            "Input tokens",
            tokens(scope.map_or(h.total_month_input_tokens, |v| v.month_input_tokens)),
        ),
        (
            "Output tokens",
            tokens(scope.map_or(h.total_month_output_tokens, |v| v.month_output_tokens)),
        ),
        (
            "Cache reads",
            tokens(scope.map_or(h.total_month_cache_read_tokens, |v| {
                v.month_cache_read_tokens
            })),
        ),
        (
            "Cache writes",
            tokens(scope.map_or(h.total_month_cache_creation_tokens, |v| {
                v.month_cache_creation_tokens
            })),
        ),
        (
            "Cache hit rate",
            hit.map_or_else(|| "—".into(), |v| format!("{v:.1}%")),
        ),
        (
            "Median turn",
            median.map_or_else(|| "—".into(), |v| format!("{:.1} s", v / 1000.)),
        ),
        (
            "Files modified",
            scope
                .map_or(h.total_files_modified, |v| v.files_modified_count)
                .to_string(),
        ),
        (
            "Pull requests",
            scope.map_or(h.total_prs, |v| v.pr_count).to_string(),
        ),
    ];
    for (i, (title, value)) in values.into_iter().enumerate() {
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
#[derive(Default)]
pub(super) struct Costs {
    scope: Option<String>,
    rows: Vec<Session>,
    pending: Option<std::sync::mpsc::Receiver<Vec<Session>>>,
    failed: bool,
    expanded: Option<usize>,
}

fn sources(source: &str) -> Vec<String> {
    match source {
        "claude-code" => vec!["claude".into()],
        "copilot" => vec!["copilot".into(), "copilot-vscode".into()],
        "gemini-cli" => vec!["gemini".into()],
        "roo-code" => vec!["roo".into()],
        id => vec![id.to_owned()],
    }
}

fn ranked(
    providers: Vec<String>,
    stamp: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<Vec<Session>> {
    use chrono::{DateTime, Datelike, Local};
    use scriber::{filter::ResolvedFilter, index::IndexStore};
    if providers.is_empty() {
        return Ok(vec![]);
    }
    let first = stamp
        .with_timezone(&Local)
        .date_naive()
        .with_day(1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|v| v.and_local_timezone(Local).earliest())
        .ok_or_else(|| anyhow::anyhow!("No local month boundary"))?;
    let filter = ResolvedFilter {
        providers,
        since_ms: Some(first.timestamp_millis()),
        until_ms: Some(stamp.timestamp_millis()),
        ..Default::default()
    };
    let rows = IndexStore::open()?.query_cost_per_session(None, &filter, 10)?;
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
                        .format("%b %-d, %-I:%M %p")
                        .to_string()
                })
                .unwrap_or_default(),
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
impl Costs {
    fn show(
        &mut self,
        ui: &mut Ui,
        list: Rect,
        h: &LocalUsageReport,
        source: Option<&ProviderLocalUsage>,
    ) {
        let scope = source.map_or("all", |s| s.source_id.as_str());
        if self.scope.as_deref() != Some(scope) {
            let providers = source
                .map_or(h.providers.as_slice(), std::slice::from_ref)
                .iter()
                .flat_map(|s| sources(&s.source_id))
                .collect();
            let (tx, rx) = std::sync::mpsc::channel();
            *self = Self {
                scope: Some(scope.to_owned()),
                pending: Some(rx),
                ..Default::default()
            };
            let ctx = ui.ctx().clone();
            let stamp = h.generated_at;
            std::thread::spawn(move || {
                if let Ok(rows) = ranked(providers, stamp) {
                    _ = tx.send(rows);
                }
                drop(tx);
                ctx.request_repaint();
            });
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(rows) => {
                    self.rows = rows;
                    self.pending = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    centered(
                        ui.painter(),
                        list.center(),
                        "Reading session costs…",
                        14.,
                        SOFT,
                    );
                    return;
                }
                Err(_) => {
                    self.failed = true;
                    self.pending = None;
                }
            }
        }
        if self.rows.is_empty() {
            centered(
                ui.painter(),
                list.center(),
                if self.failed {
                    "Session costs unavailable"
                } else {
                    "No sessions started this month"
                },
                14.,
                SOFT,
            );
            return;
        }
        label(
            ui.painter(),
            list.left() + 5.,
            list.top() + 19.,
            "Top 10 by estimated cost among sessions started this month",
            13.,
            SOFT,
        );
        super::accounts::scroll(
            ui,
            Rect::from_min_max(list.min + vec2(0., 38.), list.max),
            &format!("costs-{scope}"),
            |ui| {
                for (i, s) in self.rows.iter().enumerate() {
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.expanded = (self.expanded != Some(i)).then_some(i);
                    }
                    let p = ui.painter();
                    if resp.hovered() || self.expanded == Some(i) {
                        p.rect_filled(r, 7, HOVER);
                    }
                    let y = r.center().y;
                    let x = |f: f32| r.left() + f * r.width();
                    let clip = |a: f32, b: f32| {
                        p.with_clip_rect(area(x(a), r.top(), x(b) - x(a) - 8., 44.))
                    };
                    bold(&clip(0., 0.25), x(0.) + 6., y, &s.project, 14., TEXT);
                    label(&clip(0.25, 0.40), x(0.25), y, &s.provider, 14., SOFT);
                    label(&clip(0.40, 0.59), x(0.40), y, &s.started, 14., SOFT);
                    label(&clip(0.59, 0.82), x(0.59), y, &s.models, 14., SOFT);
                    right(p, r.right() - 42., y, money(s.cost), 14., TEXT);
                    resp.widget_info(|| {
                        WidgetInfo::selected(
                            Role::Button,
                            true,
                            self.expanded == Some(i),
                            format!("{}, {}, {}", s.project, s.started, money(s.cost)),
                        )
                    });
                    if self.expanded == Some(i) {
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
}
