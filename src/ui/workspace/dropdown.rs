use super::*;
use accounts::{meter, reading, scroll, tint, until};
#[derive(Default)]
pub(super) struct Dropdown {
    pub(super) filter: usize,
    pub(super) expanded: Option<String>,
    pub compact: bool,
}
impl Dropdown {
    pub fn contents(
        &mut self,
        ui: &mut Ui,
        accounts: &[Entry],
        history: Option<&History>,
        busy: bool,
        update: bool,
    ) -> Option<HudAction> {
        let mut action = None;
        let r = ui.max_rect();
        let p = ui.painter().clone();
        box_fill(&p, r, 18, palette().bar);
        let x = 19.;
        let w = r.width() - 2. * x;
        logo(ui, pos2(x + 13., 29.), 34.);
        bold(&p, x + 38., 29., "Burnrate", 19., palette().text);

        if update && manage::button(ui, area(r.right() - 280., 14., 62., 30.), "Update", true) {
            return Some(HudAction::OpenUpdates);
        }
        if manage::button(ui, area(r.right() - 212., 14., 68., 30.), "Compact", false) {
            return Some(HudAction::SetCompact(true));
        }
        for (offset, kind, name, act) in [
            (138., 0, "Open dashboard", HudAction::OpenDashboard),
            (106., 7, "Manage accounts", HudAction::OpenAccounts),
            (74., 8, "Settings", HudAction::OpenSettings),
        ] {
            let r = area(r.right() - offset, 14., 30., 30.);
            let resp = click(ui, r, ("dropdown-header", name));
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            if resp.hovered() {
                p.rect_filled(r, 8, palette().hover);
            }
            glyph(&p, r.center(), kind, palette().soft);
            if resp.clicked() {
                return Some(act);
            }
            resp.on_hover_text(name);
        }
        let reload = area(r.right() - 42., 14., 30., 30.);
        let resp =
            click(ui, reload, "reload-dropdown").on_hover_text("Refresh usage except billable AWS");
        if resp.hovered() {
            p.rect_filled(reload, 8, palette().hover);
        }
        glyph(&p, reload.center(), 3, palette().soft);
        if resp.clicked() && !busy {
            action = Some(HudAction::RefreshAllFree);
        }
        let footer = r.bottom() - 30.;
        let open = area(x, footer - 17., w, 34.);
        let resp = click(ui, open, "dashboard");
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Open dashboard"));
        box_fill(
            &p,
            open,
            9,
            if resp.hovered() {
                palette().rule
            } else {
                palette().hover
            },
        );
        label(&p, x + 14., footer, "Open dashboard", 14., palette().text);
        if let Some(h) = history.filter(|h| !h.providers.is_empty()) {
            right(
                &p,
                open.right() - 36.,
                footer,
                format!(
                    "7d API equiv.   {}",
                    money(h.total(Period::Week, &h.combined).cost_usd)
                ),
                12.,
                palette().soft,
            );
        }
        glyph(&p, open.right_center() - vec2(18., 0.), 4, palette().soft);
        if resp.clicked() {
            return Some(HudAction::OpenDashboard);
        }
        let mut top = 56.;
        let now = Utc::now();
        let quotas = accounts
            .iter()
            .enumerate()
            .filter(|(_, e)| e.account.enabled && e.category() == 1);
        let next = quotas
            .clone()
            .flat_map(|(i, e)| {
                e.buckets()
                    .iter()
                    .filter_map(move |b| Some((b.reset_at?, i, e, b)))
            })
            .filter(|(t, ..)| *t > now)
            .min_by_key(|v| v.0);
        if r.height() >= 440.
            && let Some((time, index, e, b)) = next
        {
            let band = area(x, top, w, 86.);
            let resp = click(ui, band, "next-reset");
            resp.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Button,
                    true,
                    format!(
                        "Next reset, {}, {}, in {}",
                        e.account.label,
                        b.label,
                        until(time)
                    ),
                )
            });
            box_fill(
                &p,
                band,
                12,
                if resp.hovered() {
                    palette().hover
                } else {
                    palette().panel
                },
            );
            label(&p, x + 15., top + 21., "Next reset", 13., palette().soft);
            bold(
                &p,
                x + 15.,
                top + 51.,
                format!("in {}", until(time)),
                22.,
                palette().text,
            );
            let end = band.right() - 15.;
            let clip = p.with_clip_rect(area(x + 151., top, w - 161., 86.));
            right(
                &clip,
                end,
                top + 21.,
                format!("{}   ·   {}", e.account.label, b.label),
                13.,
                palette().text,
            );
            right(
                &clip,
                end,
                top + 44.,
                if b.unit == "%" {
                    format!("{} used", reading(b))
                } else {
                    reading(b)
                },
                13.,
                tint(Some(b.status)),
            );
            if notifications::bucket_used_pct(b).is_some() {
                meter(&p, end - 154., top + 64., 154., b);
            }
            if resp.clicked() {
                return Some(HudAction::OpenDetail(accounts[index].account.id.clone()));
            }
            top += 95.;
        }
        if r.height() >= 480.
            && let Some((_, e)) = quotas
                .filter(|(_, e)| e.account.provider == models::ProviderKind::Codex)
                .max_by_key(|(_, e)| e.banked())
        {
            let summary = area(x, top - 3., w, 27.);
            let resp = click(ui, summary, "banked-details");
            resp.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Button,
                    true,
                    format!("{} · {}", e.account.label, e.plan_info()),
                )
            });
            if resp.hovered() {
                p.rect_filled(summary, 6, palette().hover);
            }
            if resp.clicked() {
                return Some(HudAction::OpenDetail(e.account.id.clone()));
            }
            let caption = e.plan_info();
            let width = p
                .layout_no_wrap(caption.clone(), FontId::proportional(13.), palette().soft)
                .size()
                .x;
            let name = p.with_clip_rect(area(x, top - 3., (w - width - 16.).max(1.), 26.));
            label(
                &name,
                x + 6.,
                top + 10.,
                e.account.label.as_str(),
                13.,
                palette().text,
            );
            right(
                &p,
                x + w - 6.,
                top + 10.,
                caption,
                13.,
                if e.banked().unwrap_or(0) == 0 {
                    palette().soft
                } else {
                    palette().mint
                },
            );
            top += 32.;
        }
        let alerts = accounts.iter().filter(|e| e.priority() < 2).count();
        let old = self.filter;
        self.filter = segment_with_badges(
            ui,
            area(x, top, w, 34.),
            "quick-filter",
            &["All", "Alerts", "Quotas", "Cloud", "Local"],
            self.filter,
            &[(1, alerts)],
        );
        if old != self.filter {
            self.expanded = None;
        }
        let mut rows: Vec<_> = accounts
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.account.enabled
                    && match self.filter {
                        0 => true,
                        1 => e.priority() < 2,
                        i => e.category() == i - 1,
                    }
            })
            .collect();
        rows.sort_by_key(|(_, e)| {
            (
                e.category() != 1,
                e.priority(),
                std::cmp::Reverse(e.banked()),
            )
        });
        let list = Rect::from_min_max(pos2(10., top + 43.), pos2(r.right() - 10., footer - 27.));
        if rows.is_empty() {
            centered(&p, list.center(), "Nothing to show", 14., palette().soft);
        }
        scroll(ui, list, &format!("dropdown-{}", self.filter), |ui| {
            for (_, e) in rows {
                let (row, resp) = ui.allocate_exact_size(
                    vec2(
                        ui.available_width(),
                        (list.height() / (list.height() / 60.).round().max(1.)).clamp(53., 65.),
                    ),
                    Sense::click(),
                );
                focus_row(ui, &resp);
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.clicked() {
                    self.expanded = (self.expanded.as_ref() != Some(&e.account.id))
                        .then(|| e.account.id.clone());
                }
                let expanded = self.expanded.as_ref() == Some(&e.account.id);
                resp.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, expanded, e.accessible_name())
                });
                if expanded || resp.hovered() {
                    ui.painter().rect_filled(row, 9, palette().hover);
                }
                let y = row.center().y;
                e.badge(ui, x, y);
                let p = ui.painter();
                let color = tint(e.status());
                let right_edge = row.right() - 30.;
                let clip = p.with_clip_rect(area(x + 45., row.top(), w - 194., row.height()));
                bold(
                    &clip,
                    x + 46.,
                    y - 10.,
                    &e.account.label,
                    14.5,
                    palette().text,
                );
                if let Some(b) = e.primary() {
                    let caption = if let Some(t) = b.reset_at {
                        format!("{}   ·   {}", b.label, until(t))
                    } else {
                        b.label.clone()
                    };
                    label(&clip, x + 46., y + 11., caption, 12.5, palette().soft);
                    right(p, right_edge, y - 10., reading(b), 14., color);
                    if notifications::bucket_used_pct(b).is_some() {
                        meter(p, right_edge - 116., y + 11., 116., b);
                    } else {
                        right(
                            p,
                            right_edge,
                            y + 11.,
                            e.status().map_or("No data", |s| s.long_label()),
                            12.,
                            palette().soft,
                        );
                    }
                } else {
                    let sub_clip = p.with_clip_rect(area(
                        x + 45.,
                        row.top(),
                        (right_edge - (x + 45.) - 4.).max(1.),
                        row.height(),
                    ));
                    label(&sub_clip, x + 46., y + 11., e.error_subtitle(), 13., color);
                }
                let center = row.right_center() - vec2(13., 0.);
                if expanded {
                    for dx in [-4., 4.] {
                        line(
                            p,
                            center + vec2(dx, -2.),
                            center + vec2(0., 2.),
                            palette().soft,
                        );
                    }
                } else {
                    glyph(p, center, 4, palette().soft);
                }
                if expanded {
                    ui.colored_label(palette().mint, e.plan_info());
                    if let Some(note) = e.notice() {
                        ui.colored_label(palette().gold, note);
                    }
                    for b in e.buckets() {
                        let (sub, sub_resp) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
                        let y = sub.center().y;
                        let p = ui.painter();
                        let val_galley = p.layout_no_wrap(
                            reading(b),
                            FontId::proportional(13.),
                            tint(Some(b.status)),
                        );
                        let text_max_w =
                            (right_edge - val_galley.size().x - 10. - (x + 14.)).max(40.);
                        let mut label_job = egui::text::LayoutJob::simple_singleline(
                            b.label.clone(),
                            FontId::proportional(13.),
                            palette().text,
                        );
                        label_job.wrap = egui::text::TextWrapping::truncate_at_width(text_max_w);
                        let label_galley = p.layout_job(label_job);
                        let label_trunc = label_galley.text().contains('…');
                        p.galley(
                            pos2(x + 14., y - 8. - label_galley.size().y * 0.5),
                            label_galley,
                            palette().text,
                        );
                        let hint = b
                            .reset_at
                            .map(|t| {
                                t.with_timezone(&Local)
                                    .format("Resets %b %-d, %-I:%M %p")
                                    .to_string()
                            })
                            .or_else(|| {
                                b.id.starts_with("aws-")
                                    .then(|| {
                                        b.window
                                            .as_deref()
                                            .filter(|w| {
                                                !w.trim().is_empty()
                                                    && !w.eq_ignore_ascii_case("month-to-date")
                                            })
                                            .map(ToString::to_string)
                                    })
                                    .flatten()
                            })
                            .unwrap_or_else(|| "No scheduled reset".into());
                        let mut hint_job = egui::text::LayoutJob::simple_singleline(
                            hint.clone(),
                            FontId::proportional(12.),
                            palette().soft,
                        );
                        hint_job.wrap = egui::text::TextWrapping::truncate_at_width(text_max_w);
                        let hint_galley = p.layout_job(hint_job);
                        let hint_trunc = hint_galley.text().contains('…');
                        p.galley(
                            pos2(x + 14., y + 8. - hint_galley.size().y * 0.5),
                            hint_galley,
                            palette().soft,
                        );
                        p.galley(
                            pos2(
                                right_edge - val_galley.size().x,
                                y - val_galley.size().y * 0.5,
                            ),
                            val_galley,
                            tint(Some(b.status)),
                        );
                        if label_trunc || hint_trunc {
                            sub_resp.on_hover_text(format!("{}\n{hint}", b.label));
                        }
                    }
                    let (foot, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
                    if manage::button(
                        ui,
                        area(foot.right() - 100., foot.top(), 96., 28.),
                        "Details",
                        false,
                    ) {
                        action = Some(HudAction::OpenDetail(e.account.id.clone()));
                    }
                    if let Some(s) = &e.snapshot {
                        label(
                            ui.painter(),
                            x + 14.,
                            foot.center().y,
                            s.fetched_at
                                .with_timezone(&Local)
                                .format("Fetched %b %-d at %-I:%M %p"),
                            12.,
                            palette().soft,
                        );
                    }
                }
                if expanded && resp.clicked() {
                    ui.scroll_to_rect(
                        Rect::from_min_max(row.min, ui.min_rect().right_bottom()),
                        None,
                    );
                }
                let y = ui.cursor().top();
                line(ui.painter(), pos2(x, y), pos2(x + w, y), palette().rule);
            }
        });
        action
    }
}
