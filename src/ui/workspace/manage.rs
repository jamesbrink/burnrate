//! Preferences and account actions use the same validation and storage as the CLI.
use super::*;
use models::ProviderKind as Kind;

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
impl Manage {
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
