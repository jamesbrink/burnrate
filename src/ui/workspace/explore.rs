//! One browser shared by project and model insights. Keep the filtered
//! catalog alive while navigating so links, shares and Back stay consistent.
use super::{
    breakdown::tokens,
    explore_data::{Catalog, Item},
    history::Usage,
    *,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DetailSection {
    #[default]
    Related,
    Providers,
    Hosts,
    Worktrees,
}

impl DetailSection {
    fn label(self, model: bool) -> &'static str {
        match self {
            Self::Related => {
                if model {
                    "Projects"
                } else {
                    "Models"
                }
            }
            Self::Providers => "Providers",
            Self::Hosts => "Hosts",
            Self::Worktrees => "Worktrees",
        }
    }
}

#[derive(Default)]
pub(super) struct Browser {
    trail: Vec<(bool, usize)>,
    section: DetailSection,
    scoped: bool,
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
fn fitted(
    p: &Painter,
    text: &str,
    size: f32,
    width: f32,
    color: Color32,
) -> std::sync::Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), strong(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    p.layout_job(job)
}

fn axis(value: f64, metric: usize) -> String {
    if metric != 0 {
        return tokens(value.round() as i64);
    }
    if value >= 1000. {
        format!("${}", tokens(value.round() as i64))
    } else if value.fract() == 0. {
        format!("${value:.0}")
    } else {
        money(value)
    }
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
        (0.82, "Cost share"),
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
        focus_row(ui, &resp);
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
    pub(super) fn is_open(&self) -> bool {
        !self.trail.is_empty()
    }

    fn open(&mut self, model: bool, i: usize) {
        self.scoped = !self.trail.is_empty() && !self.trail.contains(&(model, i));
        if let Some(j) = self.trail.iter().position(|v| *v == (model, i)) {
            self.trail.truncate(j);
        }
        self.trail.push((model, i));
        self.section = if self.scoped {
            DetailSection::Providers
        } else {
            DetailSection::Related
        };
    }
    pub fn list(&mut self, ui: &mut Ui, list: Rect, c: &Catalog, model: bool, period: Period) {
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
                    color: palette().mint,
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
        let tint = palette().mint;
        let p = ui.painter();
        let y = r.top() + 20.;
        let depth = self.trail.len();
        let root = title(self.trail[0].0);
        let parent = depth.checked_sub(2).map(|j| {
            let (kind, idx) = self.trail[j];
            items(c, kind)[idx].name.as_str()
        });
        let previous = parent.unwrap_or(root);
        let back = area(r.left(), y - 18., 36., 36.);
        let resp = click(ui, back, "back-one");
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
        let a = back.center();
        for d in [-5., 5.] {
            line(p, a + vec2(-6., 0.), a + vec2(-1., d), palette().text);
        }
        line(p, a - vec2(6., 0.), a + vec2(7., 0.), palette().text);
        let mut destination = (resp
            .on_hover_text(format!("Back to {previous}  ·  Esc"))
            .clicked()
            || ui.input_mut(|s| {
                s.consume_key(Modifiers::NONE, Key::Escape)
                    || s.consume_key(Modifiers::COMMAND, Key::OpenBracket)
            }))
        .then_some(depth - 1);
        let mut x = back.right() + 10.;
        let host_suffix = h.host_filter.as_deref().map(|raw| {
            let label = if raw.is_empty() {
                h.local_host.as_str()
            } else {
                raw
            };
            format!("   ·   {label}")
        });
        let context_text = format!(
            "{}   ·   {}{}",
            h.caption(period),
            index.map_or("All providers", |j| &h.providers[j].display_name),
            host_suffix.as_deref().unwrap_or("")
        );
        let context_galley = fitted(p, &context_text, 14., r.width() * 0.42, palette().soft);
        let end = r.right() - context_galley.size().x - 20.;
        p.galley(
            pos2(
                r.right() - context_galley.size().x,
                y - context_galley.size().y / 2.,
            ),
            context_galley,
            palette().soft,
        );
        for (name, level) in [(Some(root), 0), (parent, depth - 1)] {
            let Some(name) = name else {
                continue;
            };
            if level > 1 {
                label(p, x, y, "…", 16., palette().soft);
                glyph(p, pos2(x + 26., y), 4, palette().soft);
                x += 38.;
            }
            let caption = if level > 0 && !self.scoped {
                format!("Back to {name}")
            } else {
                name.to_owned()
            };
            let text = fitted(
                p,
                &caption,
                14.,
                ((end - x) * 0.42).min(225.),
                palette().peach,
            );
            let rect = area(x, y - 17., text.size().x + 16., 34.);
            let resp = click(ui, rect, ("ancestor", level));
            resp.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Return to {name}"))
            });
            if resp.hovered() {
                p.rect_filled(rect, 8, palette().selected);
            }
            p.galley(
                rect.left_center() + vec2(8., -text.size().y / 2.),
                text,
                palette().peach,
            );
            if resp.on_hover_text(format!("Return to {name}")).clicked() {
                destination = Some(level);
            }
            if level > 0 && !self.scoped {
                let divider = pos2(rect.right() + 9., y);
                line(
                    p,
                    divider - vec2(0., 10.),
                    divider + vec2(0., 10.),
                    palette().rule,
                );
            } else {
                glyph(p, pos2(rect.right() + 9., y), 4, palette().soft);
            }
            x = rect.right() + 21.;
        }
        if let Some(level) = destination {
            self.trail.truncate(level);
            self.scoped = false;
            self.section = DetailSection::Related;
            ui.ctx().request_repaint();
            return true;
        }
        symbol(p, area(x, y - 17., 34., 34.), model, tint);
        x += 45.;
        let name = fitted(p, &item.name, 21., end - x, palette().text);
        let rect = Rect::from_min_size(pos2(x, y - name.size().y / 2.), name.size());
        if name.elided {
            ui.interact(rect, ui.make_persistent_id("detail-name"), Sense::hover())
                .on_hover_text(&item.name);
        }
        p.galley(rect.min, name, palette().text);

        let pair = depth.checked_sub(2).and_then(|j| {
            let parent_idx = self.trail[j].1;
            c.pairs.get(&if model {
                (parent_idx, i)
            } else {
                (i, parent_idx)
            })
        });
        let minimum = if pair.is_some() { 192. } else { 166. };
        let mut height = (r.height() * 0.31).clamp(minimum, 244.);
        // Fit a short breakdown by borrowing space from the graph before scrolling.
        let fit = r.height() - 244. - 36. * item.related.len() as f32;
        if fit >= minimum {
            height = height.min(fit);
        }
        let card = area(r.left(), r.top() + 57., r.width(), height);
        box_fill(p, card, 15, palette().panel);
        let x = card.left() + 22.;
        let y = card.top() + 26.;
        if pair.is_some() {
            let choices = if model {
                ["This project", "All projects"]
            } else {
                ["This model", "All models"]
            };
            let selected = segment(
                ui,
                area(x, y + 55., 268., 31.),
                "detail-scope",
                &choices,
                usize::from(!self.scoped),
            );
            if (selected == 0) != self.scoped {
                self.scoped = selected == 0;
                self.section = if self.scoped {
                    DetailSection::Providers
                } else {
                    DetailSection::Related
                };
                ui.ctx().request_repaint();
            }
        }
        let item = if self.scoped {
            pair.unwrap_or(item)
        } else {
            item
        };
        label(p, x, y, "Estimated API equivalent", 13., palette().soft);
        bold(
            p,
            x,
            y + 31.,
            money(item.total.cost_usd),
            30.,
            palette().text,
        );
        if parent.is_none() {
            label(
                p,
                x,
                y + 64.,
                if model {
                    "Across all projects"
                } else {
                    "Across all models"
                },
                13.,
                palette().soft,
            );
        }
        let stats = [
            ("Sessions", item.total.sessions.to_string()),
            ("Active days", item.daily.len().to_string()),
            (
                if self.scoped {
                    "Providers"
                } else if model {
                    "Projects"
                } else {
                    "Models"
                },
                if self.scoped {
                    item.providers.len()
                } else {
                    item.related.len()
                }
                .to_string(),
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

        self.metric = segment(
            ui,
            area(card.right() - 258., y - 14., 236., 30.),
            "detail-metric",
            &["Cost", "Sessions", "Output"],
            self.metric,
        );
        let graph = Rect::from_min_max(pos2(gx + 78., y + 33.), card.max - vec2(24., 34.));
        let span = h.span(period);
        let days: Vec<_> = (span.start..=span.end)
            .map(|j| item.daily.get(&h.date(j)).copied().unwrap_or_default())
            .collect();
        let max = days
            .iter()
            .map(|u| usage_value(*u, self.metric))
            .fold(0., f64::max);
        // Round the scale up, leaving exact daily values in the hover readout.
        let half = (max * 0.5).max(if self.metric == 0 { 0.01 } else { 1. });
        let step = 10f64.powf(half.log10().floor());
        let max = (half / step).ceil() * step * 2.;
        for fraction in [0., 0.5, 1.] {
            let tick = max * fraction;
            if fraction == 0.5 && ((self.metric != 0 && tick.fract() != 0.) || max < 0.02) {
                continue;
            }
            let yy = graph.bottom() - graph.height() * fraction as f32;
            right(
                p,
                graph.left() - 10.,
                yy,
                axis(tick, self.metric),
                12.,
                palette().soft,
            );
            if fraction > 0. {
                p.extend(Shape::dashed_line(
                    &[pos2(graph.left(), yy), pos2(graph.right(), yy)],
                    Stroke::new(1., palette().rule),
                    3.,
                    4.,
                ));
            }
        }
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
        let heading = [
            "Daily API equivalent",
            "Daily sessions",
            "Daily output tokens",
        ][self.metric];
        if let Some(j) = hover {
            let unit = ["", " sessions", " output tokens"][self.metric];
            bold(
                p,
                gx + 10.,
                y,
                format!(
                    "{}   ·   {}{unit}",
                    h.date(span.start + j).format("%b %-d, %Y"),
                    display(days[j], self.metric)
                ),
                14.,
                tint,
            );
        } else {
            bold(p, gx + 10., y, heading, 15., palette().text);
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
            let n = item.total.tokens[j];
            let value = if j == 3 {
                breakdown::writes(n, item.total.coverage)
            } else if item.total.tokens == [0; 4] {
                "—".into()
            } else {
                tokens(n)
            };
            let cell = area(x, strip.top(), strip.width() / 4., strip.height());
            ui.interact(
                cell,
                ui.make_persistent_id(("detail-token", j)),
                Sense::hover(),
            )
            .on_hover_text(if j == 3 {
                format!("{value}\n{}", breakdown::WRITE_NOTE)
            } else {
                format!("{name} · {n}")
            });
            bold(p, x + 20., strip.top() + 44., value, 19., palette().text);
        }
        let body = Rect::from_min_max(pos2(r.left(), strip.bottom() + 14.), r.max);
        box_fill(p, body, 15, palette().panel);
        let y = body.top() + 27.;
        let multi_host = item.hosts.len() > 1;
        let mut sections = Vec::new();
        if self.scoped {
            sections.push(DetailSection::Providers);
            if multi_host {
                sections.push(DetailSection::Hosts);
            }
            sections.push(DetailSection::Worktrees);
        } else if model {
            sections.push(DetailSection::Related);
            sections.push(DetailSection::Providers);
            if multi_host {
                sections.push(DetailSection::Hosts);
            }
        } else {
            sections.push(DetailSection::Related);
            sections.push(DetailSection::Providers);
            if multi_host {
                sections.push(DetailSection::Hosts);
            }
            sections.push(DetailSection::Worktrees);
        }
        let active_idx = sections
            .iter()
            .position(|&s| s == self.section)
            .unwrap_or(0);
        self.section = sections[active_idx];
        let tab_labels: Vec<&str> = sections.iter().map(|s| s.label(model)).collect();
        let w = tab_labels.len() as f32 * 96.;
        let chosen = segment(
            ui,
            area(body.right() - 18. - w, y - 16., w, 32.),
            "related-section",
            &tab_labels,
            active_idx,
        );
        self.section = sections[chosen.min(sections.len() - 1)];
        let section_label = self.section.label(model);
        let heading = match (model, self.section) {
            _ if self.scoped => format!("{section_label} in {}", item.name),
            (true, DetailSection::Related) => format!("Projects using {}", item.name),
            (true, DetailSection::Providers) => format!("Providers serving {}", item.name),
            (true, DetailSection::Hosts) => format!("Hosts running {}", item.name),
            _ => format!("{section_label} in {}", item.name),
        };
        let text = fitted(p, &heading, 17., body.width() - w - 58., palette().text);
        p.galley(
            pos2(body.left() + 21., y - text.size().y / 2.),
            text,
            palette().text,
        );
        let list = Rect::from_min_max(body.min + vec2(15., 53.), body.max - vec2(15., 10.));
        line(p, list.left_top(), list.right_top(), palette().rule);
        header(p, list, section_label);
        let rows = Rect::from_min_max(list.min + vec2(0., 31.), list.max);
        let related = items(c, !model);
        let count = match self.section {
            DetailSection::Related => item.related.len(),
            DetailSection::Providers => item.providers.len(),
            DetailSection::Hosts => item.hosts.len(),
            DetailSection::Worktrees => item.worktrees.len(),
        };
        let height = ((rows.height() - 1.) / count.max(1) as f32).clamp(36., 48.);
        let current_section = self.section;
        accounts::scroll(
            ui,
            rows,
            &format!("related-{:?}-{current_section:?}", self.trail),
            |ui| match current_section {
                DetailSection::Related => {
                    for &(idx, u) in &item.related {
                        let target = &related[idx];
                        if (Line {
                            name: &target.name,
                            model: !model,
                            usage: u,
                            cost: item.total.cost_usd,
                            color: tint,
                            link: true,
                        })
                        .draw(ui, height)
                        {
                            self.open(!model, idx);
                            ui.ctx().request_repaint();
                        }
                    }
                    if item.related.is_empty() {
                        ui.label("No attributed usage in this range.");
                    }
                }
                DetailSection::Providers => {
                    for (name, u) in &item.providers {
                        let provider = h.providers.iter().find(|p| p.ids.contains(name));
                        Line {
                            name: provider.map_or(name.as_str(), |p| &p.display_name),
                            model: true,
                            usage: *u,
                            cost: item.total.cost_usd,
                            color: provider.map_or(tint, |p| p.color()),
                            link: false,
                        }
                        .draw(ui, height);
                    }
                }
                DetailSection::Hosts => {
                    for (name, u) in &item.hosts {
                        let is_local = name == &h.local_host;
                        let label = if is_local {
                            format!("{name} (local)")
                        } else {
                            name.clone()
                        };
                        Line {
                            name: &label,
                            model: false,
                            usage: *u,
                            cost: item.total.cost_usd,
                            color: if is_local {
                                palette().mint
                            } else {
                                rgb(132, 195, 255)
                            },
                            link: false,
                        }
                        .draw(ui, height);
                    }
                }
                DetailSection::Worktrees => {
                    for (name, u) in &item.worktrees {
                        Line {
                            name: name.as_str(),
                            model: false,
                            usage: *u,
                            cost: item.total.cost_usd,
                            color: tint,
                            link: false,
                        }
                        .draw(ui, height);
                    }
                    if item.worktrees.is_empty() {
                        ui.label("No worktrees recorded for this project.");
                    }
                }
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_between_lists_preserves_scope_and_returning_removes_cycles() {
        for model in [false, true] {
            let mut browser = Browser::default();
            browser.open(model, 3);
            assert!(!browser.scoped);
            browser.open(!model, 7);
            assert!(browser.scoped);
            browser.scoped = false;
            browser.open(model, 3);
            assert_eq!(browser.trail, vec![(model, 3)]);
            assert!(!browser.scoped);
        }
    }
}
