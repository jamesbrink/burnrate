//! Settings view: Appearance & Menu Bar, Open at Login, Local Insights,
//! Refresh & AWS Cost Safety, unified Alerts & Notifications, Agent Integration, and Updates.

use std::collections::BTreeSet;

use super::workspace::paint::{
    self, area, bold, box_fill, centered, click, glyph, label, line, rgb, segment,
};
use egui::{
    Color32, ComboBox, Frame, Pos2, Rect, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, WidgetInfo, containers::Sides, pos2, vec2,
};

use crate::agent_skill::{AgentIntegrationStatus, TargetInstallState};
#[cfg(feature = "updater")]
use crate::models::UpdateChannel;
use crate::models::{
    AccountView, AppSettings, AwsApiUsageStats, MenuBarDisplay, ProviderKind, RefreshPolicy,
    ThemePreference, UpdateInfo, format_duration_short,
};

use super::{accounts_view::aws_refresh_policy_editor, format, theme::Palette, widgets};

pub(crate) enum SettingsAction {
    SaveSettings(AppSettings),
    #[cfg(feature = "updater")]
    CheckForUpdates,
    #[cfg(feature = "updater")]
    InstallUpdateNow,
    #[cfg(feature = "updater")]
    RestartToApplyUpdate,
    SendTestNotification,
    ToggleOpenAtLogin(bool),
    InstallAgentSkill(Vec<String>),
    UninstallAgentSkill,
    RefreshAgentIntegration,
    InstallCliLink,
    UninstallCliLink,
    CopyMcpConfig,
    CopyWebUrl(String),
    OpenWebUrl(String),
}

/// What the running in-app web server looks like, for the Settings card.
#[derive(Debug, Clone, Default)]
pub(crate) struct WebServerUiState {
    pub listening_addr: Option<std::net::SocketAddr>,
    pub display_url: Option<String>,
    pub error: Option<String>,
    pub copied_url: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AgentIntegrationUiState {
    pub status: Option<AgentIntegrationStatus>,
    pub selected_targets: BTreeSet<String>,
    pub known_targets: BTreeSet<String>,
    pub feedback: Option<Result<String, String>>,
    pub mcp_copied_note: bool,
}

impl AgentIntegrationUiState {
    pub(crate) fn sync_from_status(&mut self, status: AgentIntegrationStatus) {
        for target in &status.targets {
            let is_present = target.detected
                || matches!(
                    target.state,
                    TargetInstallState::Installed | TargetInstallState::UpdateAvailable
                );
            if is_present && self.known_targets.insert(target.id.clone()) {
                self.selected_targets.insert(target.id.clone());
            }
        }
        self.selected_targets.insert("universal".to_string());
        self.status = Some(status);
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct UpdateUiState {
    #[cfg_attr(not(feature = "updater"), allow(dead_code))]
    pub checking: bool,
    pub available: Option<UpdateInfo>,
    #[cfg(feature = "updater")]
    pub installing: Option<crate::updater::UpdatePhase>,
    #[cfg(feature = "updater")]
    pub pending_relaunch: Option<crate::updater::PreparedRelaunch>,
    #[cfg(feature = "updater")]
    pub self_update_supported: bool,
    #[cfg(feature = "updater")]
    pub self_update_unsupported_reason: Option<String>,
    #[cfg_attr(not(feature = "updater"), allow(dead_code))]
    pub up_to_date_note: Option<String>,
    #[cfg_attr(not(feature = "updater"), allow(dead_code))]
    pub error: Option<String>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Section {
    #[default]
    General,
    Refresh,
    Alerts,
    Agents,
    Updates,
}

fn navigation(ui: &mut Ui, section: &mut Section) {
    let c = paint::palette();
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
    let narrow = header.width() < 720.;
    if !narrow {
        bold(
            ui.painter(),
            header.left(),
            header.center().y,
            "Settings",
            24.,
            c.text,
        );
    }
    #[cfg(not(feature = "updater"))]
    if header.width() > 800. {
        label(
            ui.painter(),
            header.left() + 120.,
            header.center().y,
            concat!("v", env!("CARGO_PKG_VERSION")),
            13.,
            c.soft,
        );
    }
    let tabs = &[
        (Section::General, "General"),
        (Section::Refresh, "Refresh & AWS"),
        (Section::Alerts, "Alerts"),
        (Section::Agents, "Agents"),
        #[cfg(feature = "updater")]
        (Section::Updates, "Updates"),
    ];
    let titles: Vec<_> = tabs.iter().map(|(_, name)| *name).collect();
    let active = tabs
        .iter()
        .position(|(id, _)| id == section)
        .unwrap_or_default();
    let width = (titles.len() as f32 * 129.).min(header.width() - if narrow { 0. } else { 145. });
    let tab_rect = area(header.right() - width, header.top() + 1., width, 40.);
    box_fill(ui.painter(), tab_rect.expand(1.), 11, c.panel);
    *section = tabs[segment(ui, tab_rect, "settings-tabs", &titles, active)].0;
}

fn card(p: Palette) -> Frame {
    Frame::NONE
        .fill(p.bg_card)
        .stroke(Stroke::new(1., p.border))
        .corner_radius(15)
        .inner_margin(21)
}
fn switch(ui: &Ui, at: Pos2, name: &str, on: bool) -> bool {
    let c = paint::palette();
    let r = Rect::from_center_size(at, vec2(40., 23.));
    let resp = click(ui, r, name);
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, name));
    ui.painter().rect_filled(
        r,
        12,
        if on && ui.is_enabled() {
            c.mint
        } else {
            c.control
        },
    );
    ui.painter().circle_filled(
        at + vec2(if on { 8.5 } else { -8.5 }, 0.),
        9.,
        Color32::WHITE,
    );
    resp.clicked()
}

fn toggle(ui: &mut Ui, name: &str, hint: &str, on: &mut bool) -> bool {
    let c = paint::palette();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.), Sense::hover());
    let y = r.center().y;
    bold(
        ui.painter(),
        r.left(),
        y - 10.,
        name,
        14.5,
        if ui.is_enabled() { c.text } else { c.soft },
    );
    label(ui.painter(), r.left(), y + 11., hint, 13., c.soft);
    if switch(ui, pos2(r.right() - 21., y), name, *on) {
        *on = !*on;
        return true;
    }
    false
}

fn general(
    ui: &mut Ui,
    draft: &mut AppSettings,
    open_at_login: bool,
    web: &WebServerUiState,
    actions: &mut Vec<SettingsAction>,
) -> bool {
    let c = paint::palette();
    let mut changed = false;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 151.), Sense::hover());
    let x = r.left();
    let y = r.top() - 55.;
    let p = ui.painter();
    let card = area(x, y + 55., r.width(), 151.);
    box_fill(p, card, 15, c.panel);
    bold(p, x + 22., y + 94., "Appearance", 17., c.text);
    label(p, x + 22., y + 122., "Dashboard and menu bar", 13., c.soft);

    for (i, choice) in [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Dark,
    ]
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
        let active = choice == draft.theme;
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
            draft.theme = choice;
            changed = true;
        }
    }

    ui.add_space(8.);
    let gap = 16.;
    let w = (ui.available_width() - gap) / 2.;
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 396.), Sense::hover());
    for i in 0..2 {
        let b = area(
            bounds.left() + i as f32 * (w + gap),
            bounds.top(),
            w,
            bounds.height(),
        );
        let p = ui.painter();
        box_fill(p, b, 15, c.panel);
        let x = b.left() + 22.;
        let y = b.top() + 31.;
        glyph(p, pos2(x + 9., y), if i == 0 { 8 } else { 2 }, c.peach);
        bold(
            p,
            x + 30.,
            y,
            if i == 0 { "Startup" } else { "Local insights" },
            17.,
            c.text,
        );
        line(p, pos2(x, y + 26.), pos2(b.right() - 22., y + 26.), c.rule);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(pos2(x, y + 39.), b.max - vec2(22., 12.))),
        );
        child.spacing_mut().item_spacing.y = 18.;
        if i == 0 {
            let mut login = open_at_login;
            if toggle(
                &mut child,
                "Open at login",
                "Start Burnrate when you sign in",
                &mut login,
            ) {
                actions.push(SettingsAction::ToggleOpenAtLogin(login));
            }
            changed |= toggle(
                &mut child,
                "Start in menu bar",
                "Open the dashboard on demand",
                &mut draft.start_in_tray,
            );
            if cfg!(target_os = "macos") {
                changed |= toggle(
                    &mut child,
                    "Hide Dock icon when closed",
                    "Show in Dock only while the dashboard is open",
                    &mut draft.hide_from_dock,
                );
            }
        } else {
            changed |= toggle(
                &mut child,
                "Sync history in background",
                "Keep your Scriber index synced on this interval",
                &mut draft.local_insights,
            );
            child.add_enabled_ui(draft.local_insights, |ui| {
                changed |= toggle(
                    ui,
                    "Sync remote hosts",
                    "Pull auto-sync SSH remotes from ~/.scriber/remotes.json",
                    &mut draft.sync_remote_hosts,
                );
            });
            let (row_rect, _) = child.allocate_exact_size(vec2(w - 44., 66.), Sense::hover());
            let row_y = row_rect.top() + 8.;
            bold(child.painter(), x, row_y, "Sync interval", 14.5, c.text);
            let intervals = [300, 600, 1800, 3600];
            let active = intervals
                .iter()
                .position(|v| *v == draft.insights_refresh_secs)
                .unwrap_or(intervals.len());
            if active == intervals.len() {
                paint::right(
                    child.painter(),
                    b.right() - 22.,
                    row_y,
                    format!(
                        "Custom · {}",
                        format_duration_short(draft.insights_refresh_secs)
                    ),
                    13.,
                    c.soft,
                );
            }
            let track = area(x, row_y + 20., w - 44., 36.);
            let mut field = child.new_child(egui::UiBuilder::new().max_rect(track));
            if !draft.local_insights {
                field.disable();
            }
            let idx = segment(
                &field,
                track,
                "local-sync",
                &["5 min", "10 min", "30 min", "1 hour"],
                active,
            );
            if draft.local_insights && idx != active {
                draft.insights_refresh_secs = intervals[idx];
                changed = true;
            }
            let remotes_summary = cached_remotes_summary(ui.ctx());
            let note = if !draft.local_insights {
                "Background sync is paused.".to_string()
            } else if let Some(ref err) = remotes_summary.error {
                format!("remotes.json error: {err}")
            } else if !remotes_summary.remotes.is_empty() {
                let names: Vec<String> = remotes_summary
                    .remotes
                    .iter()
                    .map(|(host, auto)| {
                        if *auto {
                            host.clone()
                        } else {
                            format!("{host} (manual)")
                        }
                    })
                    .collect();
                format!("Remotes: {}", names.join(", "))
            } else {
                "Configure SSH remotes in ~/.scriber/remotes.json for multi-host.".to_string()
            };
            let note_color = if remotes_summary.error.is_some() && draft.local_insights {
                c.gold
            } else {
                c.soft
            };
            child.add(egui::Label::new(RichText::new(note).size(12.5).color(note_color)).wrap());
        }
    }
    ui.add_space(8.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.), Sense::hover());
    let y = r.center().y;
    box_fill(ui.painter(), r, 15, c.panel);
    bold(
        ui.painter(),
        x + 22.,
        y - 11.,
        "Menu bar indicator",
        16.,
        c.text,
    );
    label(
        ui.painter(),
        x + 22.,
        y + 12.,
        "Choose what appears beside the flame",
        13.,
        c.soft,
    );
    let modes = [
        MenuBarDisplay::IconOnly,
        MenuBarDisplay::StatusBadge,
        MenuBarDisplay::WorstQuota,
    ];
    let idx = modes
        .iter()
        .position(|v| *v == draft.menubar_display)
        .unwrap_or(0);
    let width = 445_f32.min(r.width() - 310.);
    let selection = segment(
        ui,
        area(r.right() - 22. - width, y - 19., width, 38.),
        "menu-mode",
        &modes.map(|m| m.label()),
        idx,
    );
    if selection != idx {
        draft.menubar_display = modes[selection];
        changed = true;
    }
    ui.add_space(8.);
    changed |= web_server(ui, draft, web, actions);
    changed
}

fn cached_remotes_summary(ctx: &egui::Context) -> crate::insights::ConfiguredRemotesSummary {
    let id = egui::Id::unique("settings_configured_remotes_cache");
    let now = std::time::Instant::now();
    if let Some((at, summary)) = ctx.data(|d| {
        d.get_temp::<(
            std::time::Instant,
            crate::insights::ConfiguredRemotesSummary,
        )>(id)
    }) && now.duration_since(at) < std::time::Duration::from_secs(10)
    {
        return summary;
    }
    let summary = crate::insights::inspect_configured_remotes();
    ctx.data_mut(|d| d.insert_temp(id, (now, summary.clone())));
    summary
}

fn pill_button(ui: &Ui, r: Rect, id: &str, text: &str, primary: bool) -> bool {
    let c = paint::palette();
    let resp = click(ui, r, id);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    let fill = if primary {
        if resp.hovered() {
            c.peach.lerp_to_gamma(c.text, 0.15)
        } else {
            c.peach
        }
    } else if resp.hovered() {
        c.control
    } else {
        c.hover
    };
    ui.painter().rect_filled(r, 9, fill);
    centered(
        ui.painter(),
        r.center(),
        text,
        13.5,
        if primary { c.bg } else { c.text },
    );
    resp.clicked()
}

/// Optional mobile web view: a switch, then (when on) address, access scope,
/// port and the mobile Refresh button.
fn web_server(
    ui: &mut Ui,
    draft: &mut AppSettings,
    web: &WebServerUiState,
    actions: &mut Vec<SettingsAction>,
) -> bool {
    let c = paint::palette();
    let mut changed = false;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 82.), Sense::hover());
    let y = r.center().y;
    box_fill(ui.painter(), r, 15, c.panel);
    bold(
        ui.painter(),
        r.left() + 22.,
        y - 11.,
        "Mobile web view",
        16.,
        c.text,
    );
    label(
        ui.painter(),
        r.left() + 22.,
        y + 12.,
        "A phone-friendly page, handy over Tailscale",
        13.,
        c.soft,
    );
    let (pill, color) = if draft.web_server_enabled && web.error.is_some() {
        ("Error", c.red)
    } else if web.listening_addr.is_some() {
        ("Running", c.mint)
    } else if draft.web_server_enabled {
        ("Starting", c.soft)
    } else {
        ("Off", c.soft)
    };
    let pill_rect = area(r.right() - 22. - 40. - 14. - 70., y - 12., 70., 24.);
    ui.painter()
        .rect_filled(pill_rect, 12, color.gamma_multiply(0.16));
    centered(ui.painter(), pill_rect.center(), pill, 12.5, color);
    if switch(
        ui,
        pos2(r.right() - 43., y),
        "Enable web server",
        draft.web_server_enabled,
    ) {
        draft.web_server_enabled = !draft.web_server_enabled;
        changed = true;
    }
    if !draft.web_server_enabled {
        return changed;
    }

    ui.add_space(8.);
    let (b, _) = ui.allocate_exact_size(vec2(ui.available_width(), 270.), Sense::hover());
    box_fill(ui.painter(), b, 15, c.panel);
    let x = b.left() + 22.;
    let right = b.right() - 22.;

    // Address
    let y = b.top() + 32.;
    bold(
        ui.painter(),
        x,
        y - 9.,
        "Open it on your phone",
        14.5,
        c.text,
    );
    if let Some(err) = &web.error {
        let clip = ui.painter().with_clip_rect(area(x, y, right - x, 30.));
        label(&clip, x, y + 12., err, 13., c.red);
        click(ui, area(x, y, right - x, 30.), "web-error").on_hover_text(err);
    } else if let Some(url) = &web.display_url {
        let url_rect = area(x, y, (right - 66. - 8. - 72. - 12. - x).max(40.), 30.);
        let clip = ui.painter().with_clip_rect(url_rect);
        label(&clip, x, y + 12., url, 13.5, c.mint);
        let url_resp = click(ui, url_rect, "web-url");
        url_resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Copy web address"));
        if url_resp
            .on_hover_text(format!("{url}\nClick to copy"))
            .clicked()
        {
            actions.push(SettingsAction::CopyWebUrl(url.clone()));
        }
        if pill_button(
            ui,
            area(right - 66., y - 15., 66., 30.),
            "web-open",
            "Open",
            true,
        ) {
            actions.push(SettingsAction::OpenWebUrl(url.clone()));
        }
        let copy = if web.copied_url { "Copied" } else { "Copy" };
        if pill_button(
            ui,
            area(right - 66. - 8. - 72., y - 15., 72., 30.),
            "web-copy",
            copy,
            false,
        ) {
            actions.push(SettingsAction::CopyWebUrl(url.clone()));
        }
    } else {
        label(ui.painter(), x, y + 12., "Starting…", 13., c.soft);
    }
    line(ui.painter(), pos2(x, y + 33.), pos2(right, y + 33.), c.rule);

    // Who can connect
    let y = b.top() + 98.;
    bold(ui.painter(), x, y - 9., "Who can connect", 14.5, c.text);
    let bind_ip = draft.web_server_bind.parse::<std::net::IpAddr>().ok();
    let open_net = bind_ip.is_some_and(|ip| !ip.is_loopback());
    let width = 290_f32.min(b.width() - 440.).max(220.);
    let scope = ["This device", "Network & Tailscale"];
    let active = match draft.web_server_bind.as_str() {
        "127.0.0.1" => 0,
        "0.0.0.0" => 1,
        _ => scope.len(),
    };
    let hint_clip = ui
        .painter()
        .with_clip_rect(area(x, y, right - width - 14. - x, 30.));
    let hint = match (open_net, active == scope.len()) {
        (true, true) => format!(
            "Custom address {}. No login, so trusted networks only.",
            draft.web_server_bind
        ),
        (true, false) => {
            "No login. Use it only on a trusted network such as Tailscale.".to_string()
        }
        (false, true) => format!("Custom address {}.", draft.web_server_bind),
        (false, false) => "Only this computer.".to_string(),
    };
    label(
        &hint_clip,
        x,
        y + 12.,
        hint,
        13.,
        if open_net { c.gold } else { c.soft },
    );
    let pick = segment(
        ui,
        area(right - width, y - 18., width, 36.),
        "web-scope",
        &scope,
        active,
    );
    if pick != active {
        draft.web_server_bind = ["127.0.0.1", "0.0.0.0"][pick].to_string();
        changed = true;
    }
    line(ui.painter(), pos2(x, y + 33.), pos2(right, y + 33.), c.rule);

    // Port
    let y = b.top() + 163.;
    bold(ui.painter(), x, y - 9., "Port", 14.5, c.text);
    let bad_id = ui.make_persistent_id("web-port-bad");
    let bad = ui.data(|d| d.get_temp::<bool>(bad_id)).unwrap_or(false);
    if bad {
        label(
            ui.painter(),
            x,
            y + 12.,
            "Enter a port from 1 to 65535.",
            13.,
            c.red,
        );
    } else {
        label(
            ui.painter(),
            x,
            y + 12.,
            "Changing it restarts the web view.",
            13.,
            c.soft,
        );
    }
    let buf_id = ui.make_persistent_id("web-port-buffer");
    let (mut text, seen) = ui
        .data(|d| d.get_temp::<(String, u16)>(buf_id))
        .unwrap_or_else(|| (draft.web_server_port.to_string(), draft.web_server_port));
    if seen != draft.web_server_port {
        text = draft.web_server_port.to_string();
        ui.data_mut(|d| d.insert_temp(bad_id, false));
    }
    let bad = bad && seen == draft.web_server_port;
    let apply = pill_button(
        ui,
        area(right - 72., y - 16., 72., 32.),
        "web-port-apply",
        "Apply",
        false,
    );
    let field = area(right - 72. - 8. - 96., y - 16., 96., 32.);
    let resp = ui.put(
        field,
        egui::TextEdit::singleline(&mut text)
            .align(egui::Align2::CENTER_CENTER)
            .char_limit(5),
    );
    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut now_bad = bad;
    if apply || enter {
        match text.trim().parse::<u16>() {
            Ok(port) if port > 0 => {
                now_bad = false;
                text = port.to_string();
                if port != draft.web_server_port {
                    draft.web_server_port = port;
                    changed = true;
                }
            }
            _ => now_bad = true,
        }
    } else if resp.changed() {
        now_bad = false;
    }
    ui.data_mut(|d| {
        d.insert_temp(bad_id, now_bad);
        d.insert_temp(buf_id, (text, draft.web_server_port));
    });
    line(ui.painter(), pos2(x, y + 33.), pos2(right, y + 33.), c.rule);

    // Mobile refresh
    let row = area(x, b.top() + 202., right - x, 52.);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row));
    changed |= toggle(
        &mut child,
        "Allow refresh from the phone",
        "Refreshes free providers only. AWS is never polled.",
        &mut draft.web_server_allow_refresh,
    );
    changed
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_settings(
    ui: &mut Ui,
    mut palette: Palette,
    accounts: &[AccountView],
    settings: &AppSettings,
    aws_usage: &AwsApiUsageStats,
    update_state: &UpdateUiState,
    agent_state: &mut AgentIntegrationUiState,
    open_at_login: bool,
    sending_test_notif: bool,
    test_notif_feedback: Option<&Result<String, String>>,
    web_server_state: &WebServerUiState,
    section: &mut Section,
) -> Vec<SettingsAction> {
    let mut actions: Vec<SettingsAction> = Vec::new();
    let mut draft = settings.clone();
    let mut changed = false;

    paint::use_dark(palette.is_dark);
    let c = paint::palette();
    palette.bg_root = c.bg;
    palette.bg_card = c.panel;
    palette.bg_elevated = c.hover;
    palette.border = c.rule;
    palette.fg = c.text;
    palette.fg_soft = c.soft;
    palette.fg_faint = c.soft;
    palette.accent = c.peach;
    palette.accent_btn = c.peach;
    palette.accent_fg = c.bg;
    palette.bg_segment = c.bg;
    palette.bg_segment_active = c.control;
    palette.card_shadow = egui::epaint::Shadow::NONE;
    ui.spacing_mut().item_spacing.y = 8.;
    ui.spacing_mut().button_padding = vec2(13., 8.);
    ui.style_mut()
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.));
    ui.style_mut().visuals.selection.bg_fill = c.selected;
    ui.style_mut().visuals.selection.stroke.color = c.peach;
    ui.style_mut().visuals.widgets.inactive.weak_bg_fill = c.hover;
    ui.style_mut().visuals.widgets.hovered.weak_bg_fill = c.control;
    ui.add_space(4.);
    Frame::NONE
        .inner_margin(egui::Margin::symmetric(10, 0))
        .show(ui, |ui| {
            navigation(ui, section);
            ui.add_space(8.);
            ScrollArea::vertical()
                .id_salt(("settings", *section))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match *section {
                        Section::General => {
                            changed = general(
                                ui,
                                &mut draft,
                                open_at_login,
                                web_server_state,
                                &mut actions,
                            )
                        }
                        Section::Refresh => {
                            changed = refresh(ui, palette, &mut draft, accounts, aws_usage)
                        }
                        Section::Alerts => {
                            changed = alerts(
                                ui,
                                palette,
                                &mut draft,
                                sending_test_notif,
                                test_notif_feedback,
                                &mut actions,
                            )
                        }
                        Section::Agents => {
                            render_agent_integration_card(ui, palette, agent_state, &mut actions)
                        }
                        #[cfg(feature = "updater")]
                        Section::Updates => {
                            changed = updates(ui, palette, &mut draft, update_state, &mut actions)
                        }
                        #[cfg(not(feature = "updater"))]
                        Section::Updates => {
                            let _ = update_state;
                        }
                    }
                });
        });
    if changed {
        actions.insert(0, SettingsAction::SaveSettings(draft));
    }

    actions
}

fn refresh(
    ui: &mut Ui,
    palette: Palette,
    draft: &mut AppSettings,
    accounts: &[AccountView],
    aws_usage: &AwsApiUsageStats,
) -> bool {
    let mut changed = false;
    let aws_inherited_reqs = total_inherited_aws_requests(accounts);
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let c = paint::palette();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.), Sense::hover());
        let y = r.center().y;
        bold(
            ui.painter(),
            r.left(),
            y - 12.,
            "Free providers",
            17.,
            c.text,
        );
        label(
            ui.painter(),
            r.left(),
            y + 13.,
            "Global refresh skips billable AWS requests.",
            13.,
            c.soft,
        );
        let intervals = [60, 180, 300, 600, 900, 1800, 3600];
        let active = intervals
            .iter()
            .position(|v| *v == draft.default_refresh_secs)
            .unwrap_or(intervals.len());
        let track = area(r.right() - 452., y - 18., 452., 36.);
        let pick = segment(
            ui,
            track,
            "free-refresh",
            &["1m", "3m", "5m", "10m", "15m", "30m", "1h"],
            active,
        );
        if active == intervals.len() {
            paint::right(
                ui.painter(),
                track.left() - 14.,
                y,
                format_duration_short(draft.default_refresh_secs),
                13.,
                c.soft,
            );
        }
        if pick != active {
            draft.default_refresh_secs = intervals[pick];
            changed = true;
        }
    });
    ui.add_space(8.);
    card(palette).show(ui,|ui|{
        ui.set_width(ui.available_width());
        ui.vertical(|ui|{
            ui.spacing_mut().item_spacing.y=15.;
            ui.vertical(|ui|{
                ui.spacing_mut().item_spacing.y=9.;
                ui.label(RichText::new("AWS Cost Explorer").font(paint::strong(18.)).color(palette.fg));
                        let inherited_note = if aws_inherited_reqs > 1 {
                            format!(
                                "Estimates below reflect {aws_inherited_reqs} total req/fetch across AWS accounts using this default."
                            )
                        } else {
                            "AWS billing data updates about once a day. Choose Daily or Manual to limit charges.".to_string()
                        };
                        ui.label(
                            RichText::new(inherited_note)
                                .size(12.5)
                                .color(palette.fg_faint),
                        );
                        ui.add_space(2.0);
                        let aws_draft_id = egui::Id::unique("settings_aws_policy_draft");
                        let mut aws_draft = ui
                            .ctx()
                            .data(|d| d.get_temp::<RefreshPolicy>(aws_draft_id))
                            .unwrap_or(draft.aws_default_policy);
                        let aws_draft_before = aws_draft;
                        let _ = aws_refresh_policy_editor(
                            ui,
                            palette,
                            "settings_aws_default_policy",
                            &mut aws_draft,
                            false,
                            aws_draft_before,
                            aws_inherited_reqs,
                            draft.aws_monthly_request_cap,
                        );
                        if aws_draft != draft.aws_default_policy {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if widgets::primary_button(ui, palette, "Apply AWS Schedule")
                                    .clicked()
                                {
                                    draft.aws_default_policy = aws_draft;
                                    changed = true;
                                    ui.ctx().data_mut(|d| {
                                        d.remove::<RefreshPolicy>(aws_draft_id);
                                    });
                                } else if widgets::subtle_button(ui, palette, "Reset", true)
                                    .clicked()
                                {
                                    ui.ctx().data_mut(|d| {
                                        d.remove::<RefreshPolicy>(aws_draft_id);
                                    });
                                } else {
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(aws_draft_id, aws_draft);
                                    });
                                }
                            });
                        } else {
                            ui.ctx().data_mut(|d| {
                                d.remove::<RefreshPolicy>(aws_draft_id);
                            });
                        }
                    });

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(RichText::new("Monthly request limit").font(paint::strong(15.)));
                        },
                        |ui| {
                            let cap_text = if draft.aws_monthly_request_cap == 0 {
                                "Unlimited (not recommended)".to_string()
                            } else {
                                format!(
                                    "{} req/mo (hard max {}/mo)",
                                    draft.aws_monthly_request_cap,
                                    format::format_usd(
                                        f64::from(draft.aws_monthly_request_cap) * 0.01
                                    )
                                )
                            };
                            ComboBox::from_id_salt("aws_monthly_cap")
                                .selected_text(cap_text)
                                .width(230.0)
                                .show_ui(ui, |ui| {
                                    for &(cap, desc) in &[
                                        (30u32, "30 requests / month ($0.30 max)"),
                                        (60, "60 requests / month ($0.60 max) — Safe default"),
                                        (100, "100 requests / month ($1.00 max)"),
                                        (300, "300 requests / month ($3.00 max)"),
                                        (0, "Unlimited (disable hard cap)"),
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut draft.aws_monthly_request_cap,
                                                cap,
                                                desc,
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        },
                    );

                    let usage_color = if aws_usage.cap_reached() {
                        palette.crit
                    } else {
                        palette.ok
                    };
                    ui.label(
                        RichText::new(format!(
                            "Current month ({}): {} billable request{} recorded ({})",
                            aws_usage.month_key,
                            aws_usage.requests_used,
                            if aws_usage.requests_used == 1 { "" } else { "s" },
                            format::format_usd(aws_usage.estimated_cost_usd()),
                        ))
                        .size(12.0)
                        .color(usage_color),
                    );
                });
            });

    ui.add_space(12.0);
    changed
}
fn alerts(
    ui: &mut Ui,
    palette: Palette,
    draft: &mut AppSettings,
    sending_test_notif: bool,
    test_notif_feedback: Option<&Result<String, String>>,
    actions: &mut Vec<SettingsAction>,
) -> bool {
    let mut changed = false;
    card(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 15.0;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new("Alerts & Desktop Notifications")
                                    .font(paint::strong(18.))
                                    .strong()
                                    .color(palette.fg),
                            );
                        },
                        |ui| {
                            let test_lbl = if sending_test_notif {
                                "Sending…"
                            } else {
                                "Send Test"
                            };
                            if widgets::subtle_button(
                                ui,
                                palette,
                                test_lbl,
                                draft.notifications_enabled && !sending_test_notif,
                            )
                            .on_hover_text("Send a sample desktop notification right now")
                            .clicked()
                            {
                                actions.push(SettingsAction::SendTestNotification);
                            }
                        },
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Thresholds use the percentage consumed. Edit an account to set separate rules for each quota.",
                            )
                            .size(13.)
                            .color(palette.fg_soft),
                        )
                        .wrap(),
                    );


                    changed |= toggle(
                        ui, "Desktop notifications", "Show notifications for usage thresholds, resets, and errors",
                        &mut draft.notifications_enabled,
                    );
                    if draft.notifications_enabled
                        && let Some(feedback) = test_notif_feedback
                    {
                        let (msg, col) = match feedback {
                            Ok(ok) => (ok.as_str(), palette.ok),
                            Err(err) => (err.as_str(), palette.crit),
                        };
                        ui.add(egui::Label::new(RichText::new(msg).size(13.).color(col)).wrap());
                    }

                    ui.add_enabled_ui(draft.notifications_enabled, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        let notif_slider_id = egui::Id::unique("settings_notif_threshold_draft");
                        let mut notif_val = ui
                            .ctx()
                            .data(|d| d.get_temp::<f64>(notif_slider_id))
                            .unwrap_or(draft.default_notification_threshold_pct);
                        let used_pct = notif_val.round() as u32;
                        let left_pct = 100u32.saturating_sub(used_pct);
                        Sides::new().shrink_left().show(
                            ui,
                            |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.label(RichText::new("Notification threshold  ·  50–100%").font(paint::strong(14.)));
                                    ui.label(
                                        RichText::new(format!(
                                            "Notifies at {used_pct}% used ({left_pct}% left)"
                                        ))
                                        .size(12.5)
                                        .color(palette.fg_faint),
                                    );
                                });
                            },
                            |ui| {
                                let resp = widgets::threshold_slider(
                                    ui,
                                    palette,
                                    "settings_notif_threshold_slider",
                                    &mut notif_val,
                                    50.0..=100.0,
                                    5.0,
                                    palette.accent,
                                    draft.notifications_enabled,
                                );
                                if resp.dragged() {
                                    ui.ctx()
                                        .data_mut(|d| d.insert_temp(notif_slider_id, notif_val));
                                } else if resp.drag_stopped() || resp.lost_focus() || resp.changed()
                                {
                                    ui.ctx().data_mut(|d| d.remove::<f64>(notif_slider_id));
                                    if (notif_val - draft.default_notification_threshold_pct).abs()
                                        > 0.01
                                    {
                                        draft.default_notification_threshold_pct = notif_val;
                                        changed = true;
                                    }
                                }
                            },
                        );

                        changed |= toggle(
                            ui, "Usage resets", "Notify when a quota window resets or is reset early",
                            &mut draft.notify_on_resets,
                        );

                        changed |= toggle(
                            ui, "Account errors", "Notify when an account needs attention",
                            &mut draft.notify_on_errors,
                        );
                    });

                    ui.separator();

                    ui.label(
                        RichText::new("Dashboard status colors")
                            .font(paint::strong(17.))
                            .strong()
                            .color(palette.fg),
                    );
                    let warn_used_id = egui::Id::unique("settings_warn_used_draft");
                    let crit_used_id = egui::Id::unique("settings_crit_used_draft");
                    let saved_warn_used = (100.0 - draft.warning_threshold_pct).clamp(50.0, 95.0);
                    let saved_crit_used = (100.0 - draft.critical_threshold_pct).clamp(70.0, 99.0);
                    let mut warn_used = ui
                        .ctx()
                        .data(|d| d.get_temp::<f64>(warn_used_id))
                        .unwrap_or(saved_warn_used);
                    let mut crit_used = ui
                        .ctx()
                        .data(|d| d.get_temp::<f64>(crit_used_id))
                        .unwrap_or(saved_crit_used);

                    let warn_u = warn_used.round() as u32;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new("Warning  ·  50–95%").font(paint::strong(14.)));
                                ui.label(
                                    RichText::new(format!(
                                        "Turns amber at {warn_u}% used ({}% left)",
                                        100u32.saturating_sub(warn_u)
                                    ))
                                    .size(12.5)
                                    .color(palette.fg_faint),
                                );
                            });
                        },
                        |ui| {
                            let resp = widgets::threshold_slider(
                                ui,
                                palette,
                                "settings_warn_threshold_slider",
                                &mut warn_used,
                                50.0..=95.0,
                                1.0,
                                palette.warn,
                                true,
                            );
                            if resp.dragged() {
                                ui.ctx().data_mut(|d| d.insert_temp(warn_used_id, warn_used));
                            } else if resp.drag_stopped() || resp.lost_focus() || resp.changed() {
                                ui.ctx().data_mut(|d| d.remove::<f64>(warn_used_id));
                                if (warn_used - saved_warn_used).abs() > 0.01 {
                                    draft.warning_threshold_pct = (100.0 - warn_used).clamp(5.0, 50.0);
                                    if draft.critical_threshold_pct > draft.warning_threshold_pct {
                                        draft.critical_threshold_pct = draft.warning_threshold_pct;
                                    }
                                    changed = true;
                                }
                            }
                        },
                    );
                    let crit_u = crit_used.round() as u32;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new("Critical  ·  70–99%").font(paint::strong(14.)));
                                ui.label(
                                    RichText::new(format!(
                                        "Turns red at {crit_u}% used ({}% left)",
                                        100u32.saturating_sub(crit_u)
                                    ))
                                    .size(12.5)
                                    .color(palette.fg_faint),
                                );
                            });
                        },
                        |ui| {
                            let resp = widgets::threshold_slider(
                                ui,
                                palette,
                                "settings_crit_threshold_slider",
                                &mut crit_used,
                                70.0..=99.0,
                                1.0,
                                palette.crit,
                                true,
                            );
                            if resp.dragged() {
                                ui.ctx().data_mut(|d| d.insert_temp(crit_used_id, crit_used));
                            } else if resp.drag_stopped() || resp.lost_focus() || resp.changed() {
                                ui.ctx().data_mut(|d| d.remove::<f64>(crit_used_id));
                                if (crit_used - saved_crit_used).abs() > 0.01 {
                                    draft.critical_threshold_pct = (100.0 - crit_used).clamp(1.0, 30.0);
                                    if draft.critical_threshold_pct > draft.warning_threshold_pct {
                                        draft.warning_threshold_pct = draft.critical_threshold_pct;
                                    }
                                    changed = true;
                                }
                            }
                        },
                    );
                });
            });

    ui.add_space(12.0);

    changed
}
#[cfg(feature = "updater")]
fn updates(
    ui: &mut Ui,
    palette: Palette,
    draft: &mut AppSettings,
    update_state: &UpdateUiState,
    actions: &mut Vec<SettingsAction>,
) -> bool {
    let c = paint::palette();
    let mut changed = false;
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.), Sense::hover());
        let y = r.center().y;
        super::workspace::logo(ui, pos2(r.left() + 30., y), 60.);
        bold(
            ui.painter(),
            r.left() + 80.,
            y - 12.,
            "Burnrate",
            22.,
            c.text,
        );
        label(
            ui.painter(),
            r.left() + 80.,
            y + 14.,
            format!(
                "Version {}  ·  {}",
                env!("CARGO_PKG_VERSION"),
                draft.update_channel.label()
            ),
            14.,
            c.soft,
        );
        let busy = update_state.checking
            || update_state.installing.is_some()
            || update_state.pending_relaunch.is_some();
        let check_label = if update_state.checking {
            "Checking…"
        } else if update_state.installing.is_some() {
            "Updating…"
        } else if update_state.pending_relaunch.is_some() {
            "Ready"
        } else {
            "Check for Updates"
        };
        let b = area(r.right() - 177., y - 19., 177., 38.);
        let check = click(ui, b, "check-updates");
        check.widget_info(|| WidgetInfo::labeled(Role::Button, !busy, check_label));
        ui.painter().rect_filled(
            b,
            10,
            if busy {
                c.control
            } else if check.hovered() {
                c.peach.lerp_to_gamma(c.text, 0.15)
            } else {
                c.peach
            },
        );
        centered(
            ui.painter(),
            b.center(),
            check_label,
            14.,
            if busy { c.text } else { c.bg },
        );
        if !busy && check.clicked() {
            actions.push(SettingsAction::CheckForUpdates);
        }
        if let Some(upd) = &update_state.available {
            let version_display = upd.display_version();
            widgets::compact_card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(prepared) = &update_state.pending_relaunch {
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Burnrate {} is installed and ready to relaunch",
                                    prepared.version_display
                                ))
                                .strong()
                                .color(palette.ok),
                            );
                        },
                        |ui| {
                            if widgets::primary_button(ui, palette, "Restart Now").clicked() {
                                actions.push(SettingsAction::RestartToApplyUpdate);
                            }
                        },
                    );
                } else if let Some(phase) = &update_state.installing {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.horizontal(|ui| {
                            widgets::throttled_spinner(ui);
                            ui.label(
                                RichText::new(phase.label(&version_display))
                                    .strong()
                                    .color(palette.ember),
                            );
                        });
                        let frac = phase.progress_fraction().unwrap_or(0.25);
                        widgets::full_width_progress_bar(ui, palette, frac, palette.ember, 6.0);
                    });
                } else {
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Burnrate {version_display} is available (current v{})",
                                    upd.current_version
                                ))
                                .strong()
                                .color(palette.ember),
                            );
                        },
                        |ui| {
                            ui.horizontal(|ui| {
                                if update_state.self_update_supported && upd.download_url.is_some()
                                {
                                    if widgets::primary_button(ui, palette, "Update & Restart")
                                        .clicked()
                                    {
                                        actions.push(SettingsAction::InstallUpdateNow);
                                    }
                                } else if let Some(dl) = &upd.download_url
                                    && widgets::subtle_button(ui, palette, "Download", true)
                                        .clicked()
                                {
                                    let _ = open::that(dl);
                                }
                                if widgets::subtle_button(ui, palette, "Release Notes", true)
                                    .clicked()
                                {
                                    let _ = open::that(&upd.release_url);
                                }
                            });
                        },
                    );
                }
                if let Some(body) = &upd.body {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(truncate_at_word(body, 600))
                                .size(13.)
                                .color(palette.fg_soft),
                        )
                        .wrap(),
                    );
                }
            });
        } else if let Some(note) = &update_state.up_to_date_note {
            ui.label(RichText::new(note).size(12.0).color(palette.ok));
        }
        if let Some(err) = &update_state.error {
            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(palette.crit)).wrap());
        }
    });
    ui.add_space(8.);
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 14.;
        ui.label(
            RichText::new("Updates")
                .font(paint::strong(18.))
                .color(c.text),
        );
        ui.separator();
        let locked = update_state.installing.is_some() || update_state.pending_relaunch.is_some();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        let y = r.center().y;
        bold(
            ui.painter(),
            r.left(),
            y - 10.,
            "Release channel",
            14.5,
            c.text,
        );
        label(
            ui.painter(),
            r.left(),
            y + 11.,
            if draft.update_channel == UpdateChannel::Stable {
                "Published releases only"
            } else {
                "Includes pre-release builds"
            },
            13.,
            c.soft,
        );
        let index = usize::from(draft.update_channel == UpdateChannel::Nightly);
        let pos = area(r.right() - 240., y - 19., 240., 38.);
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(pos));
        if locked {
            field.disable();
        }
        let next = segment(&field, pos, "update-channel", &["Stable", "Nightly"], index);
        if !locked && next != index {
            draft.update_channel = [UpdateChannel::Stable, UpdateChannel::Nightly][next];
            changed = true;
        }
        ui.separator();
        changed |= toggle(
            ui,
            "Automatically check for updates",
            "Check at launch and every four hours",
            &mut draft.auto_check_updates,
        );
        ui.separator();
        let enabled = draft.auto_check_updates && update_state.self_update_supported;
        ui.add_enabled_ui(enabled, |ui| {
            changed |= toggle(
                ui,
                "Automatic installation",
                "Automatically download, install, and relaunch updates",
                &mut draft.auto_install_updates,
            );
        });
        if !update_state.self_update_supported
            && let Some(reason) = &update_state.self_update_unsupported_reason
        {
            ui.add(
                egui::Label::new(RichText::new(reason).size(12.5).color(palette.fg_faint)).wrap(),
            );
        }
        if std::env::var_os("BURNRATE_NO_UPDATE_CHECK").is_some() {
            ui.label(
                RichText::new(
                    "Automatic checks are currently suppressed by BURNRATE_NO_UPDATE_CHECK.",
                )
                .size(12.5)
                .color(palette.fg_faint),
            );
        }
    });

    changed
}

fn render_agent_integration_card(
    ui: &mut Ui,
    palette: Palette,
    agent_state: &mut AgentIntegrationUiState,
    actions: &mut Vec<SettingsAction>,
) {
    card(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            let header_badge = agent_state.status.as_ref().map(|st| {
                if st.canonical_installed {
                    if st.canonical_needs_update {
                        ("Update available", palette.warn, palette.warn_bg)
                    } else {
                        ("Skill installed", palette.ok, palette.ok_bg)
                    }
                } else {
                    ("Optional", palette.fg_soft, palette.bg_elevated)
                }
            });

            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Agent Integration")
                                .font(paint::strong(18.))
                                .strong()
                                .color(palette.fg),
                        );
                        if let Some((text, fg, bg)) = header_badge {
                            widgets::text_pill(ui, text, fg, bg);
                        }
                    });
                },
                |ui| {
                    if widgets::subtle_button(ui, palette, "Rescan", true).clicked() {
                        actions.push(SettingsAction::RefreshAgentIntegration);
                    }
                },
            );

            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Let coding agents read quotas, spending and alerts using the CLI, an agent skill or MCP.",
                    )
                    .size(13.)
                    .color(palette.fg_soft),
                )
                .wrap(),
            );

            if let Some(status) = agent_state.status.clone() {
                // Row 1: CLI symlink (~/.local/bin/burnrate)
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new("CLI command (~/.local/bin/burnrate)")
                                    .size(13.0)
                                    .color(palette.fg),
                            );
                            let cli_sub = if status.cli_link.linked_to_current {
                                if status.cli_link.local_bin_in_path {
                                    "Linked to this Burnrate binary and available on PATH"
                                } else {
                                    "Linked — add ~/.local/bin to your shell PATH"
                                }
                            } else if status.cli_link.on_path {
                                "A `burnrate` binary is already available on PATH"
                            } else {
                                "Symlink this binary so terminals and agents can invoke `burnrate`"
                            };
                            ui.label(
                                RichText::new(cli_sub)
                                    .size(12.5)
                                    .color(if status.cli_link.linked_to_current {
                                        palette.ok
                                    } else {
                                        palette.fg_soft
                                    }),
                            );
                        });
                    },
                    |ui| {
                        if status.cli_link.linked_to_current {
                            if widgets::subtle_button(ui, palette, "Remove Link", true).clicked() {
                                actions.push(SettingsAction::UninstallCliLink);
                            }
                        } else if widgets::subtle_button(ui, palette, "Install CLI Link", true)
                            .clicked()
                        {
                            actions.push(SettingsAction::InstallCliLink);
                        }
                    },
                );

                ui.separator();

                // Row 2: Agent Skill (SKILL.md) install / update / uninstall
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new("Agent Skill (SKILL.md)")
                                    .size(13.0)
                                    .color(palette.fg),
                            );
                            ui.label(
                                RichText::new(
                                    "Writes ~/.agents/skills/burnrate/SKILL.md and links selected agents",
                                )
                                .size(12.5)
                                .color(palette.fg_soft),
                            );
                        });
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            let cta_label = if status.canonical_needs_update {
                                "Update Skill"
                            } else if status.canonical_installed {
                                "Reinstall Skill"
                            } else {
                                "Install Skill"
                            };
                            if widgets::primary_button(ui, palette, cta_label).clicked() {
                                let mut ids: Vec<String> =
                                    agent_state.selected_targets.iter().cloned().collect();
                                if !ids.iter().any(|id| id == "universal") {
                                    ids.insert(0, "universal".to_string());
                                }
                                actions.push(SettingsAction::InstallAgentSkill(ids));
                            }
                            if status.canonical_installed
                                && widgets::subtle_button(ui, palette, "Uninstall", true).clicked()
                            {
                                actions.push(SettingsAction::UninstallAgentSkill);
                            }
                        });
                    },
                );

                // Detected agent targets list
                let visible_targets: Vec<_> = status
                    .targets
                    .iter()
                    .filter(|t| {
                        t.id == "universal"
                            || t.detected
                            || !matches!(t.state, TargetInstallState::NotInstalled)
                    })
                    .collect();

                if !visible_targets.is_empty() {
                    widgets::compact_card_frame(palette).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            for target in visible_targets {
                                Sides::new().shrink_left().show(
                                    ui,
                                    |ui| {
                                        if target.id == "universal" {
                                            ui.label(
                                                RichText::new(&target.display_name)
                                                    .size(12.0)
                                                    .strong()
                                                    .color(palette.fg),
                                            );
                                        } else if target.state
                                            == TargetInstallState::SharedWithUniversal
                                        {
                                            ui.label(
                                                RichText::new(&target.display_name)
                                                    .size(12.0)
                                                    .color(palette.fg),
                                            );
                                        } else {
                                            let mut checked =
                                                agent_state.selected_targets.contains(&target.id);
                                            if ui
                                                .checkbox(&mut checked, &target.display_name)
                                                .changed()
                                            {
                                                if checked {
                                                    agent_state
                                                        .selected_targets
                                                        .insert(target.id.clone());
                                                } else {
                                                    agent_state
                                                        .selected_targets
                                                        .remove(&target.id);
                                                }
                                            }
                                        }
                                    },
                                    |ui| {
                                        let (label, color) = match target.state {
                                            TargetInstallState::Installed => {
                                                ("Installed", palette.ok)
                                            }
                                            TargetInstallState::UpdateAvailable => {
                                                ("Update available", palette.warn)
                                            }
                                            TargetInstallState::SharedWithUniversal => {
                                                ("Shared via ~/.agents/skills", palette.ok)
                                            }
                                            TargetInstallState::ConflictUnmanaged => {
                                                ("Unmanaged file", palette.crit)
                                            }
                                            TargetInstallState::NotInstalled => {
                                                ("Not installed", palette.fg_faint)
                                            }
                                        };
                                        ui.label(RichText::new(label).size(12.5).color(color));
                                    },
                                );
                            }
                        });
                    });
                }

                ui.separator();

                // Row 3: Optional MCP Server config snippet
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new("MCP server (burnrate mcp)")
                                    .size(13.0)
                                    .color(palette.fg),
                            );
                            ui.label(
                                RichText::new(
                                    "Optional stdio server for Claude Desktop or sandboxed agents without shell access",
                                )
                                .size(12.5)
                                .color(palette.fg_soft),
                            );
                        });
                    },
                    |ui| {
                        let copy_label = if agent_state.mcp_copied_note {
                            "Copied!"
                        } else {
                            "Copy MCP Config"
                        };
                        if widgets::subtle_button(ui, palette, copy_label, true).clicked() {
                            actions.push(SettingsAction::CopyMcpConfig);
                        }
                    },
                );
            } else {
                ui.label(
                    RichText::new("Couldn’t read the agent directories. Check access, then choose Rescan.")
                        .size(13.)
                        .color(palette.warn),
                );
            }

            if let Some(feedback) = &agent_state.feedback {
                let (msg, color) = match feedback {
                    Ok(ok) => (ok.as_str(), palette.ok),
                    Err(err) => (err.as_str(), palette.crit),
                };
                ui.add(egui::Label::new(RichText::new(msg).size(13.).color(color)).wrap());
            }
        });
    });
}

fn total_inherited_aws_requests(accounts: &[AccountView]) -> u32 {
    let total: u32 = accounts
        .iter()
        .filter(|a| {
            a.enabled
                && a.provider == ProviderKind::Aws
                && a.refresh_policy == RefreshPolicy::Inherit
        })
        .map(|a| {
            crate::providers::aws::estimate_requests_for(
                &a.aws_categories,
                a.aws_monthly_budget_usd,
            )
        })
        .sum();
    total.max(1)
}

#[cfg(feature = "updater")]
fn truncate_at_word(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let slice: String = trimmed.chars().take(max_chars).collect();
    if let Some(idx) = slice.rfind(char::is_whitespace)
        && idx > max_chars / 2
    {
        return format!("{}…", slice[..idx].trim_end());
    }
    format!("{}…", slice.trim_end())
}
