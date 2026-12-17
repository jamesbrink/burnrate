use super::*;
use chrono::NaiveDate;
use models::LocalDailyUsage;

impl Preview {
    pub(super) fn chart(
        &mut self,
        ui: &Ui,
        r: Rect,
        h: Option<&LocalUsageReport>,
        source: Option<usize>,
    ) {
        let p = ui.painter();
        box_fill(p, r, 16, PANEL);
        let Some(report) = h else {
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
        let provider = source.and_then(|i| report.providers.get(i));
        let daily = provider.map_or(&report.combined_daily, |s| &s.daily);
        let x = r.left() + 24.;
        let y = r.top() + 34.;
        self.fortnight = segment(
            ui,
            area(r.right() - 156., y - 16., 134., 32.),
            "range",
            &["7 days", "14 days"],
            self.fortnight as usize,
        ) == 1;
        self.sessions = segment(
            ui,
            area(r.right() - 316., y - 16., 150., 32.),
            "unit",
            &["Cost", "Sessions"],
            self.sessions as usize,
        ) == 1;
        let title = if self.sessions {
            "Local sessions"
        } else {
            "Estimated local usage"
        };
        bold(p, x, y, title, 16., TEXT);
        let n = if self.fortnight { 14 } else { 7 };
        let days = &daily[daily.len().saturating_sub(n)..];
        let value = |d: &LocalDailyUsage| {
            if self.sessions {
                d.sessions as f64
            } else {
                d.cost_usd
            }
        };
        let values: Vec<_> = days.iter().map(value).collect();
        let display = |v: f64| {
            if self.sessions {
                format!("{v:.0}")
            } else {
                money(v)
            }
        };
        let total = values.iter().sum::<f64>();
        let end = bold(p, x, y + 44., display(total), 36., TEXT).right();
        let prev = daily.iter().rev().skip(n).take(n).map(value).sum::<f64>();
        if daily.len() >= 2 * n && prev > 0. {
            let delta = 100. * (total - prev) / prev;
            let color = if delta < 0. { MINT } else { PEACH };
            let badge = area(end + 16., y + 33., 76., 24.);
            p.rect_filled(badge, 6, color.gamma_multiply(0.10));
            centered(p, badge.center(), format!("{delta:+.1}%"), 13., color);
            label(p, badge.right() + 9., y + 45., "vs prior 7 days", 13., SOFT);
        } else {
            label(
                p,
                end + 14.,
                y + 47.,
                format!("over {} days", days.len()),
                14.,
                SOFT,
            );
        }
        if days.len() < 2 {
            return;
        }
        let graph = Rect::from_min_max(
            pos2(x + 38., r.top() + 116.),
            r.right_bottom() - vec2(43., 42.),
        );
        let peak = values.iter().copied().fold(1., f64::max);
        let unit = 10f64.powf((peak / 3.).log10().floor());
        let step = (peak / 3. / unit * 2.).ceil() * unit / 2.;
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
        let dx = graph.width() / (days.len() - 1) as f32;
        let date = |index: usize| {
            NaiveDate::parse_from_str(&days[index].date, "%Y-%m-%d")
                .map(|d| d.format("%b %-d").to_string())
                .unwrap_or_default()
        };
        let points: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let x = graph.left() + dx * i as f32;
                if dx > 55. || i % 2 == 1 {
                    centered(p, pos2(x, graph.bottom() + 21.), date(i), 12., SOFT);
                }
                pos2(
                    x,
                    graph.bottom() - graph.height() * (v / (step * 3.)) as f32,
                )
            })
            .collect();
        let color = if self.sessions { MINT } else { PEACH };
        area_curve(p, &points, graph.bottom(), color);
        for point in &points {
            p.circle_filled(*point, 3.7, color);
            p.circle_filled(*point, 1.95, PANEL);
        }
        let hover = ui
            .interact(
                graph.expand(6.),
                ui.make_persistent_id("plot"),
                Sense::hover(),
            )
            .hover_pos();
        let index = hover.map_or(points.len() - 1, |pt| {
            (((pt.x - graph.left()) / dx).round() as usize).min(points.len() - 1)
        });
        let focus = points[index];
        if hover.is_some() {
            line(
                p,
                pos2(focus.x, graph.top()),
                pos2(focus.x, graph.bottom()),
                SOFT,
            );
            let tip = area(
                (focus.x - 84.).clamp(x, r.right() - 190.),
                if focus.y < graph.center().y {
                    graph.bottom() - 34.
                } else {
                    graph.top()
                },
                168.,
                28.,
            );
            box_fill(p, tip, 7, BG);
            centered(
                p,
                tip.center(),
                format!("{}    {}", date(index), display(values[index])),
                13.,
                TEXT,
            );
        }
        p.circle_filled(focus, 11., color.gamma_multiply(0.15));
        p.circle_filled(focus, 5.5, color);
        p.circle_filled(focus, 3., PANEL);
    }

    pub(super) fn insights(&mut self, ui: &mut Ui, r: Rect, h: Option<&LocalUsageReport>) {
        let height = r.height() * 0.51;
        self.chart(
            ui,
            area(r.left(), r.top(), r.width(), height),
            h,
            self.source,
        );
        let Some(history) = h else { return };
        let y = r.top() + height + 36.;
        let x = r.left();
        bold(ui.painter(), x, y, "Local usage by provider", 19., TEXT);
        label(
            ui.painter(),
            x + 254.,
            y,
            "Select a provider to isolate its history",
            14.,
            SOFT,
        );
        let list = Rect::from_min_max(pos2(x, y + 30.), r.max);
        box_fill(ui.painter(), list, 14, PANEL);
        let mut child = ui.new_child(UiBuilder::new().max_rect(list.shrink(8.)));
        child.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .id_salt("providers")
            .show(&mut child, |ui| {
                for (i, source) in history.providers.iter().enumerate() {
                    let (row, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 62.), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.source = (self.source != Some(i)).then_some(i);
                    }
                    let p = ui.painter();
                    let y = row.center().y;
                    let selected = self.source == Some(i);
                    if selected || resp.hovered() {
                        p.rect_filled(row, 9, HOVER);
                    }
                    if let Some(provider) = source.provider {
                        provider_icons::paint_provider_badge(
                            ui,
                            provider,
                            area(x + 24., y - 17., 34., 34.),
                            9.into(),
                        );
                    }
                    let p = ui.painter();
                    bold(
                        p,
                        x + 72.,
                        y,
                        &source.display_name,
                        15.,
                        if selected { PEACH } else { TEXT },
                    );
                    for (frac, name, number) in [
                        (0.32, "Today", money(source.today_cost_usd)),
                        (0.49, "Last 7 days", money(source.week_cost_usd)),
                        (0.66, "Month to date", money(source.month_cost_usd)),
                        (0.83, "Sessions today", source.today_sessions.to_string()),
                    ] {
                        let left = x + list.width() * frac;
                        label(p, left, y - 10., name, 12., SOFT);
                        bold(p, left, y + 10., number, 15., TEXT);
                    }
                }
            });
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
        for j in 0..40 {
            let t = j as f32 / 40.;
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
    p.add(Shape::line(
        path.clone(),
        Stroke::new(8., color.gamma_multiply(0.06)),
    ));
    p.add(Shape::line(path, Stroke::new(2.75, color)));
}
