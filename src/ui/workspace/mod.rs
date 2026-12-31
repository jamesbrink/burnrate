//! Live dashboard and menu bar surfaces. Mutations go through BurnrateApp.
mod accounts;
mod breakdown;
mod brush;
mod chart;
mod explore;
mod explore_data;
mod history;
mod keyboard;
mod manage;
use history::{History, Period, Span};
mod dropdown;
pub(super) mod paint;
use super::{hud::HudAction, provider_icons, theme};
use crate::{models, notifications};
use chrono::{DateTime, Local, Utc};
use egui::*;
use models::{AccountView, SnapshotStatus, UsageBucketSnapshot as Bucket, UsageSnapshot};
use paint::*;
use std::sync::mpsc;
struct Entry {
    account: AccountView,
    snapshot: Option<UsageSnapshot>,
}

fn entries(accounts: &[AccountView], snapshots: &[UsageSnapshot]) -> Vec<Entry> {
    accounts
        .iter()
        .map(|account| Entry {
            account: account.clone(),
            snapshot: snapshots
                .iter()
                .find(|s| s.account_id == account.id && s.provider == account.provider)
                .cloned(),
        })
        .collect()
}
pub(super) enum Action {
    Refresh,
    RetryHistory,
    HistorySettings,
    Fetch(String),
    Full(String),
    Edit(String),
    Detect,
    Add(models::ProviderKind),

    Updates,
}
#[derive(Default, Debug, PartialEq, Eq)]
enum HistoryState {
    #[default]
    Paused,
    Reading,
    Ready,
    Failed,
}

#[derive(Default)]
pub(super) struct Workspace {
    dropdown: dropdown::Dropdown,
    manage: manage::Manage,
    sort: Option<(usize, bool)>,
    pub(super) page: usize,
    help: bool,
    breakdown_tab: usize,
    details: breakdown::Details,
    filter: usize,
    query: String,
    detail: Option<String>,
    brush: brush::Brush,
    sessions: bool,
    source: Option<usize>,
    /// Selected raw host key (`None` = all hosts, `Some("")` = local, `Some(name)` = remote).
    host_filter: Option<String>,
    /// Right-hand Insights panel mode: 0 = Providers, 1 = Hosts (only active when >1 host).
    side_mode: usize,

    history: Option<History>,
    history_state: HistoryState,
    pub(super) syncing: bool,
    pending: Option<mpsc::Receiver<Option<History>>>,
    read_again: bool,
    pub(super) secondary: bool,
    pub(super) busy: bool,
    pub(super) update_available: bool,
    action: Option<Action>,
    navigate: bool,
    /// A source sync finished while no window was showing history; reload on next show.
    history_dirty: bool,
}
pub(super) fn logo(ui: &Ui, center: Pos2, size: f32) {
    let id = Id::unique("workspace-icon");
    let icon = ui
        .ctx()
        .data(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            let img = image::load_from_memory(include_bytes!("../../../icons/128x128.png"))
                .unwrap()
                .to_rgba8();
            let tex = ui.ctx().load_texture(
                "Burnrate",
                ColorImage::from_rgba_unmultiplied([128, 128], &img),
                TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        });
    ui.painter().image(
        icon.id(),
        Rect::from_center_size(center, Vec2::splat(size)),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

impl Workspace {
    #[cfg(feature = "updater")]
    pub(super) fn picking_provider(&self) -> bool {
        self.manage.picker
    }
    pub(super) fn reset_navigation(&mut self) {
        self.detail = None;
        self.manage.picker = false;
        self.secondary = false;
        self.help = false;
    }
    fn select(&mut self, page: usize) {
        self.reset_navigation();
        self.page = page;
        self.navigate = true;
    }
    pub(super) fn request_history(&mut self, ctx: &Context) {
        if self.pending.is_some() {
            self.read_again = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.history_state = HistoryState::Reading;
        self.pending = Some(rx);
        let host_filter = self.host_filter.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = history::load(host_filter.as_deref()).map_err(|err| {
                eprintln!("Burnrate: local history read failed: {err:#}");
            });
            let _ = tx.send(result.ok());
            ctx.request_repaint();
        });
    }
    pub(super) fn set_theme(&self, dark: bool) {
        use_dark(dark);
    }
    pub(super) fn mark_history_dirty(&mut self) {
        self.history_dirty = true;
    }
    /// Drop per-view query results that are cheap to rebuild when the dashboard hides.
    /// An open project/model drill-down keeps its state, filters and return path.
    pub(super) fn release_transient_caches(&mut self) {
        if !self.details.browsing() {
            self.details.invalidate();
        }
    }
    // Runs in App::logic even when the only visible UI is the menu bar icon.
    // The index is only read while a window can show it; syncs that finish
    // while hidden mark the history dirty and reload on the next show.
    pub(super) fn poll_history(&mut self, ctx: &Context, enabled: bool, ui_visible: bool) {
        if !enabled {
            self.history_state = HistoryState::Paused;
            self.pending = None;
            self.read_again = false;
            self.history_dirty = false;
            self.history = None;
            self.source = None;
            self.host_filter = None;
            self.side_mode = 0;
            self.details.invalidate();
            self.brush = Default::default();
            return;
        }
        // Use the existing index immediately, including on re-enable. A second
        // read follows LocalUsageUpdated once the slower source sync finishes.
        if ui_visible
            && self.pending.is_none()
            && (self.history_state == HistoryState::Paused
                || std::mem::take(&mut self.history_dirty))
        {
            self.request_history(ctx);
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Some(h)) => {
                    self.pending = None;
                    // Discard results produced for a superseded host filter and
                    // immediately re-read for the current selection.
                    if h.host_filter != self.host_filter {
                        self.read_again = true;
                    } else if let Some(ref selected) = self.host_filter
                        && !h.hosts.iter().any(|host| host.raw_host == *selected)
                    {
                        self.host_filter = None;
                        self.read_again = true;
                    } else {
                        self.history_state = HistoryState::Ready;
                        if h.hosts.len() <= 1 {
                            self.side_mode = 0;
                        }
                        let source = self
                            .source
                            .and_then(|i| self.history.as_ref()?.providers.get(i));
                        self.source = source
                            .and_then(|old| h.providers.iter().position(|p| p.ids == old.ids));
                        self.details.history_changed(self.history.take());
                        self.brush.cancel();
                        self.history = Some(h);
                    }
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    // A transient read failure must not erase a usable chart or leave
                    // a mismatched host filter label over the previous host's data.
                    self.pending = None;
                    self.host_filter = self.history.as_ref().and_then(|h| h.host_filter.clone());
                    self.history_state = HistoryState::Failed;
                }
                _ => {}
            }
            if self.pending.is_none() && std::mem::take(&mut self.read_again) {
                self.request_history(ctx);
            }
        }
    }
    pub(super) fn navigation(&mut self, ui: &mut Ui) -> bool {
        self.navigate = false;
        self.shortcuts(ui);
        if self.detail.is_none() && !self.help && !self.manage.picker {
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
                self.select(4);
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
                self.select(3);
                self.manage.picker = true;
            }
        }
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0, palette().bg);
        self.header(ui, area(0., 0., r.width(), 70.));
        ui.add_space(70.);
        self.navigate
    }
    pub(super) fn action(&mut self) -> Option<Action> {
        self.action.take().or_else(|| self.manage.action.take())
    }
    pub(super) fn background(&self) -> Color32 {
        palette().bg
    }
    pub(super) fn guide(&mut self, ui: &Ui) {
        if self.help {
            self.shortcut_guide(ui);
        }
    }
    pub(super) fn body(
        &mut self,
        ui: &mut Ui,
        accounts: &[AccountView],
        snapshots: &[UsageSnapshot],
    ) {
        let entries = entries(accounts, snapshots);
        let history = self.history.take();
        let r = Rect::from_min_max(
            pos2(0., ui.available_rect_before_wrap().top() + 6.),
            ui.ctx().content_rect().max,
        );
        let w = r.width() - 56.;
        let top = r.top();
        match self.page {
            0 => {
                let h = (r.height() * 0.33).clamp(252., 320.);
                let side = (w * 0.35).clamp(335., 476.);
                self.chart(
                    ui,
                    area(28., top, w - side - 18., h),
                    history.as_ref(),
                    None,
                );
                self.alerts(ui, area(r.right() - 28. - side, top, side, h), &entries);
                self.accounts(
                    ui,
                    area(28., top + h + 18., w, r.height() - h - 40.),
                    &entries,
                );
            }
            1 => self.resets(ui, area(28., top, w, r.height() - 24.), &entries),
            3 => self
                .manage
                .accounts(ui, area(28., top, w, r.height() - 24.), &entries),
            _ => self.insights(ui, area(28., top, w, r.height() - 24.), history.as_ref()),
        }

        if let Some(id) = &self.detail {
            if let Some(entry) = entries.iter().find(|e| &e.account.id == id) {
                self.details(ui, entry);
            } else {
                self.detail = None;
            }
        }
        self.manage.editor(ui, &entries);
        self.history = history;
    }
    pub(super) fn compact(&self) -> bool {
        self.dropdown.compact
    }
    pub(super) fn set_compact(&mut self, compact: bool) {
        self.dropdown.compact = compact;
    }
    /// Clears transient dropdown state (filter, expanded row) but keeps the
    /// user's compact/full layout choice.
    pub(super) fn reset_dropdown(&mut self) {
        let compact = self.dropdown.compact;
        self.dropdown = Default::default();
        self.dropdown.compact = compact;
    }
    pub(super) fn dropdown(
        &mut self,
        ui: &mut Ui,
        accounts: &[AccountView],
        snapshots: &[UsageSnapshot],
    ) -> Option<HudAction> {
        self.dropdown.contents(
            ui,
            &entries(accounts, snapshots),
            self.history.as_ref(),
            self.busy,
            self.update_available,
        )
    }
    fn header(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter();
        let y = r.center().y;
        p.rect_filled(r, 0, palette().bar);
        line(p, r.left_bottom(), r.right_bottom(), palette().rule);
        logo(ui, pos2(44., y), 43.);
        bold(p, 74., y, "Burnrate", 21., palette().text);
        let mut x = if r.width() < 1030. { 165. } else { 191. };
        for (i, label) in ["Overview", "Resets", "Insights", "Accounts", "Settings"]
            .iter()
            .enumerate()
        {
            let width = [122., 100., 107., 119., 109.][i];
            let tab = area(x, y - 18., width, 36.);
            let resp = click(ui, tab, ("page", i));
            if resp.clicked() {
                self.select(i);
            }
            let active = self.page == i;
            resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
            let color = if active {
                palette().peach
            } else {
                palette().soft
            };
            if active || resp.hovered() {
                p.rect_filled(
                    tab,
                    9,
                    if active {
                        palette().selected
                    } else {
                        palette().hover
                    },
                );
            }
            glyph(p, pos2(x + 23., y), [0, 1, 2, 7, 8][i], color);
            bold(p, x + 40., y, label, 14., color);
            x += width + 5.;
        }

        let label = ["Cards", "", "Summary", "Organize", ""][self.page];
        if !label.is_empty()
            && manage::button(
                ui,
                area(r.right() - 222., y - 17., 110., 34.),
                if self.secondary { "‹ Back" } else { label },
                false,
            )
        {
            self.secondary = !self.secondary;
            self.navigate = true;
        }
        if self.update_available
            && r.width() >= 1080.
            && manage::button(
                ui,
                area(r.right() - 325., y - 17., 96., 34.),
                "Update",
                true,
            )
        {
            self.action = Some(Action::Updates);
        }
        let help = click(
            ui,
            area(r.right() - 104., y - 17., 34., 34.),
            "shortcut-guide",
        );
        help.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Keyboard shortcuts"));
        if help.hovered() {
            p.rect_filled(help.rect, 9, palette().hover);
        }
        p.circle_stroke(help.rect.center(), 9., Stroke::new(1.4, palette().soft));
        centered(p, help.rect.center(), "?", 14., palette().soft);
        if help.on_hover_text("Keyboard shortcuts  ·  ⌘/").clicked() {
            self.help = true;
        }
        let refresh = area(r.right() - 62., y - 17., 34., 34.);
        let resp = click(ui, refresh, "reload")
            .on_hover_text("Refresh usage and local history. Skips billable AWS requests.");
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Refresh usage and history"));
        box_fill(
            p,
            refresh,
            9,
            if resp.hovered() {
                palette().hover
            } else {
                palette().panel
            },
        );
        glyph(
            p,
            refresh.center(),
            3,
            if self.busy {
                palette().peach
            } else {
                palette().text
            },
        );
        if resp.clicked() && !self.busy {
            self.action = Some(Action::Refresh);
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn cached_history_can_arrive_before_sync_and_survives_read_failure() {
        let ctx = Context::default();
        let (tx, rx) = mpsc::channel();
        let mut workspace = Workspace {
            syncing: true,
            history_state: HistoryState::Reading,
            pending: Some(rx),
            ..Default::default()
        };
        workspace.poll_history(&ctx, true, true);
        assert_eq!(workspace.history_state, HistoryState::Reading);
        tx.send(Some(History {
            local_host: "local".into(),
            host_filter: None,
            hosts: vec![],
            all_hosts: Default::default(),
            providers: vec![],
            first: Local::now().date_naive(),
            combined: Default::default(),
        }))
        .unwrap();
        workspace.poll_history(&ctx, true, true);
        assert_eq!(workspace.history_state, HistoryState::Ready);
        assert!(workspace.history.is_some() && workspace.syncing);

        workspace.syncing = false;
        let (tx, rx) = mpsc::channel();
        workspace.pending = Some(rx);
        tx.send(None).unwrap();
        workspace.poll_history(&ctx, true, true);
        assert_eq!(workspace.history_state, HistoryState::Failed);
        assert!(workspace.history.is_some());
        workspace.poll_history(&ctx, false, true);
        assert_eq!(workspace.history_state, HistoryState::Paused);
        assert!(workspace.history.is_none());
    }

    #[test]
    fn disabling_history_detaches_pending_reader_and_cancels_follow_up() {
        let (tx, rx) = mpsc::channel();
        let mut workspace = Workspace {
            pending: Some(rx),
            history_state: HistoryState::Reading,
            ..Default::default()
        };
        let ctx = Context::default();
        workspace.request_history(&ctx);
        assert!(workspace.read_again);
        workspace.poll_history(&ctx, false, true);
        assert!(!workspace.read_again);
        assert!(tx.send(None).is_err());
        assert_eq!(workspace.history_state, HistoryState::Paused);
    }

    #[test]
    fn hidden_windows_defer_history_reads_until_shown() {
        let ctx = Context::default();
        let mut workspace = Workspace::default();
        workspace.poll_history(&ctx, true, false);
        assert!(workspace.pending.is_none());
        assert_eq!(workspace.history_state, HistoryState::Paused);

        workspace.poll_history(&ctx, true, true);
        assert!(workspace.pending.is_some());
        assert_eq!(workspace.history_state, HistoryState::Reading);

        // A sync that finishes while hidden reloads once, on the next show.
        workspace.pending = None;
        workspace.history_state = HistoryState::Ready;
        workspace.mark_history_dirty();
        workspace.poll_history(&ctx, true, false);
        assert!(workspace.pending.is_none() && workspace.history_dirty);
        workspace.poll_history(&ctx, true, true);
        assert!(workspace.pending.is_some() && !workspace.history_dirty);
    }

    #[test]
    fn reset_dropdown_keeps_compact_choice_but_clears_transient_state() {
        let mut workspace = Workspace::default();
        workspace.set_compact(true);
        workspace.dropdown.filter = 2;
        workspace.dropdown.expanded = Some("account".into());
        workspace.reset_dropdown();
        assert!(workspace.compact());
        assert_eq!(workspace.dropdown.filter, 0);
        assert!(workspace.dropdown.expanded.is_none());
        workspace.set_compact(false);
        workspace.reset_dropdown();
        assert!(!workspace.compact());
    }
}
