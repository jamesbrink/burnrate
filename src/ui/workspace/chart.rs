use super::*;
use chrono::Datelike;
use history::{Provider, Usage};

impl Provider {
    pub(super) fn color(&self) -> Color32 {
        use models::ProviderKind::*;
        match self.provider {
            Some(ClaudeCode) => palette().peach,
            Some(Codex) => palette().mint,
            Some(Omp) => rgb(255, 105, 158),
            Some(Pi) => rgb(156, 147, 255),
            Some(p) => theme::provider_accent(p).lerp_to_gamma(palette().text, 0.25),
            None => match self.display_name.as_str() {
                "Cursor" => rgb(132, 195, 255),
                "Goose" => palette().gold,
                "Zed" => rgb(105, 220, 245),
                "Kilo" | "Kilo Code" => rgb(222, 203, 101),
                "Droid" | "Factory Droid" => rgb(239, 136, 99),
                "Kiro" => rgb(192, 147, 249),
                "Vibe" | "Mistral Vibe" => rgb(249, 167, 210),
                "Crush" => rgb(236, 135, 150),
                "OpenHands" => rgb(94, 234, 212),
                "Qwen Code" => rgb(217, 119, 242),
                "Continue" => rgb(251, 181, 116),
                "Aider" => rgb(134, 239, 172),
                _ => palette().soft,
            },
        }
    }
}

impl Workspace {
    fn history_placeholder(&mut self, ui: &Ui, r: Rect) {
        let c = r.center();
        let p = ui.painter();
        let (title, hint, button) = match self.history_state {
            HistoryState::Paused => (
                "Local insights are off",
                "Turn on Sync local history in General to see usage.",
                Some(("Open Settings", Action::HistorySettings)),
            ),
            HistoryState::Reading if !self.syncing => (
                "Reading local history…",
                "Loading sessions from the local index.",
                None,
            ),
            _ if self.syncing => (
                "Syncing local history…",
                "Your usage will appear here automatically.",
                None,
            ),
            HistoryState::Failed => (
                "Couldn’t read local history",
                "Check that the Scriber index is accessible, then try again.",
                Some(("Try again", Action::RetryHistory)),
            ),
            _ => (
                "No sessions yet",
                "Usage will appear here after your first local session.",
                Some(("Sync now", Action::RetryHistory)),
            ),
        };
        let y = c.y - if button.is_some() { 38. } else { 12. };
        if button.is_none() {
            crate::ui::widgets::paint_throttled_spinner(
                ui,
                Rect::from_center_size(pos2(c.x, y - 35.), Vec2::splat(22.)),
                palette().peach,
            );
        }
        p.text(
            pos2(c.x, y),
            Align2::CENTER_CENTER,
            title,
            strong(18.),
            palette().text,
        );
        centered(p, pos2(c.x, y + 28.), hint, 14., palette().soft);
        if let Some((label, action)) = button
            && manage::button(ui, area(c.x - 72., y + 55., 144., 34.), label, true)
        {
            self.action = Some(action);
        }
    }

    pub(super) fn chart(&mut self, ui: &Ui, r: Rect, h: Option<&History>, source: Option<usize>) {
        let p = ui.painter();
        box_fill(p, r, 16, palette().panel);
        let Some(history) = h.filter(|h| !h.providers.is_empty()) else {
            self.history_placeholder(ui, r);
            return;
        };
        let series = history.series(source);
        let x = r.left() + 22.;
        let y = r.top() + 30.;
        let wide = r.width() > 620.;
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
            (false, true) => "Estimated API equivalent",
            _ => "API equivalent",
        };
        let head = bold(p, x, y, title, 16., palette().text);
        let active_host_label: Option<String> = self.host_filter.as_deref().map(|raw| {
            history
                .hosts
                .iter()
                .find(|host| host.raw_host == raw)
                .map_or_else(
                    || {
                        if raw.is_empty() {
                            history.local_host.clone()
                        } else {
                            raw.to_string()
                        }
                    },
                    |host| host.display_name.clone(),
                )
        });
        let mut chip_inline = false;
        if let Some(ref host_label) = active_host_label {
            let max_chip_w = (r.right() - 376. - (head.right() + 12.)).min(150.);
            if max_chip_w >= 64. {
                chip_inline = true;
                if paint_host_chip(ui, p, head.right() + 10., y, max_chip_w, host_label) {
                    self.host_filter = None;
                    self.details.invalidate();
                    self.request_history(ui.ctx());
                    ui.ctx().request_repaint();
                }
            }
        }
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
        let sessions = self.sessions;
        let value = |u: &Usage| {
            if sessions {
                u.sessions as f64
            } else {
                u.cost_usd
            }
        };
        let display = |v: f64| {
            if sessions {
                format!("{v:.0}")
            } else {
                money(v)
            }
        };
        let total = value(&history.total(period, series));
        let color = source.map_or(palette().peach, |i| history.providers[i].color());
        let mut end = bold(
            p,
            x,
            y + 44.,
            display(total),
            if wide { 35. } else { 30. },
            palette().text,
        )
        .right();
        let edge = r.right() - 22.;
        let updating = self.syncing || self.pending.is_some();
        let custom = matches!(period, Period::Custom(..));
        let kpi_right = if custom {
            edge - if updating { 256. } else { 234. }
        } else if updating {
            edge - 185.
        } else {
            edge
        };
        // At narrow widths (e.g. 980x650), render the active host filter chip on
        // the KPI row right after the total so the user always sees and can clear it.
        if !chip_inline && let Some(ref host_label) = active_host_label {
            let max_chip_w = (kpi_right - (end + 12.)).min(150.);
            if max_chip_w >= 56. {
                let (clicked, chip_right) =
                    paint_host_chip_with_right(ui, p, end + 12., y + 44., max_chip_w, host_label);
                end = chip_right;
                if clicked {
                    self.host_filter = None;
                    self.details.invalidate();
                    self.request_history(ui.ctx());
                    ui.ctx().request_repaint();
                }
            }
        }
        let hint = if period == Period::All && series.undated.sessions > 0 {
            format!(
                "{} undated sessions included in the total only",
                series.undated.sessions
            )
        } else {
            "Local sessions by latest activity date. API pricing estimates exclude subscription fees and may differ from billed amounts.".into()
        };
        ui.interact(head, ui.make_persistent_id("basis"), Sense::hover())
            .on_hover_text(hint);
        if updating {
            let x = if custom { edge - 244. } else { edge - 8. };
            crate::ui::widgets::paint_throttled_spinner(
                ui,
                Rect::from_center_size(pos2(x, y + 45.), Vec2::splat(15.)),
                palette().peach,
            );
        }
        if !custom && updating {
            right(
                p,
                edge - 24.,
                y + 45.,
                "Syncing local history…",
                13.,
                palette().soft,
            );
        } else if !custom && self.history_state == HistoryState::Failed {
            right(
                p,
                edge,
                y + 45.,
                "Showing saved history · Refresh to retry",
                13.,
                palette().gold,
            );
        } else if custom {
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
                if edge - end > 125. {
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
                        palette().soft,
                    );
                }
            } else if current.start >= n {
                let prev = value(&history.total(
                    Period::Custom(
                        history.date(current.start - n),
                        history.date(current.start - 1),
                    ),
                    series,
                ));
                if prev > 0. && edge - end > 92. {
                    let delta = 100. * (total - prev) / prev;
                    let tint = if delta < 0. {
                        palette().mint
                    } else {
                        palette().peach
                    };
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
                            palette().soft,
                        );
                    }
                }
            }
            if (period != Period::All && edge - end > 215.) || edge - end > 348. {
                right(p, edge, y + 45., "Drag to zoom", 13., palette().soft);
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
            right(
                p,
                graph.left() - 12.,
                y,
                format!("{prefix}{t}"),
                12.,
                palette().soft,
            );
            p.extend(Shape::dashed_line(
                &[pos2(graph.left(), y), pos2(graph.right(), y)],
                Stroke::new(1., palette().rule),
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
                palette().soft,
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
        let mut layers: Vec<_> = history
            .providers
            .iter()
            .enumerate()
            .filter(|(i, _)| source.is_none_or(|k| k == *i))
            .map(|(_, provider)| {
                (
                    provider,
                    visible
                        .slice(&provider.series.daily)
                        .iter()
                        .map(value)
                        .sum::<f64>(),
                )
            })
            .filter(|(_, sum)| *sum > 0.)
            .collect();
        layers.sort_by(|a, b| b.1.total_cmp(&a.1));
        if self.page == 0 && active_host_label.is_none() && head.right() + 45. < r.right() - 374. {
            let mut left = head.right() + 15.;
            let edge = r.right() - 374.;
            for (i, (provider, _)) in layers.iter().enumerate() {
                let name = match provider.provider {
                    Some(models::ProviderKind::ClaudeCode) => "Claude",
                    _ => provider.display_name.as_str(),
                };
                let text = p.layout_no_wrap(name.into(), FontId::proportional(12.), palette().soft);
                if left + text.size().x + 34. > edge {
                    label(
                        p,
                        left,
                        y,
                        format!("+{}", layers.len() - i),
                        12.,
                        palette().soft,
                    );
                    break;
                }
                p.circle_filled(pos2(left + 3., y), 3.5, provider.color());
                let width = text.size().x;
                p.galley(
                    pos2(left + 11., y - text.size().y * 0.5),
                    text,
                    palette().soft,
                );
                left += width + 22.;
            }
        }
        let ink = layers.first().map_or(color, |v| v.0.color());
        if layers.len() <= 1 && points.len() > 1 {
            area_curve(p, &points, graph.bottom(), ink);
        } else {
            // Draw smaller series at the baseline so the largest series traces
            // the total. Use shared boundaries to avoid gaps between bands.
            let mut base: Vec<_> = points.iter().map(|pt| pos2(pt.x, graph.bottom())).collect();
            let mut lower = curve(&base);
            for (provider, _) in layers.iter().rev() {
                let tint = provider.color();
                for (pt, u) in base.iter_mut().zip(visible.slice(&provider.series.daily)) {
                    pt.y -= graph.height() * (value(u) / (3. * step)) as f32;
                }
                if base.len() == 1 {
                    p.rect_filled(
                        area(base[0].x - 10., base[0].y, 20., lower[0].y - base[0].y),
                        2,
                        tint.gamma_multiply(0.75),
                    );
                    lower[0] = base[0];
                    continue;
                }
                let mut upper = curve(&base);
                let mut mesh = Mesh::default();
                for (j, (a, b)) in upper.iter_mut().zip(&lower).enumerate() {
                    a.y = a.y.min(b.y);
                    mesh.colored_vertex(*a, tint.gamma_multiply(0.52));
                    mesh.colored_vertex(*b, tint.gamma_multiply(0.14));
                    if j > 0 {
                        let k = j as u32 * 2;
                        mesh.add_triangle(k - 2, k - 1, k);
                        mesh.add_triangle(k, k - 1, k + 1);
                    }
                }
                p.add(Shape::mesh(mesh));
                // Do not stroke the empty portions of a series over another.
                for (a, b) in upper.windows(2).zip(lower.windows(2)) {
                    if a[0].y < b[0].y - 0.2 || a[1].y < b[1].y - 0.2 {
                        p.line_segment(
                            [a[0], a[1]],
                            Stroke::new(if points.len() < 90 { 2.25 } else { 1.25 }, tint),
                        );
                    }
                }
                lower = upper;
            }
        }
        if points.len() <= 20 {
            for pt in &points {
                p.circle_filled(*pt, 3.7, ink);
                p.circle_filled(*pt, 1.95, palette().panel);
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
                palette().soft,
            );
            let mut rows: Vec<_> = layers
                .iter()
                .map(|(v, _)| (*v, value(&v.series.daily[index])))
                .filter(|(_, v)| *v > 0.)
                .collect();
            rows.sort_by(|a, b| b.1.total_cmp(&a.1));
            let width = 217.;
            let limit = (((graph.height() + 22. - 34.) / 20.).floor() as usize).clamp(1, 4);
            let height = 34. + rows.len().min(limit) as f32 * 20.;
            let left = if focus.x < graph.center().x {
                focus.x + 14.
            } else {
                focus.x - 14. - width
            };
            let tip = area(left.clamp(x, edge - width), graph.top(), width, height);
            box_fill(p, tip, 10, palette().bg);
            label(
                p,
                tip.left() + 12.,
                tip.top() + 16.,
                history.date(index).format("%b %-d, %Y"),
                12.,
                palette().soft,
            );
            right(
                p,
                tip.right() - 12.,
                tip.top() + 16.,
                display(values[index - visible.start]),
                13.,
                palette().text,
            );
            for (i, (v, n)) in rows.iter().take(limit).enumerate() {
                let y = tip.top() + 37. + 20. * i as f32;
                let grouped = i + 1 == limit && rows.len() > limit;
                let c = if grouped { palette().soft } else { v.color() };
                p.circle_filled(pos2(tip.left() + 15., y), 3.5, c);
                label(
                    p,
                    tip.left() + 26.,
                    y,
                    if grouped { "Other" } else { &v.display_name },
                    12.,
                    palette().text,
                );
                right(
                    p,
                    tip.right() - 12.,
                    y,
                    display(if grouped {
                        rows[i..].iter().map(|r| r.1).sum()
                    } else {
                        *n
                    }),
                    12.,
                    c,
                );
            }
        }
        p.circle_filled(focus, 11., ink.gamma_multiply(0.15));
        p.circle_filled(focus, 5.5, ink);
        p.circle_filled(focus, 3., palette().panel);
    }
    pub(super) fn insights(&mut self, ui: &mut Ui, r: Rect, h: Option<&History>) {
        if self.details.detail(ui, r, h) {
            return;
        }
        let height = (r.height() * 0.48).clamp(270., 380.);
        if h.is_none_or(|h| h.providers.is_empty()) {
            self.chart(ui, area(r.left(), r.top(), r.width(), height), h, None);
            return;
        }
        let side = (r.width() * 0.35).clamp(335., 476.);
        let x = r.right() - side;
        let panel = area(x, r.top(), side, height);
        box_fill(ui.painter(), panel, 16, palette().panel);
        let y = r.top() + 30.;
        let multi_host = h.is_some_and(|history| history.hosts.len() > 1);
        if multi_host {
            // Use the Providers | Hosts toggle as the side-panel header so title,
            // toggle, and date caption never collide at 980x650.
            self.side_mode = segment(
                ui,
                area(x + 14., y - 16., 164., 32.),
                "insights-side-mode",
                &["Providers", "Hosts"],
                self.side_mode.min(1),
            );
        } else {
            self.side_mode = 0;
            bold(ui.painter(), x + 20., y, "Providers", 17., palette().text);
        }

        if let Some(history) = h {
            let period = self.brush.preview(history);
            let caption_left = if multi_host { x + 186. } else { x + 112. };
            let caption_max_w = (r.right() - 18. - caption_left).max(40.);
            let mut cap_job = egui::text::LayoutJob::simple_singleline(
                history.caption(period),
                FontId::proportional(12.5),
                palette().soft,
            );
            cap_job.wrap = egui::text::TextWrapping::truncate_at_width(caption_max_w);
            let cap_galley = ui.painter().layout_job(cap_job);
            ui.painter().galley(
                pos2(
                    r.right() - 18. - cap_galley.size().x,
                    y - cap_galley.size().y * 0.5,
                ),
                cap_galley,
                palette().soft,
            );

            let list = Rect::from_min_max(panel.min + vec2(9., 53.), panel.max - vec2(9., 9.));
            if multi_host && self.side_mode == 1 {
                let mut host_rows: Vec<(Option<usize>, Usage)> = history
                    .hosts
                    .iter()
                    .enumerate()
                    .map(|(i, host)| (Some(i), history.total(period, &host.series)))
                    .collect();
                host_rows.sort_by(|a, b| {
                    if self.sessions {
                        b.1.sessions.cmp(&a.1.sessions)
                    } else {
                        b.1.cost_usd.total_cmp(&a.1.cost_usd)
                    }
                });
                let all_hosts_total = history.total(period, &history.all_hosts);
                host_rows.insert(0, (None, all_hosts_total));
                accounts::scroll(ui, list, "hosts-list", |ui| {
                    for (host_idx, usage) in host_rows {
                        let entry = host_idx.map(|i| &history.hosts[i]);
                        let (r, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), (list.height() / 5.).clamp(43., 58.)),
                            Sense::click(),
                        );
                        focus_row(ui, &resp);
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                        let target_filter = entry.map(|e| e.raw_host.clone());
                        let selected = self.host_filter == target_filter;
                        if resp.clicked() && !selected {
                            self.host_filter = target_filter;
                            self.details.invalidate();
                            self.request_history(ui.ctx());
                            ui.ctx().request_repaint();
                        }
                        let y = r.center().y;
                        let name = entry.map_or("All hosts", |e| e.display_name.as_str());
                        resp.widget_info(|| {
                            WidgetInfo::selected(Role::Button, true, selected, name)
                        });
                        let swatch = match entry {
                            None => palette().peach,
                            Some(e) if e.is_local => palette().mint,
                            Some(_) => rgb(132, 195, 255),
                        };
                        if selected || resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                9,
                                if selected {
                                    swatch.gamma_multiply(0.13)
                                } else {
                                    palette().hover
                                },
                            );
                        }
                        if entry.is_some() {
                            ui.painter()
                                .rect_filled(area(x + 11., y - 9., 3., 18.), 2, swatch);
                        }
                        ui.painter().circle_filled(pos2(x + 30., y), 5., swatch);
                        let c = if selected { swatch } else { palette().text };
                        let value_text = if self.sessions {
                            format!("{} sessions", usage.sessions)
                        } else {
                            money(usage.cost_usd)
                        };
                        let value_galley =
                            ui.painter()
                                .layout_no_wrap(value_text, FontId::proportional(14.), c);
                        let name_max_w =
                            (r.right() - 22. - value_galley.size().x - (x + 48.)).max(40.);
                        let label_text = if entry.is_some_and(|e| e.is_local) {
                            format!("{name} (local)")
                        } else {
                            name.to_string()
                        };
                        let mut name_job =
                            egui::text::LayoutJob::simple_singleline(label_text, strong(14.), c);
                        name_job.wrap = egui::text::TextWrapping::truncate_at_width(name_max_w);
                        let name_galley = ui.painter().layout_job(name_job);
                        ui.painter().galley(
                            pos2(x + 48., y - name_galley.size().y * 0.5),
                            name_galley,
                            c,
                        );
                        ui.painter().galley(
                            pos2(
                                r.right() - 13. - value_galley.size().x,
                                y - value_galley.size().y * 0.5,
                            ),
                            value_galley,
                            c,
                        );
                    }
                });
            } else {
                let mut totals: Vec<_> = history
                    .providers
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (Some(i), history.total(period, &v.series)))
                    .collect();
                totals.sort_by(|a, b| {
                    if self.sessions {
                        b.1.sessions.cmp(&a.1.sessions)
                    } else {
                        b.1.cost_usd.total_cmp(&a.1.cost_usd)
                    }
                });
                totals.retain(|(i, u)| u.sessions > 0 || *i == self.source);
                totals.insert(0, (None, history.total(period, &history.combined)));
                accounts::scroll(ui, list, "providers", |ui| {
                    for (index, usage) in totals {
                        let source = index.map(|i| &history.providers[i]);
                        let (r, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), (list.height() / 5.).clamp(43., 58.)),
                            Sense::click(),
                        );
                        focus_row(ui, &resp);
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
                        let swatch = source.map_or(palette().peach, Provider::color);
                        if selected || resp.hovered() {
                            ui.painter().rect_filled(
                                r,
                                9,
                                if selected {
                                    swatch.gamma_multiply(0.13)
                                } else {
                                    palette().hover
                                },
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
                            glyph(ui.painter(), pos2(x + 34., y), 0, palette().soft);
                        }
                        let c = if selected { swatch } else { palette().text };
                        if source.is_some() {
                            ui.painter()
                                .rect_filled(area(x + 11., y - 9., 3., 18.), 2, swatch);
                        }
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
            }
            let strip = area(r.left(), panel.bottom() + 12., r.width(), 56.);
            let p = ui.painter();
            box_fill(p, strip, 12, palette().panel);
            let t = history.total(period, history.series(self.source));
            for (i, (name, n)) in [
                "Input tokens",
                "Output tokens",
                "Cache reads",
                "Cache writes",
            ]
            .into_iter()
            .zip(t.tokens)
            .enumerate()
            {
                let cell = area(
                    strip.left() + strip.width() * i as f32 / 4.,
                    strip.top(),
                    strip.width() / 4.,
                    strip.height(),
                );
                let y = cell.center().y;
                if i > 0 {
                    line(
                        p,
                        pos2(cell.left(), y - 12.),
                        pos2(cell.left(), y + 12.),
                        palette().rule,
                    );
                }
                label(p, cell.left() + 20., y, name, 13., palette().soft);
                let text = if i == 3 {
                    breakdown::writes(n, t.coverage)
                } else if t.tokens == [0; 4] {
                    "—".into()
                } else {
                    breakdown::tokens(n)
                };
                let size = if text.len() > 9 && cell.width() < 255. {
                    14.
                } else {
                    18.
                };
                let galley = p.layout_no_wrap(text, strong(size), palette().text);
                p.galley(
                    pos2(
                        cell.right() - 20. - galley.size().x,
                        y - galley.size().y / 2.,
                    ),
                    galley,
                    palette().text,
                );
                if t.tokens != [0; 4] {
                    ui.interact(cell, ui.make_persistent_id(("token", i)), Sense::hover())
                        .on_hover_text(if i == 3 {
                            format!(
                                "{name} · {}\n{}",
                                breakdown::writes(n, t.coverage),
                                breakdown::WRITE_NOTE
                            )
                        } else {
                            format!("{name} · {n}")
                        });
                }
            }
            let bottom = Rect::from_min_max(pos2(r.left(), strip.bottom() + 12.), r.max);
            if self.brush.active() {
                box_fill(ui.painter(), bottom, 14, palette().panel);
                bold(
                    ui.painter(),
                    bottom.left() + 22.,
                    bottom.top() + 30.,
                    history.caption(period),
                    17.,
                    palette().text,
                );
                centered(
                    ui.painter(),
                    bottom.center(),
                    "Release to update the breakdown",
                    15.,
                    palette().soft,
                );
            } else {
                breakdown::show(
                    ui,
                    bottom,
                    history,
                    self.source,
                    self.host_filter.as_deref(),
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

fn paint_host_chip(
    ui: &Ui,
    p: &Painter,
    left: f32,
    center_y: f32,
    max_w: f32,
    host_label: &str,
) -> bool {
    paint_host_chip_with_right(ui, p, left, center_y, max_w, host_label).0
}

fn paint_host_chip_with_right(
    ui: &Ui,
    p: &Painter,
    left: f32,
    center_y: f32,
    max_w: f32,
    host_label: &str,
) -> (bool, f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        host_label.to_owned(),
        strong(12.),
        palette().mint,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((max_w - 28.).max(24.));
    let galley = p.layout_job(job);
    let chip_w = (galley.size().x + 28.).min(max_w);
    let chip = area(left, center_y - 12., chip_w, 24.);
    let resp = click(ui, chip, "clear-host-filter").on_hover_text(format!(
        "Filtered to host {host_label} — click to show all hosts"
    ));
    resp.widget_info(|| {
        WidgetInfo::labeled(
            Role::Button,
            true,
            format!("Clear host filter {host_label}"),
        )
    });
    p.rect_filled(
        chip,
        7,
        palette()
            .mint
            .gamma_multiply(if resp.hovered() { 0.24 } else { 0.14 }),
    );
    p.galley(
        pos2(chip.left() + 8., chip.center().y - galley.size().y * 0.5),
        galley,
        palette().mint,
    );
    glyph(p, chip.right_center() - vec2(11., 0.), 6, palette().mint);
    (resp.clicked(), chip.right())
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
    fn compact_and_wide_charts_handle_one_day_and_long_histories() {
        let ctx = Context::default();
        let first = chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let providers = [
            models::ProviderKind::ClaudeCode,
            models::ProviderKind::Codex,
            models::ProviderKind::Omp,
            models::ProviderKind::Pi,
        ]
        .into_iter()
        .map(|p| {
            let mut series = history::Series::default();
            series.daily.resize(
                600,
                Usage {
                    cost_usd: 230.,
                    sessions: 2,
                    ..Default::default()
                },
            );
            Provider {
                provider: Some(p),
                display_name: p.display_name().into(),
                ids: vec![],
                series,
            }
        })
        .collect();
        let mut combined = history::Series::default();
        combined.daily.resize(
            600,
            Usage {
                cost_usd: 920.,
                sessions: 8,
                ..Default::default()
            },
        );
        let history = History {
            first,
            local_host: "local".into(),
            host_filter: None,
            hosts: vec![],
            all_hosts: history::Series::default(),
            providers,
            combined,
        };
        let mut preview = Workspace::default();
        for w in [551., 764., 1178.] {
            for period in [Period::Week, Period::All, Period::Custom(first, first)] {
                preview.brush.period = period;
                let mut out = ctx.run_ui(
                    RawInput {
                        events: vec![Event::PointerMoved(pos2(150., 150.))],
                        ..Default::default()
                    },
                    |ui| {
                        preview.chart(ui, area(0., 0., w, 252.), Some(&history), None);
                    },
                );
                out.textures_delta.clear();
                for shape in out.shapes {
                    if let Shape::Text(t) = shape.shape {
                        let rect = t.visual_bounding_rect();
                        assert!(rect.left() >= 0. && rect.right() <= w, "{rect:?} at {w}");
                    }
                }
            }
        }
    }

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

    #[test]
    fn multihost_insights_renders_host_chip_and_side_panel_without_overflow_at_980x650() {
        let ctx = Context::default();
        let first = chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let make_series = || {
            let mut s = history::Series::default();
            s.daily.resize(
                45,
                Usage {
                    cost_usd: 14.5,
                    sessions: 3,
                    ..Default::default()
                },
            );
            s
        };
        let history = History {
            first,
            local_host: "macbook-pro".into(),
            host_filter: Some("hal9000-gpu-cluster-node".into()),
            hosts: vec![
                history::HostSeries {
                    raw_host: String::new(),
                    display_name: "macbook-pro".into(),
                    is_local: true,
                    series: make_series(),
                },
                history::HostSeries {
                    raw_host: "hal9000-gpu-cluster-node".into(),
                    display_name: "hal9000-gpu-cluster-node".into(),
                    is_local: false,
                    series: make_series(),
                },
            ],
            all_hosts: make_series(),
            providers: vec![Provider {
                provider: Some(models::ProviderKind::Codex),
                display_name: "Codex".into(),
                ids: vec!["codex".into()],
                series: make_series(),
            }],
            combined: make_series(),
        };
        let mut preview = Workspace {
            host_filter: Some("hal9000-gpu-cluster-node".into()),
            ..Workspace::default()
        };
        // Minimum window content area (~936x580 at 980x650) across both side panel modes.
        let w = 936.;
        let h = 580.;
        for side_mode in [0, 1] {
            preview.side_mode = side_mode;
            let mut out = ctx.run_ui(RawInput::default(), |ui| {
                preview.insights(ui, area(0., 0., w, h), Some(&history));
            });
            out.textures_delta.clear();
            let mut saw_host_chip_or_row = false;
            for shape in out.shapes {
                if let Shape::Text(t) = shape.shape {
                    let rect = t.visual_bounding_rect();
                    assert!(
                        rect.left() >= 0. && rect.right() <= w + 0.5,
                        "text {:?} overflowed at 980x650 (side_mode={side_mode}): {rect:?}",
                        t.galley.text()
                    );
                    if t.galley.text().contains("hal9000") {
                        saw_host_chip_or_row = true;
                    }
                }
            }
            assert!(
                saw_host_chip_or_row,
                "active host filter chip/row must be visible at 980x650 (side_mode={side_mode})"
            );
        }
    }
}
