//! Preferences and account actions use the same validation and storage as the CLI.
use super::*;
use models::{AppSettings, ProviderKind as Kind, ThemePreference as ThemeChoice};

#[derive(Default)]
pub struct Manage {
    pub picker: bool,
    filter: usize,
    search: String,
    pub action: Option<Action>,
}
pub(super) fn button(ui: &Ui, r: Rect, name: &str, primary: bool) -> bool {
    let resp = click(ui, r, name);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let c = palette();
    ui.painter().rect_filled(
        r,
        9,
        if primary {
            if resp.hovered() {
                c.peach.lerp_to_gamma(c.text, 0.15)
            } else {
                c.peach
            }
        } else if resp.hovered() {
            c.control
        } else {
            c.hover
        },
    );
    centered(
        ui.painter(),
        r.center(),
        name,
        14.,
        if primary { c.panel } else { c.text },
    );
    resp.clicked()
}
fn switch(ui: &Ui, at: Pos2, name: &str, on: bool) -> bool {
    let c = palette();
    let r = Rect::from_center_size(at, vec2(40., 23.));
    let resp = click(ui, r, name);
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, name));
    ui.painter()
        .rect_filled(r, 12, if on { c.mint } else { c.control });
    ui.painter().circle_filled(
        at + vec2(if on { 8.5 } else { -8.5 }, 0.),
        9.,
        Color32::WHITE,
    );
    resp.clicked()
}

impl Manage {
    pub fn settings(&mut self, ui: &mut Ui, r: Rect, s: &AppSettings) {
        let mut next = s.clone();
        let mut changed = false;
        let c = palette();
        let p = ui.painter();
        let x = r.left();
        let y = r.top();
        bold(p, x, y + 20., "Settings", 24., c.text);

        if cfg!(feature = "updater")
            && button(
                ui,
                area(r.right() - 180., y + 3., 180., 34.),
                "Updates & version",
                false,
            )
        {
            self.action = Some(Action::Updates);
        }
        right(
            p,
            r.right() - if cfg!(feature = "updater") { 196. } else { 0. },
            y + 20.,
            concat!("Burnrate ", env!("CARGO_PKG_VERSION")),
            13.,
            c.soft,
        );
        let card = area(x, y + 55., r.width(), 151.);
        box_fill(p, card, 15, c.panel);
        bold(p, x + 22., y + 94., "Appearance", 17., c.text);
        label(p, x + 22., y + 122., "Dashboard and menu bar", 13., c.soft);

        for (i, choice) in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark]
            .into_iter()
            .enumerate()
        {
            let width = ((r.width() - 275.) / 3.).min(265.);
            let rect = area(
                r.right() - 20. - width * (3 - i) as f32,
                y + 72.,
                width - 10.,
                117.,
            );
            let resp = click(ui, rect, choice.label());
            let active = choice == s.theme;
            resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, choice.label()));
            p.rect_filled(
                rect,
                10,
                if active {
                    c.selected
                } else if resp.hovered() {
                    c.hover
                } else {
                    c.bg
                },
            );
            if active {
                p.rect_stroke(rect, 10, Stroke::new(1.5, c.peach), StrokeKind::Inside);
            }
            let sample = area(rect.center().x - 63., rect.top() + 12., 126., 65.);
            for side in 0..2 {
                let dark = i == 2 || i == 0 && side == 1;
                let paint = if dark {
                    rgb(35, 39, 47)
                } else {
                    rgb(250, 251, 254)
                };
                let clip = p.with_clip_rect(area(
                    sample.left() + side as f32 * 63.,
                    sample.top(),
                    63.,
                    65.,
                ));
                clip.rect_filled(sample, 6, paint);
                clip.rect_filled(
                    area(sample.left(), sample.top(), 126., 13.),
                    5,
                    if dark {
                        rgb(54, 59, 71)
                    } else {
                        rgb(219, 225, 234)
                    },
                );
                for k in 0..3 {
                    clip.circle_filled(
                        sample.min + vec2(8. + k as f32 * 6., 6.),
                        1.7,
                        rgb(149, 155, 167),
                    );
                }
                for (j, n) in [63., 90., 46.].iter().enumerate() {
                    clip.rect_filled(
                        area(
                            sample.left() + 10.,
                            sample.top() + 23. + j as f32 * 13.,
                            *n,
                            5.,
                        ),
                        3,
                        if j == 0 {
                            rgb(239, 136, 80)
                        } else if dark {
                            rgb(104, 113, 129)
                        } else {
                            rgb(184, 194, 211)
                        },
                    );
                }
            }
            centered(
                p,
                rect.center_bottom() - vec2(0., 20.),
                choice.label(),
                14.,
                if active { c.peach } else { c.text },
            );
            if resp.clicked() {
                next.theme = choice;
                changed = true;
            }
        }
        let gap = 16.;
        let w = (r.width() - gap) * 0.5;
        let height = (r.height() - 222.).min(316.);
        for (i, name) in ["Usage & startup", "Notifications"].iter().enumerate() {
            let b = area(x + i as f32 * (w + gap), y + 222., w, height);
            box_fill(p, b, 15, c.panel);
            bold(p, b.left() + 21., b.top() + 28., name, 17., c.text);
            let entries = if i == 0 {
                [
                    (
                        "Start in menu bar",
                        "Open the dashboard on demand",
                        s.start_in_tray,
                        &mut next.start_in_tray,
                    ),
                    (
                        "Local insights",
                        "Update usage history with Scriber",
                        s.local_insights,
                        &mut next.local_insights,
                    ),
                ]
            } else {
                [
                    (
                        "Desktop notifications",
                        "Warn when a usage limit is near",
                        s.notifications_enabled,
                        &mut next.notifications_enabled,
                    ),
                    (
                        "Account errors",
                        "Notify when a connection needs attention",
                        s.notify_on_errors,
                        &mut next.notify_on_errors,
                    ),
                ]
            };
            let step = (height - 54.) / 3.;
            for (j, (name, help, on, key)) in entries.into_iter().enumerate() {
                let y = b.top() + 50. + step * (j as f32 + 0.5);
                line(
                    p,
                    pos2(b.left() + 20., y - step / 2.),
                    pos2(b.right() - 20., y - step / 2.),
                    c.rule,
                );
                bold(p, b.left() + 21., y - 10., name, 14., c.text);
                label(p, b.left() + 21., y + 11., help, 12.5, c.soft);
                if switch(ui, pos2(b.right() - 42., y), name, on) {
                    *key = !on;
                    changed = true;
                }
            }
            let y = b.bottom() - step / 2. - 4.;
            line(
                p,
                pos2(b.left() + 20., y - step / 2.),
                pos2(b.right() - 20., y - step / 2.),
                c.rule,
            );
            let (options, active, key, label_text) = if i == 0 {
                (
                    ["1m", "5m", "15m", "30m"],
                    [60, 300, 900, 1800]
                        .iter()
                        .position(|v| *v == s.default_refresh_secs),
                    "--default-refresh",
                    "Quota refresh",
                )
            } else {
                (
                    ["70%", "80%", "90%", "95%"],
                    [70., 80., 90., 95.]
                        .iter()
                        .position(|v| *v == s.default_notification_threshold_pct),
                    "--notify-threshold",
                    "Alert at",
                )
            };
            bold(p, b.left() + 21., y, label_text, 14., c.text);
            let pick = segment(
                ui,
                area(b.right() - 237., y - 16., 217., 32.),
                key,
                &options,
                active.unwrap_or(4),
            );
            if pick < 4 && Some(pick) != active {
                if i == 0 {
                    next.default_refresh_secs = [60, 300, 900, 1800][pick];
                } else {
                    next.default_notification_threshold_pct = [70., 80., 90., 95.][pick];
                }
                changed = true;
            }
        }
        if changed {
            self.action = Some(Action::Settings(Box::new(next)));
        }
    }
    pub fn accounts(&mut self, ui: &mut Ui, r: Rect, entries: &[Entry]) {
        let c = palette();
        let p = ui.painter().clone();
        let y = r.top() + 20.;
        bold(&p, r.left(), y, "Accounts", 24., c.text);
        label(
            &p,
            r.left() + 132.,
            y + 2.,
            format!(
                "{} enabled   ·   {} total",
                entries.iter().filter(|e| e.account.enabled).count(),
                entries.len()
            ),
            14.,
            c.soft,
        );
        if button(
            ui,
            area(r.right() - 267., y - 18., 122., 36.),
            "Detect local",
            false,
        ) {
            self.action = Some(Action::Detect);
        }
        if button(
            ui,
            area(r.right() - 133., y - 18., 133., 36.),
            "+  Add account",
            true,
        ) {
            self.picker = true;
        }
        let y = y + 63.;
        self.filter = segment(
            ui,
            area(r.left(), y - 17., 450., 34.),
            "managed-filter",
            &["All", "Quotas", "Cloud & APIs", "Local", "Disabled"],
            self.filter,
        );
        let search = area(r.right() - 264., y - 17., 264., 34.);
        box_fill(&p, search, 9, c.panel);
        glyph(&p, search.left_center() + vec2(17., 0.), 5, c.soft);
        let input = ui.put(
            search.shrink2(vec2(32., 6.)),
            TextEdit::singleline(&mut self.search)
                .hint_text("Search accounts")
                .frame(Frame::NONE),
        );
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            input.request_focus();
        }
        if !self.picker && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.search.clear();
        }
        let card = Rect::from_min_max(pos2(r.left(), y + 32.), r.max);
        box_fill(&p, card, 14, c.panel);
        let x = |f: f32| card.left() + card.width() * f;
        for (f, t) in [
            (0., "Account"),
            (0.32, "Connection"),
            (0.53, "Refresh"),
            (0.72, "Status"),
        ] {
            label(&p, x(f) + 21., card.top() + 23., t, 13., c.soft);
        }
        line(
            &p,
            card.left_top() + vec2(1., 45.),
            card.right_top() + vec2(-1., 45.),
            c.rule,
        );
        let list = Rect::from_min_max(card.min + vec2(7., 46.), card.max - vec2(7., 7.));
        let query = self.search.trim().to_lowercase();
        let mut count = 0;
        accounts::scroll(
            ui,
            list,
            &format!("manage-{}-{}", self.filter, query),
            |ui| {
                for e in entries {
                    let a = &e.account;
                    if !(self.filter == 0
                        || self.filter == e.category()
                        || self.filter == 4 && !a.enabled)
                        || !format!("{} {}", a.label, a.provider.display_name())
                            .to_lowercase()
                            .contains(&query)
                    {
                        continue;
                    }
                    count += 1;
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 62.), Sense::click());
                    focus_row(ui, &resp);
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    resp.widget_info(|| {
                        WidgetInfo::labeled(Role::Button, true, format!("Edit {}", a.label))
                    });
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 8, c.hover);
                    }
                    let y = r.center().y;
                    e.badge(ui, r.left() + 10., y);
                    let p = ui.painter();
                    let clip =
                        |a, b| p.with_clip_rect(area(x(a), r.top(), x(b) - x(a) - 5., r.height()));
                    bold(&clip(0., 0.32), x(0.) + 62., y - 10., &a.label, 15., c.text);
                    label(
                        &clip(0., 0.32),
                        x(0.) + 62.,
                        y + 11.,
                        a.provider.display_name(),
                        12.,
                        c.soft,
                    );
                    label(
                        &clip(0.32, 0.53),
                        x(0.32) + 21.,
                        y,
                        if a.auto_detected {
                            "Auto-detected"
                        } else if a.has_secret {
                            "Saved credential"
                        } else if a.provider == Kind::Aws {
                            "AWS profile"
                        } else {
                            "Configured"
                        },
                        14.,
                        c.soft,
                    );
                    label(
                        &clip(0.53, 0.72),
                        x(0.53) + 21.,
                        y,
                        a.refresh_policy.label(),
                        14.,
                        c.soft,
                    );
                    let color = if a.enabled {
                        accounts::tint(e.status())
                    } else {
                        c.soft
                    };
                    let warning = a.enabled && e.priority() < 2;
                    let status_y = if warning { y - 9. } else { y };
                    if warning {
                        let reason = accounts::reason(e);
                        let text = ui.painter().layout_no_wrap(
                            reason.clone(),
                            FontId::proportional(12.),
                            c.soft,
                        );
                        let start = x(0.72) + 36.;
                        let available = r.right() - start - 76.;
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            reason.clone(),
                            FontId::proportional(12.),
                            c.soft,
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(available);
                        let text = if text.size().x > available {
                            p.layout_job(job)
                        } else {
                            text
                        };
                        p.galley(pos2(start, y + 11. - text.size().y / 2.), text, c.soft);
                        resp.clone().on_hover_text(reason);
                    }
                    p.circle_filled(pos2(x(0.72) + 24., status_y), 3.5, color);
                    label(
                        p,
                        x(0.72) + 36.,
                        status_y,
                        if a.enabled {
                            e.status().map_or("Enabled", |s| s.long_label())
                        } else {
                            "Disabled"
                        },
                        13.,
                        color,
                    );
                    right(p, r.right() - 36., y, "Edit", 13., c.soft);
                    glyph(p, r.right_center() - vec2(18., 0.), 4, c.soft);
                    if resp.clicked() {
                        self.action = Some(Action::Edit(a.id.clone()));
                    }
                }
            },
        );
        if count == 0 {
            centered(&p, list.center(), "No matching accounts", 15., c.soft);
        }
    }
    pub fn editor(&mut self, ui: &Ui, entries: &[Entry]) {
        if !self.picker {
            return;
        }
        let c = palette();
        let modal = Modal::new(Id::unique("manage-dialog"))
            .frame(
                Frame::NONE
                    .fill(c.panel)
                    .stroke(Stroke::new(1., c.rule))
                    .corner_radius(16)
                    .inner_margin(24),
            )
            .backdrop_color(Color32::from_black_alpha(145));
        let modal = modal.show(ui.ctx(), |ui| {
            let w = 674.;
            let name = "Choose a provider";
            let (head, _) = ui.allocate_exact_size(vec2(w, 42.), Sense::hover());
            bold(
                ui.painter(),
                head.left(),
                head.center().y,
                name,
                21.,
                c.text,
            );
            let exit = area(head.right() - 32., head.top() + 4., 32., 32.);
            let resp = click(ui, exit, "dismiss-editor");
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Close"));
            if resp.hovered() {
                ui.painter().rect_filled(exit, 8, c.hover);
            }
            glyph(ui.painter(), exit.center(), 6, c.soft);
            let close = resp.clicked();
            for (category, name) in [
                (models::ProviderCategory::QuotaHarness, "Quotas"),
                (models::ProviderCategory::CloudAndApi, "Cloud & APIs"),
                (models::ProviderCategory::LocalHarness, "Local history"),
            ] {
                ui.add_space(9.);
                ui.colored_label(c.soft, name);
                let choices: Vec<_> = Kind::ALL
                    .iter()
                    .copied()
                    .filter(|v| v.category() == category)
                    .collect();
                for row in choices.chunks(3) {
                    let (line, _) = ui.allocate_exact_size(vec2(w, 43.), Sense::hover());
                    for (j, &kind) in row.iter().enumerate() {
                        let r = area(line.left() + j as f32 * 227., line.top(), 220., 41.);
                        let resp = click(ui, r, kind.as_str());
                        resp.widget_info(|| {
                            WidgetInfo::labeled(Role::Button, true, kind.display_name())
                        });
                        box_fill(
                            ui.painter(),
                            r,
                            9,
                            if resp.hovered() { c.hover } else { c.bar },
                        );
                        provider_icons::paint_provider_badge(
                            ui,
                            kind,
                            area(r.left() + 8., r.top() + 7., 27., 27.),
                            6.into(),
                        );
                        bold(
                            ui.painter(),
                            r.left() + 45.,
                            r.center().y,
                            kind.display_name(),
                            14.,
                            c.text,
                        );
                        if resp.clicked() {
                            let existing = entries
                                .iter()
                                .find(|e| kind == Kind::Nous && e.account.provider == kind)
                                .map(|e| &e.account);

                            self.action = Some(
                                existing.map_or(Action::Add(kind), |a| Action::Edit(a.id.clone())),
                            );
                        }
                    }
                }
            }
            close
        });
        if modal.should_close() || modal.inner || self.action.is_some() {
            self.picker = false;
        }
    }
}
