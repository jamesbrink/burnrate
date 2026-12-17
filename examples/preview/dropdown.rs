use super::*;
use accounts::{meter, reading, scroll, tint, until};
use tray::{TrayAction, TrayHandle};

const WIDTH: f32 = 454.;
#[derive(Default)]
pub(super) struct Dropdown {
    handle: Option<TrayHandle>,
    events: Option<mpsc::Receiver<TrayAction>>,
    pub hidden: bool,
    open: bool,
    close_pass: bool,
    configured: bool,
    focused: bool,
    quitting: bool,
    position: Option<Pos2>,
    height: f32,
    filter: usize,
    pub expanded: Option<usize>,
}

impl Dropdown {
    pub fn installed(&self) -> bool {
        self.handle.is_some()
    }
    pub fn install(&mut self, ctx: &Context) {
        let (tx, rx) = mpsc::channel();
        let menu = muda::Menu::new();
        for (id, label) in [
            (tray::MENU_TOGGLE_HUD, "Quick view"),
            (tray::MENU_OPEN_DASHBOARD, "Open dashboard"),
            (tray::MENU_REFRESH, "Reload snapshot"),
            (tray::MENU_QUIT, "Quit Burnrate Preview"),
        ] {
            if menu
                .append(&muda::MenuItem::with_id(id, label, true, None))
                .is_err()
            {
                return;
            }
        }
        let wake = ctx.clone();
        match TrayHandle::install_with_menu(tx, move || wake.request_repaint(), menu) {
            Ok(handle) => {
                self.handle = Some(handle);
                self.events = Some(rx);
            }
            Err(e) => eprintln!("Menu bar unavailable: {e}"),
        }
    }
    fn close(&mut self, ctx: &Context) {
        if self.open {
            self.open = false;
            self.close_pass = true;
            tray::set_hud_open_flag(false);
            ctx.request_repaint();
        }
    }
    pub fn toggle(&mut self, ctx: &Context, anchor: Option<tray::TrayClickAnchor>) {
        if self.open {
            self.close(ctx);
            return;
        }
        let anchor = anchor.or_else(|| self.handle.as_ref().and_then(TrayHandle::anchor));
        let (pos, max_h) =
            tray::compute_hud_placement(anchor, WIDTH, ctx.pixels_per_point(), ctx.zoom_factor());
        self.position = pos;
        self.height = max_h.min(703.);
        self.open = true;
        self.configured = false;
        self.focused = false;
        self.expanded = None;
        tray::set_hud_open_flag(true);
        ctx.request_repaint();
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        data: Option<&Data>,
        busy: bool,
        failed: bool,
    ) -> Option<TrayAction> {
        let mut action = None;
        let r = ui.max_rect();
        let p = ui.painter().clone();
        box_fill(&p, r, 18, BAR);
        let x = 19.;
        let w = r.width() - 2. * x;
        logo(ui, pos2(x + 13., 29.), 34.);
        bold(&p, x + 38., 29., "Burnrate", 19., TEXT);
        let stamp = if failed {
            "Reload failed".to_string()
        } else if busy {
            "Reading snapshot…".into()
        } else if let Some(d) = data {
            format!(
                "Cache read   {}",
                d.status
                    .generated_at
                    .with_timezone(&Local)
                    .format("%-I:%M %p")
            )
        } else {
            "No data".into()
        };
        right(&p, r.right() - 61., 29., stamp, 12.5, SOFT);
        let reload = area(r.right() - 50., 13., 32., 32.);
        let resp = click(ui, reload, "reload-dropdown").on_hover_text("Reload snapshot from disk");
        if resp.hovered() {
            p.rect_filled(reload, 8, HOVER);
        }
        glyph(&p, reload.center(), 3, SOFT);
        if resp.clicked() && !busy {
            action = Some(TrayAction::RefreshFree);
        }
        let footer = r.bottom() - 30.;
        let open = area(x, footer - 17., w, 34.);
        let resp = click(ui, open, "dashboard");
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Open dashboard"));
        box_fill(&p, open, 9, if resp.hovered() { RULE } else { HOVER });
        centered(&p, open.center(), "Open dashboard", 14., TEXT);
        glyph(&p, open.right_center() - vec2(18., 0.), 4, SOFT);
        if resp.clicked() {
            return Some(TrayAction::OpenDashboard);
        }
        let Some(data) = data else { return action };
        let mut top = 56.;
        if self.height >= 440. {
            let band = area(x, top, w, 86.);
            box_fill(&p, band, 12, PANEL);
            if let Some(h) = data
                .history
                .as_ref()
                .filter(|h| !h.combined.daily.is_empty())
            {
                label(&p, x + 16., top + 24., "7-day local estimate", 13., SOFT);
                bold(
                    &p,
                    x + 16.,
                    top + 54.,
                    money(
                        h.combined
                            .daily
                            .iter()
                            .rev()
                            .take(7)
                            .map(|d| d.cost_usd)
                            .sum(),
                    ),
                    25.,
                    TEXT,
                );
                let days: Vec<_> = h.combined.daily.iter().rev().take(7).collect();
                let peak = days.iter().map(|d| d.cost_usd).fold(1., f64::max);
                let pts: Vec<_> = days
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(i, d)| {
                        pos2(
                            band.right() - 181. + i as f32 * 27.,
                            band.bottom() - 15. - 49. * (d.cost_usd / peak) as f32,
                        )
                    })
                    .collect();
                if pts.len() >= 2 {
                    chart::area_curve(&p, &pts, band.bottom() - 15., PEACH);
                    p.circle_filled(*pts.last().unwrap(), 3.5, PEACH);
                }
                ui.interact(band, ui.make_persistent_id("mini-chart"), Sense::hover())
                    .on_hover_text("Estimated daily usage over the last 7 days");
            } else {
                centered(
                    &p,
                    band.center(),
                    if busy {
                        "Reading local history…"
                    } else {
                        "Local history unavailable"
                    },
                    14.,
                    SOFT,
                );
            }
            top += 97.;
        }
        let accounts = &data.status.accounts;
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
        rows.sort_by_key(|(_, e)| e.priority());
        let list = Rect::from_min_max(pos2(10., top + 43.), pos2(r.right() - 10., footer - 27.));
        if rows.is_empty() {
            centered(&p, list.center(), "Nothing to show", 14., SOFT);
        }
        scroll(ui, list, &format!("dropdown-{}", self.filter), |ui| {
            for (i, e) in rows {
                let (row, resp) = ui.allocate_exact_size(
                    vec2(
                        ui.available_width(),
                        (list.height() / (list.height() / 60.).round().max(1.)).clamp(53., 65.),
                    ),
                    Sense::click(),
                );
                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                if resp.clicked() {
                    self.expanded = (self.expanded != Some(i)).then_some(i);
                }
                let expanded = self.expanded == Some(i);
                resp.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, expanded, e.accessible_name())
                });
                if expanded || resp.hovered() {
                    ui.painter().rect_filled(row, 9, HOVER);
                }
                let y = row.center().y;
                e.badge(ui, x, y);
                let p = ui.painter();
                let color = tint(e.status());
                let right_edge = row.right() - 30.;
                let clip = p.with_clip_rect(area(x + 45., row.top(), w - 194., row.height()));
                bold(&clip, x + 46., y - 10., &e.account.label, 14.5, TEXT);
                if let Some(b) = e.primary() {
                    let caption = if let Some(t) = b.reset_at {
                        format!("{}   ·   {}", b.label, until(t))
                    } else {
                        b.label.clone()
                    };
                    label(&clip, x + 46., y + 11., caption, 12.5, SOFT);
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
                            SOFT,
                        );
                    }
                } else {
                    label(
                        p,
                        x + 46.,
                        y + 11.,
                        e.status().map_or("No snapshot", |s| s.long_label()),
                        13.,
                        color,
                    );
                }
                let center = row.right_center() - vec2(13., 0.);
                if expanded {
                    for dx in [-4., 4.] {
                        line(p, center + vec2(dx, -2.), center + vec2(0., 2.), SOFT);
                    }
                } else {
                    glyph(p, center, 4, SOFT);
                }
                if expanded {
                    if let Some(note) = e.notice() {
                        ui.colored_label(GOLD, note);
                    }
                    for b in e.buckets() {
                        let (sub, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
                        let y = sub.center().y;
                        let p = ui.painter();
                        let clipped = p.with_clip_rect(area(x, sub.top(), w - 147., sub.height()));
                        label(&clipped, x + 14., y - 8., &b.label, 13., TEXT);
                        let hint = b
                            .reset_at
                            .map(|t| {
                                t.with_timezone(&Local)
                                    .format("Resets %b %-d, %-I:%M %p")
                                    .to_string()
                            })
                            .unwrap_or_else(|| "No scheduled reset".into());
                        label(&clipped, x + 14., y + 8., hint, 12., SOFT);
                        right(p, right_edge, y, reading(b), 13., tint(Some(b.status)));
                    }
                    let (foot, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
                    if let Some(s) = &e.snapshot {
                        label(
                            ui.painter(),
                            x + 14.,
                            foot.center().y,
                            s.fetched_at
                                .with_timezone(&Local)
                                .format("Fetched %b %-d at %-I:%M %p"),
                            12.,
                            SOFT,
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
                line(ui.painter(), pos2(x, y), pos2(x + w, y), RULE);
            }
        });
        action
    }
}

impl Preview {
    fn handle_action(&mut self, ctx: &Context, action: TrayAction) {
        match action {
            TrayAction::ToggleHud { anchor } => self.dropdown.toggle(ctx, anchor),
            TrayAction::OpenDashboard => {
                self.dropdown.close(ctx);
                self.dropdown.hidden = false;
                self.page = 0;
                self.detail = None;
                tray::activate_app();
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
            }
            TrayAction::RefreshFree if self.pending.is_none() => self.reload(ctx),
            TrayAction::Quit => {
                self.dropdown.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            #[cfg(target_os = "macos")]
            TrayAction::DismissHud => self.dropdown.close(ctx),
            _ => {}
        }
    }
    pub fn tray_events(&mut self, ctx: &Context) {
        while let Some(action) = self
            .dropdown
            .events
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.handle_action(ctx, action);
        }
        if !self.dropdown.quitting
            && self.dropdown.handle.is_some()
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.dropdown.hidden = true;
        }
        if self.dropdown.open || self.dropdown.close_pass {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        }
    }
    pub fn show_dropdown(&mut self, ctx: &Context) {
        self.dropdown.close_pass = false;
        if !self.dropdown.open {
            return;
        }
        if ctx.input(|i| i.pointer.any_pressed() || i.key_pressed(Key::Escape)) {
            self.dropdown.close(ctx);
            return;
        }
        let mut builder = ViewportBuilder::default()
            .with_title("Burnrate HUD")
            .with_inner_size([WIDTH, self.dropdown.height])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_active(false)
            .with_resizable(false)
            .with_taskbar(false);
        if let Some(pos) = self.dropdown.position {
            builder = builder.with_position(pos);
        }
        let mut action = None;
        let mut close = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("preview-dropdown"),
            builder,
            |ui, _| {
                close = ui.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape));
                let focus = ui.input(|i| i.viewport().focused);
                if focus == Some(true) {
                    self.dropdown.focused = true;
                }
                if focus == Some(false) && self.dropdown.focused {
                    let on_icon = self
                        .dropdown
                        .handle
                        .as_ref()
                        .is_some_and(TrayHandle::pointer_over_icon);
                    close |= !on_icon;
                }
                action = self.dropdown.contents(
                    ui,
                    self.data.as_ref(),
                    self.pending.is_some(),
                    self.failed,
                );
            },
        );
        if !self.dropdown.configured {
            self.dropdown.configured = tray::configure_macos_hud_window();
        }
        if close {
            self.dropdown.close(ctx);
        }
        if let Some(action) = action {
            self.handle_action(ctx, action);
        }
        ctx.request_repaint_after(Duration::from_secs(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_icon_clicks_alternate_between_open_and_closed() {
        let ctx = Context::default();
        let mut preview = Preview::default();
        for expected in [true, false, true, false] {
            preview.handle_action(&ctx, TrayAction::ToggleHud { anchor: None });
            assert_eq!(preview.dropdown.open, expected);
        }
    }
}
