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
        if days.is_empty() {
            centered(p, r.center(), "No local sessions in this period", 15., SOFT);
            return;
        }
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
            centered(
                p,
                badge.center(),
                if delta > 9999. {
                    ">9999%".into()
                } else {
                    format!("{delta:+.1}%")
                },
                13.,
                color,
            );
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
                (focus.x - 84.).clamp(x, (r.right() - 190.).max(x)),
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
                format!("{} UTC    {}", date(index), display(values[index])),
                13.,
                TEXT,
            );
        }
        p.circle_filled(focus, 11., color.gamma_multiply(0.15));
        p.circle_filled(focus, 5.5, color);
        p.circle_filled(focus, 3., PANEL);
    }

    pub(super) fn insights(&mut self, ui: &mut Ui, r: Rect, h: Option<&LocalUsageReport>) {
        let height = (r.height() * 0.46).clamp(254., 366.);
        let side = (r.width() * 0.35).clamp(335., 476.);
        let x = r.right() - side;
        let panel = area(x, r.top(), side, height);
        box_fill(ui.painter(), panel, 16, PANEL);
        let y = r.top() + 30.;
        bold(ui.painter(), x + 20., y, "Providers", 17., TEXT);
        right(ui.painter(), r.right() - 22., y, "Month to date", 13., SOFT);
        if let Some(history) = h {
            let list = Rect::from_min_max(panel.min + vec2(9., 53.), panel.max - vec2(9., 9.));
            accounts::scroll(ui, list, "providers", |ui| {
                for i in 0..=history.providers.len() {
                    let index = i.checked_sub(1);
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
                        money(source.map_or(history.total_month_cost_usd, |s| s.month_cost_usd)),
                        14.,
                        c,
                    );
                }
            });
            let bottom = Rect::from_min_max(pos2(r.left(), panel.bottom() + 18.), r.max);
            breakdown::show(
                ui,
                bottom,
                history,
                self.source.and_then(|i| history.providers.get(i)),
                &mut self.breakdown_tab,
                &mut self.costs,
            );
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
