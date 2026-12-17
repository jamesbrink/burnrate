//! One browser shared by project and model insights. Keep the filtered
//! catalog alive while navigating so links, shares and Back stay consistent.
use super::{
    breakdown::tokens,
    explore_data::{Catalog, Item},
    history::Usage,
    *,
};

#[derive(Default)]
pub(super) struct Browser {
    trail: Vec<(bool, usize)>,
    section: usize,
    metric: usize,
}
fn items(c: &Catalog, models: bool) -> &[Item] {
    if models { &c.models } else { &c.projects }
}
fn title(model: bool) -> &'static str {
    if model { "Models" } else { "Projects" }
}
fn usage_value(u: Usage, metric: usize) -> f64 {
    match metric {
        1 => u.sessions as f64,
        2 => u.tokens[1] as f64,
        _ => u.cost_usd,
    }
}
fn display(u: Usage, m: usize) -> String {
    match m {
        1 => u.sessions.to_string(),
        2 => tokens(u.tokens[1]),
        _ => money(u.cost_usd),
    }
}
fn accent(h: &History, item: &Item) -> Color32 {
    item.providers
        .first()
        .and_then(|(id, _)| h.providers.iter().find(|p| p.ids.contains(id)))
        .map_or(palette().peach, |p| p.color())
}
fn symbol(p: &Painter, r: Rect, model: bool, color: Color32) {
    p.rect_filled(r, 7, color.gamma_multiply(0.12));
    let a = r.center();
    let s = Stroke::new(1.5, color);
    let points = if model {
        vec![
            (0., -8.),
            (7., -4.),
            (7., 4.),
            (0., 8.),
            (-7., 4.),
            (-7., -4.),
            (0., -8.),
        ]
    } else {
        vec![
            (-8., -5.),
            (-2., -5.),
            (0., -3.),
            (8., -3.),
            (8., 6.),
            (-8., 6.),
            (-8., -5.),
        ]
    };
    p.add(Shape::line(
        points.into_iter().map(|(x, y)| a + vec2(x, y)).collect(),
        s,
    ));
    if model {
        for v in [vec2(-7., -4.), vec2(7., -4.), vec2(0., 8.)] {
            p.line_segment([a, a + v], s);
        }
    } else {
        p.line_segment([a + vec2(-8., 0.), a + vec2(8., 0.)], s);
    }
}
fn header(p: &Painter, r: Rect, name: &str) {
    let y = r.top() + 16.;
    label(p, r.left() + 7., y, name, 12., palette().soft);
    for (f, t) in [
        (0.46, "Output tokens"),
        (0.60, "Sessions"),
        (0.82, "Share"),
        (1., "Est. API equivalent"),
    ] {
        right(
            p,
            r.left() + f * r.width() - if f == 1. { 36. } else { 0. },
            y,
            t,
            12.,
            palette().soft,
        );
    }
}

struct Line<'a> {
    name: &'a str,
    model: bool,
    usage: Usage,
    cost: f64,
    color: Color32,
    link: bool,
}
impl Line<'_> {
    fn draw(self, ui: &mut Ui, height: f32) -> bool {
        let (r, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), height),
            if self.link {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if !ui.is_rect_visible(r) {
            return false;
        }
        let p = ui.painter();
        let x = |f: f32| r.left() + f * r.width();
        let y = r.center().y;
        let hover = resp.hovered() || resp.has_focus();
        if hover {
            p.rect_filled(r, 8, palette().hover);
        }
        let start = r.left() + 7.;
        symbol(p, area(start, y - 14., 28., 28.), self.model, self.color);
        let name = p.with_clip_rect(area(start + 38., r.top(), r.width() * 0.33 - 48., height));
        bold(&name, start + 39., y, self.name, 14., palette().text);
        right(
            p,
            x(0.46),
            y,
            tokens(self.usage.tokens[1]),
            14.,
            palette().soft,
        );
        right(p, x(0.60), y, self.usage.sessions, 14., palette().text);
        let ratio = if self.cost > 0. {
            (self.usage.cost_usd / self.cost).clamp(0., 1.)
        } else {
            0.
        };
        let width = x(0.82) - x(0.65) - 54.;
        p.rect_filled(area(x(0.65), y - 3., width, 6.), 3, palette().rule);
        if ratio > 0. {
            p.rect_filled(
                area(x(0.65), y - 3., (width * ratio as f32).max(2.), 6.),
                3,
                self.color,
            );
        }
        right(
            p,
            x(0.82),
            y,
            if ratio > 0. && ratio < 0.001 {
                "<0.1%".into()
            } else {
                format!("{:.1}%", ratio * 100.)
            },
            12.,
            palette().soft,
        );
        right(
            p,
            r.right() - 36.,
            y,
            money(self.usage.cost_usd),
            14.,
            palette().text,
        );
        if self.link {
            glyph(
                p,
                r.right_center() - vec2(13., 0.),
                4,
                if hover { self.color } else { palette().soft },
            );
            resp.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Button,
                    true,
                    format!(
                        "Explore {}, {} sessions, API equivalent {}",
                        self.name,
                        self.usage.sessions,
                        money(self.usage.cost_usd)
                    ),
                )
            });
            resp.on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(self.name)
                .clicked()
        } else {
            false
        }
    }
}
impl Browser {
    fn open(&mut self, model: bool, i: usize) {
        if let Some(j) = self.trail.iter().position(|v| *v == (model, i)) {
            self.trail.truncate(j);
        }
        self.trail.push((model, i));
        self.section = 0;
    }
    pub fn list(
        &mut self,
        ui: &mut Ui,
        list: Rect,
        c: &Catalog,
        model: bool,
        h: &History,
        period: Period,
    ) {
        let rows = items(c, model);
        if rows.is_empty() {
            centered(
                ui.painter(),
                list.center(),
                "No usage in this range",
                14.,
                palette().soft,
            );
            return;
        }
        let sum = rows.iter().map(|v| v.total.cost_usd).sum::<f64>();
        header(
            ui.painter(),
            list,
            &format!("{}   ·   {}", title(model), rows.len()),
        );
        let r = Rect::from_min_max(list.min + vec2(0., 31.), list.max);
        let height = (r.height() / (r.height() / 46.).round().max(1.)).clamp(39., 55.);
        accounts::scroll(ui, r, &format!("explore-{model}-{period:?}"), |ui| {
            for (i, item) in rows.iter().enumerate() {
                if (Line {
                    name: &item.name,
                    model,
                    usage: item.total,
                    cost: sum,
                    color: accent(h, item),
                    link: true,
                })
                .draw(ui, height)
                {
                    self.open(model, i);
                    ui.ctx().request_repaint();
                }
            }
        });
    }
    pub fn detail(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        c: &Catalog,
        h: &History,
        period: Period,
        index: Option<usize>,
    ) -> bool {
        let Some(&(model, i)) = self.trail.last() else {
            return false;
        };
        let item = &items(c, model)[i];
        let tint = accent(h, item);
        let p = ui.painter();
        let y = r.top() + 20.;
        let back = area(r.left(), r.top() + 2., 106., 36.);
        let resp = click(ui, back, "back-to-list");
        let previous = if self.trail.len() > 1 {
            "Back"
        } else {
            title(model)
        };
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Back to {previous}")));
        box_fill(
            p,
            back,
            9,
            if resp.hovered() {
                palette().hover
            } else {
                palette().panel
            },
        );
        for d in [-4., 4.] {
            line(
                p,
                back.left_center() + vec2(14., 0.),
                back.left_center() + vec2(18., d),
                palette().peach,
            );
        }
        bold(p, back.left() + 28., y, previous, 14., palette().peach);
        if resp.clicked() || ui.input_mut(|s| s.consume_key(Modifiers::NONE, Key::Escape)) {
            self.trail.pop();
            self.section = 0;
            ui.ctx().request_repaint();
            return true;
        }
        symbol(p, area(r.left() + 123., y - 18., 36., 36.), model, tint);
        bold(
            &p.with_clip_rect(area(r.left() + 171., r.top(), r.width() - 518., 42.)),
            r.left() + 172.,
            y,
            &item.name,
            22.,
            palette().text,
        );
        right(
            p,
            r.right(),
            y,
            format!(
                "{}   ·   {}",
                h.caption(period),
                index.map_or("All providers", |j| &h.providers[j].display_name)
            ),
            14.,
            palette().soft,
        );

        let height = (r.height() * 0.31).clamp(166., 244.);
        let card = area(r.left(), r.top() + 57., r.width(), height);
        box_fill(p, card, 15, palette().panel);
        let x = card.left() + 22.;
        let y = card.top() + 26.;
        label(p, x, y, "Estimated API equivalent", 13., palette().soft);
        bold(
            p,
            x,
            y + 35.,
            money(item.total.cost_usd),
            30.,
            palette().text,
        );
        let stats = [
            ("Sessions", item.total.sessions.to_string()),
            ("Active days", item.daily.len().to_string()),
            (
                if model { "Projects" } else { "Models" },
                item.related.len().to_string(),
            ),
        ];
        for (j, (k, v)) in stats.iter().enumerate() {
            let x = x + 97. * j as f32;
            label(p, x, card.bottom() - 53., k, 12., palette().soft);
            bold(p, x, card.bottom() - 27., v, 19., palette().text);
        }
        let gx = x + 305.;
        line(
            p,
            pos2(gx - 12., y - 6.),
            pos2(gx - 12., card.bottom() - 20.),
            palette().rule,
        );
        bold(p, gx + 10., y, "Daily usage", 15., palette().text);
        self.metric = segment(
            ui,
            area(card.right() - 258., y - 14., 236., 30.),
            "detail-metric",
            &["Cost", "Sessions", "Output"],
            self.metric,
        );
        let graph = Rect::from_min_max(pos2(gx + 11., y + 33.), card.max - vec2(24., 34.));
        let span = h.span(period);
        let days: Vec<_> = (span.start..=span.end)
            .map(|j| item.daily.get(&h.date(j)).copied().unwrap_or_default())
            .collect();
        let max = days
            .iter()
            .map(|u| usage_value(*u, self.metric))
            .fold(0.01, f64::max);
        let stride = graph.width() / days.len() as f32;
        let width = (stride * 0.72).clamp(1., 36.);
        let hover = ui
            .interact(graph, ui.make_persistent_id("daily-detail"), Sense::hover())
            .hover_pos()
            .map(|pt| (((pt.x - graph.left()) / stride) as usize).min(days.len() - 1));
        for (j, u) in days.iter().enumerate() {
            let x = graph.left() + stride * (j as f32 + 0.5);
            let ratio = (usage_value(*u, self.metric) / max) as f32;
            let b = graph.height() * ratio;
            if ratio > 0. {
                p.rect_filled(
                    area(x - width * 0.5, graph.bottom() - b, width, b),
                    4,
                    if hover.is_none_or(|idx| idx == j) {
                        tint
                    } else {
                        tint.gamma_multiply(0.42)
                    },
                );
            }
            if days.len() <= 8 {
                centered(
                    p,
                    pos2(x, graph.bottom() + 16.),
                    h.date(span.start + j).format("%b %-d"),
                    12.,
                    palette().soft,
                );
            }
        }
        line(p, graph.left_bottom(), graph.right_bottom(), palette().rule);
        if days.len() > 8 {
            label(
                p,
                graph.left(),
                graph.bottom() + 16.,
                h.date(span.start).format("%b %-d, %Y"),
                12.,
                palette().soft,
            );
            right(
                p,
                graph.right(),
                graph.bottom() + 16.,
                h.date(span.end).format("%b %-d, %Y"),
                12.,
                palette().soft,
            );
        }
        if let Some(j) = hover {
            label(
                p,
                gx + 116.,
                y,
                format!(
                    "{}   {}",
                    h.date(span.start + j).format("%b %-d"),
                    display(days[j], self.metric)
                ),
                12.,
                tint,
            );
        }
        let strip = area(r.left(), card.bottom() + 12., r.width(), 66.);
        box_fill(p, strip, 12, palette().panel);
        for (j, name) in [
            "Input tokens",
            "Output tokens",
            "Cache reads",
            "Cache writes",
        ]
        .iter()
        .enumerate()
        {
            let x = strip.left() + strip.width() * j as f32 / 4.;
            if j > 0 {
                line(
                    p,
                    pos2(x, strip.top() + 14.),
                    pos2(x, strip.bottom() - 14.),
                    palette().rule,
                );
            }
            label(p, x + 20., strip.top() + 19., name, 12., palette().soft);
            bold(
                p,
                x + 20.,
                strip.top() + 44.,
                tokens(item.total.tokens[j]),
                19.,
                palette().text,
            );
        }
        let body = Rect::from_min_max(pos2(r.left(), strip.bottom() + 14.), r.max);
        box_fill(p, body, 15, palette().panel);
        let y = body.top() + 27.;
        bold(
            p,
            body.left() + 21.,
            y,
            if model {
                "Where this model is used"
            } else {
                "Project breakdown"
            },
            17.,
            palette().text,
        );
        let tabs = if model {
            &["Projects", "Providers"][..]
        } else {
            &["Models", "Providers", "Worktrees"][..]
        };
        let w = tabs.len() as f32 * 100.;
        self.section = segment(
            ui,
            area(body.right() - 18. - w, y - 16., w, 32.),
            "related-section",
            tabs,
            self.section,
        );
        let list = Rect::from_min_max(body.min + vec2(15., 53.), body.max - vec2(15., 10.));
        line(p, list.left_top(), list.right_top(), palette().rule);
        header(p, list, tabs[self.section]);
        let rows = Rect::from_min_max(list.min + vec2(0., 31.), list.max);
        let related = items(c, !model);
        let section = self.section;
        accounts::scroll(ui, rows, &format!("related-{model}-{i}-{section}"), |ui| {
            if section == 0 {
                for &(idx, u) in &item.related {
                    let target = &related[idx];
                    if (Line {
                        name: &target.name,
                        model: !model,
                        usage: u,
                        cost: item.total.cost_usd,
                        color: if model { tint } else { accent(h, target) },
                        link: true,
                    })
                    .draw(ui, 44.)
                    {
                        self.open(!model, idx);
                        ui.ctx().request_repaint();
                    }
                }
                if item.related.is_empty() {
                    ui.label("No attributed usage in this range.");
                }
            } else {
                let list = if section == 1 {
                    &item.providers
                } else {
                    &item.worktrees
                };
                for (name, u) in list {
                    let provider = h.providers.iter().find(|p| p.ids.contains(name));
                    Line {
                        name: provider
                            .filter(|_| section == 1)
                            .map_or(name.as_str(), |p| &p.display_name),
                        model: section == 1,
                        usage: *u,
                        cost: item.total.cost_usd,
                        color: provider.map_or(tint, |p| p.color()),
                        link: false,
                    }
                    .draw(ui, 44.);
                }
                if list.is_empty() {
                    ui.label("No worktrees recorded for this project.");
                }
            }
        });
        true
    }
}
