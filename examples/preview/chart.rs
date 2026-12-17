use super::*;
use chrono::Datelike;
use history::Usage;

impl Preview {
    pub(super) fn chart(&mut self, ui: &Ui, r: Rect, h: Option<&History>, source: Option<usize>) {
        let p = ui.painter();
        box_fill(p, r, 16, PANEL);
        let Some(history) = h else {
            centered(
                p,
                r.center(),
                if self.pending.is_some() {
                    "Reading local history…"
                } else {
                    "Local history unavailable"
                },
                16.,
                SOFT,
            );
            return;
        };
        let series = history.series(source);
        let x = r.left() + 22.;
        let y = r.top() + 30.;
        let wide = r.width() > 604.;
        self.brush
            .presets(ui, area(r.right() - 217., y - 16., 197., 32.));
        self.sessions = segment(
            ui,
            area(r.right() - 366., y - 16., 140., 32.),
            "unit",
            &["Cost", "Sessions"],
            self.sessions as usize,
        ) == 1;
        let title = match (self.sessions, wide) {
            (true, _) => "Local sessions",
            (false, true) => "Estimated local usage",
            _ => "Local estimate",
        };
        let head = bold(p, x, y, title, 16., TEXT);
        let graph = Rect::from_min_max(
            pos2(x + 43., r.top() + 106.),
            r.right_bottom() - vec2(41., 74.),
        );
        let nav = area(graph.left(), r.bottom() - 33., graph.width(), 16.);
        let hover = if self.detail.is_some()
            || (self.page == 0
                && (!self.query.is_empty() || ui.ctx().egui_wants_keyboard_input())
                && ui.input(|i| i.key_pressed(Key::Escape)))
        {
            None
        } else {
            self.brush.interact(ui, history, graph, nav)
        };
        let period = self.brush.preview(history);
        let current = history.span(period);
        let visible = history.span(self.brush.period);
        let value = |u: &Usage| {
            if self.sessions {
                u.sessions as f64
            } else {
                u.cost_usd
            }
        };
        let display = |v: f64| {
            if self.sessions {
                format!("{v:.0}")
            } else {
                money(v)
            }
        };
        let total = value(&history.total(period, series));
        let color = if self.sessions { MINT } else { PEACH };
        let end = bold(
            p,
            x,
            y + 44.,
            display(total),
            if wide { 35. } else { 30. },
            TEXT,
        )
        .right();
        let hint = if period == Period::All && series.undated.sessions > 0 {
            format!(
                "{} undated sessions included in the total only",
                series.undated.sessions
            )
        } else {
            "Sessions grouped by local start date. Costs are estimates.".into()
        };
        ui.interact(head, ui.make_persistent_id("basis"), Sense::hover())
            .on_hover_text(hint);
        let edge = r.right() - 22.;
        if matches!(period, Period::Custom(..)) {
            let reset = area(edge - 226., y + 29., 226., 30.);
            let resp = click(ui, reset, "clear-range");
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Reset date range"));
            p.rect_filled(
                reset,
                8,
                color.gamma_multiply(if resp.hovered() { 0.20 } else { 0.11 }),
            );
            centered(
                p,
                reset.center() - vec2(10., 0.),
                history.caption(period),
                13.,
                color,
            );
            glyph(p, reset.right_center() - vec2(16., 0.), 6, color);
            if resp.clicked() {
                self.brush.restore();
                ui.ctx().request_repaint();
            }
        } else {
            let n = current.len();
            if period == Period::All {
                let extra = if series.undated.sessions > 0 {
                    format!("  + {} undated", series.undated.sessions)
                } else {
                    String::new()
                };
                label(
                    p,
                    end + 12.,
                    y + 46.,
                    format!("Since {}{}", history.first.format("%b %Y"), extra),
                    12.5,
                    SOFT,
                );
            } else if current.start >= n {
                let prev = value(&history.total(
                    Period::Custom(
                        history.date(current.start - n),
                        history.date(current.start - 1),
                    ),
                    series,
                ));
                if prev > 0. {
                    let delta = 100. * (total - prev) / prev;
                    let tint = if delta < 0. { MINT } else { PEACH };
                    let b = area(end + 13., y + 33., 74., 23.);
                    p.rect_filled(b, 6, tint.gamma_multiply(0.1));
                    centered(
                        p,
                        b.center(),
                        if delta > 9999. {
                            ">9999%".into()
                        } else {
                            format!("{delta:+.1}%")
                        },
                        13.,
                        tint,
                    );
                    if edge - b.right() > 228. {
                        label(
                            p,
                            b.right() + 8.,
                            y + 45.,
                            format!("vs prior {n} days"),
                            13.,
                            SOFT,
                        );
                    }
                }
            }
            if period != Period::All || edge - end > 348. {
                right(p, edge, y + 45., "Drag to zoom", 13., SOFT);
                let x = edge - 101.;
                let y = y + 45.;
                line(p, pos2(x - 7., y), pos2(x + 7., y), color);
                for dir in [-1., 1.] {
                    for v in [-3., 3.] {
                        line(p, pos2(x + dir * 7., y), pos2(x + dir * 4., y + v), color);
                    }
                }
            }
        }
        let values: Vec<_> = visible.slice(&series.daily).iter().map(value).collect();
        let peak = values.iter().copied().fold(1., f64::max);
        let unit = 10f64.powf((peak / 3.).log10().floor());
        let step = (peak / 3. / unit * 2.).ceil() * unit / 2.;
        let step = if self.sessions { step.ceil() } else { step };
        for i in 0..=3 {
            let y = graph.bottom() - graph.height() * i as f32 / 3.;
            let tick = step * i as f64;
            let prefix = if self.sessions { "" } else { "$" };
            let t = if tick >= 1000. {
                format!("{:.1}k", tick / 1000.)
            } else {
                format!("{:.2}", tick)
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string()
            };
            right(p, graph.left() - 12., y, format!("{prefix}{t}"), 12., SOFT);
            p.extend(Shape::dashed_line(
                &[pos2(graph.left(), y), pos2(graph.right(), y)],
                Stroke::new(1., rgb(58, 61, 69)),
                3.,
                4.,
            ));
        }
        let ticks = visible
            .len()
            .min((graph.width() / 65.).floor() as usize + 1);
        for i in 0..ticks {
            let index = visible.start
                + ((visible.len() - 1) as f32 * i as f32 / (ticks - 1).max(1) as f32).round()
                    as usize;
            let date = history.date(index);
            let fmt = if visible.len() > 31 * (ticks - 1).max(1) {
                "%b ’%y"
            } else if date.month() == 1 && date.day() == 1 {
                "%b %Y"
            } else {
                "%b %-d"
            };
            centered(
                p,
                pos2(brush::x_at(graph, visible, index), graph.bottom() + 18.),
                date.format(fmt),
                12.,
                SOFT,
            );
        }
        let points: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                pos2(
                    brush::x_at(graph, visible, visible.start + i),
                    graph.bottom() - graph.height() * (v / (step * 3.)) as f32,
                )
            })
            .collect();
        if points.len() == 1 {
            p.rect_filled(
                Rect::from_min_max(
                    points[0] - vec2(12., 0.),
                    graph.center_bottom() + vec2(12., 0.),
                ),
                4,
                color.gamma_multiply(0.4),
            );
        } else {
            area_curve(p, &points, graph.bottom(), color);
        }
        if points.len() <= 20 {
            for pt in &points {
                p.circle_filled(*pt, 3.7, color);
                p.circle_filled(*pt, 1.95, PANEL);
            }
        }
        self.brush.shade(p, graph, visible, color);
        self.brush
            .navigator(p, nav, history, &series.daily, value, color);
        if self.brush.active() {
            return;
        }
        let index = hover.map_or(visible.end, |pt| brush::day_at(graph, visible, pt.x));
        let focus = points[index - visible.start];
        if hover.is_some() {
            line(
                p,
                pos2(focus.x, graph.top()),
                pos2(focus.x, graph.bottom()),
                SOFT,
            );
            let tip = area(
                (focus.x - 96.).clamp(x, (edge - 192.).max(x)),
                if focus.y < graph.center().y {
                    graph.bottom() - 32.
                } else {
                    graph.top()
                },
                192.,
                28.,
            );
            box_fill(p, tip, 7, BG);
            centered(
                p,
                tip.center(),
                format!(
                    "{}    {}",
                    history.date(index).format("%b %-d, %Y"),
                    display(values[index - visible.start])
                ),
                13.,
                TEXT,
            );
        }
        p.circle_filled(focus, 11., color.gamma_multiply(0.15));
        p.circle_filled(focus, 5.5, color);
        p.circle_filled(focus, 3., PANEL);
    }
    pub(super) fn insights(&mut self, ui: &mut Ui, r: Rect, h: Option<&History>) {
        let height = (r.height() * 0.48).clamp(270., 380.);
        let side = (r.width() * 0.35).clamp(335., 476.);
        let x = r.right() - side;
        let panel = area(x, r.top(), side, height);
        box_fill(ui.painter(), panel, 16, PANEL);
        let y = r.top() + 30.;
        bold(ui.painter(), x + 20., y, "Providers", 17., TEXT);

        if let Some(history) = h {
            let period = self.brush.preview(history);
            right(
                ui.painter(),
                r.right() - 22.,
                y,
                history.caption(period),
                13.,
                SOFT,
            );
            let mut totals: Vec<_> = history
                .providers
                .iter()
                .enumerate()
                .map(|(i, v)| (Some(i), history.total(period, &v.series)))
                .collect();
            totals.sort_by(|a, b| b.1.cost_usd.total_cmp(&a.1.cost_usd));
            totals.retain(|(i, u)| u.sessions > 0 || *i == self.source);
            totals.insert(0, (None, history.total(period, &history.combined)));
            let list = Rect::from_min_max(panel.min + vec2(9., 53.), panel.max - vec2(9., 9.));
            accounts::scroll(ui, list, "providers", |ui| {
                for (index, usage) in totals {
                    let source = index.map(|i| &history.providers[i]);
                    let (r, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), (list.height() / 5.).clamp(43., 58.)),
                        Sense::click(),
                    );
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.source = index;
                    }
                    let y = r.center().y;
                    let selected = self.source == index;
                    resp.widget_info(|| {
                        WidgetInfo::selected(
                            Role::Button,
                            true,
                            selected,
                            source.map_or("All providers", |s| &s.display_name),
                        )
                    });
                    if selected || resp.hovered() {
                        ui.painter().rect_filled(
                            r,
                            9,
                            if selected { rgb(61, 43, 36) } else { HOVER },
                        );
                    }
                    if let Some(provider) = source.and_then(|s| s.provider) {
                        provider_icons::paint_provider_badge(
                            ui,
                            provider,
                            area(x + 21., y - 13., 26., 26.),
                            7.into(),
                        );
                    } else {
                        glyph(ui.painter(), pos2(x + 34., y), 0, SOFT);
                    }
                    let c = if selected { PEACH } else { TEXT };
                    bold(
                        ui.painter(),
                        x + 58.,
                        y,
                        source.map_or("All providers", |s| &s.display_name),
                        14.,
                        c,
                    );
                    right(
                        ui.painter(),
                        r.right() - 13.,
                        y,
                        if self.sessions {
                            format!("{} sessions", usage.sessions)
                        } else {
                            money(usage.cost_usd)
                        },
                        14.,
                        c,
                    );
                }
            });
            let bottom = Rect::from_min_max(pos2(r.left(), panel.bottom() + 18.), r.max);
            if self.brush.active() {
                box_fill(ui.painter(), bottom, 14, PANEL);
                bold(
                    ui.painter(),
                    bottom.left() + 22.,
                    bottom.top() + 30.,
                    history.caption(period),
                    17.,
                    TEXT,
                );
                centered(
                    ui.painter(),
                    bottom.center(),
                    "Release to update the breakdown",
                    15.,
                    SOFT,
                );
            } else {
                breakdown::show(
                    ui,
                    bottom,
                    history,
                    self.source,
                    period,
                    &mut self.breakdown_tab,
                    &mut self.details,
                );
            }
        }
        self.chart(
            ui,
            area(r.left(), r.top(), r.width() - side - 18., height),
            h,
            self.source,
        );
    }
}

// Monotone cubic segments keep the curve within actual daily extremes.
fn curve(points: &[Pos2]) -> Vec<Pos2> {
    let slope = |i: usize| {
        if i == 0 {
            return points[1].y - points[0].y;
        }
        if i + 1 == points.len() {
            return points[i].y - points[i - 1].y;
        }
        let a = points[i].y - points[i - 1].y;
        let b = points[i + 1].y - points[i].y;
        if a * b <= 0. {
            0.
        } else {
            2. * a * b / (a + b)
        }
    };
    let mut path = Vec::new();
    for (i, pair) in points.windows(2).enumerate() {
        let [a, b] = [pair[0], pair[1]];
        let steps = ((b.x - a.x) * 0.45).ceil().clamp(1., 40.) as usize;
        for j in 0..steps {
            let t = j as f32 / steps as f32;
            let u = 1. - t;
            let y = a.y
                + (b.y - a.y) * t * t * (3. - 2. * t)
                + t * u * (u * slope(i) - t * slope(i + 1));
            path.push(pos2(lerp(a.x..=b.x, t), y));
        }
    }
    path.push(*points.last().unwrap());
    path
}

pub(super) fn area_curve(p: &Painter, points: &[Pos2], bottom: f32, color: Color32) {
    let path = curve(points);
    let mut mesh = Mesh::default();
    for (i, &v) in path.iter().enumerate() {
        mesh.colored_vertex(v, color.gamma_multiply(0.34));
        mesh.colored_vertex(pos2(v.x, bottom), color.gamma_multiply(0.015));
        if i > 0 {
            let k = i as u32 * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k, k - 1, k + 1);
        }
    }
    p.add(Shape::mesh(mesh));
    if points.len() < 90 {
        p.add(Shape::line(
            path.clone(),
            Stroke::new(8., color.gamma_multiply(0.06)),
        ));
    }
    p.add(Shape::line(
        path,
        Stroke::new(if points.len() < 90 { 2.75 } else { 1.35 }, color),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spend_curve_preserves_daily_values_and_extrema() {
        let pts = [
            pos2(0., 12.),
            pos2(1., 3.),
            pos2(2., 3.),
            pos2(3., 5.),
            pos2(4., 21.),
        ];
        let path = curve(&pts);
        for point in pts {
            assert!(path.contains(&point));
        }
        for p in path {
            let i = (p.x.floor() as usize).min(pts.len() - 2);
            let (a, b) = (pts[i].y, pts[i + 1].y);
            assert!((a.min(b)..=a.max(b)).contains(&p.y));
        }
    }
}
