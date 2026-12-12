//! Main egui application shell (`BurnrateApp`), multi-viewport HUD popover,
//! sidebar navigation, tray event loop, and Tokio async bridge.

mod account_detail_view;
mod accounts_view;
mod dashboard;
mod format;
mod hud;
mod insights_view;
#[cfg(test)]
mod layout_tests;
mod provider_icons;
mod settings_view;
mod theme;
mod widgets;

use std::{
    collections::HashSet,
    sync::{Arc, mpsc as std_mpsc},
    time::{Duration, Instant},
};

use egui::{
    CornerRadius, Frame, Key, Margin, Modifiers, Pos2, RichText, Stroke, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};
use tokio::sync::mpsc;

use crate::{
    models::{
        AccountInput, AccountView, AppSettings, AwsApiUsageStats, DashboardState, LocalUsageReport,
        LoginMethod, ProviderKind, SnapshotStatus, UsageSnapshot,
    },
    providers::FetchMode,
    state::{AppState, BackendEvent},
    tray::{self, TrayAction, TrayClickAnchor, TrayHandle},
    updater,
};

use self::{
    account_detail_view::DetailAction,
    accounts_view::{AccountEditorState, AccountsAction, ActiveLoginUi},
    dashboard::{DashboardAction, DashboardFilter},
    hud::HudAction,
    insights_view::InsightsAction,
    settings_view::{SettingsAction, UpdateUiState},
    theme::Palette,
};

const HUD_REOPEN_GUARD: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Dashboard,
    Insights,
    Accounts,
    Settings,
}

impl NavTab {
    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Insights => "Local Insights",
            Self::Accounts => "Accounts",
            Self::Settings => "Settings",
        }
    }
}

pub(crate) struct BurnrateApp {
    state: Arc<AppState>,
    runtime: Arc<tokio::runtime::Runtime>,
    event_tx: mpsc::UnboundedSender<BackendEvent>,
    event_rx: mpsc::UnboundedReceiver<BackendEvent>,
    tray_rx: std_mpsc::Receiver<TrayAction>,
    tray_handle: Option<TrayHandle>,
    wake_ui: Arc<dyn Fn() + Send + Sync>,

    // Live UI data
    accounts: Vec<AccountView>,
    snapshots: Vec<UsageSnapshot>,
    settings: AppSettings,
    aws_api_usage: AwsApiUsageStats,
    local_usage: Option<LocalUsageReport>,
    status_error: Option<String>,

    // Async busy flags
    busy_dashboard: bool,
    pending_dashboard_refresh: Option<FetchMode>,
    busy_insights: bool,
    fetching_accounts: HashSet<String>,

    // Navigation & window state
    active_tab: NavTab,
    main_visible: bool,
    hud_open: bool,
    hud_had_focus: bool,
    hud_window_configured: bool,
    hud_needs_close_pass: bool,
    hud_anchor: Option<Pos2>,
    hud_max_height: f32,
    hud_last_height: f32,
    hud_last_closed_at: Option<Instant>,
    hud_expanded_id: Option<String>,
    pending_quit: bool,

    // Sub-view state
    selected_account_id: Option<String>,
    dashboard_filter: DashboardFilter,
    dashboard_search: String,
    account_editor: Option<AccountEditorState>,
    editor_focus_frames: u8,
    editor_activate_app: bool,
    confirm_delete_id: Option<String>,
    login_ui: Option<ActiveLoginUi>,
    login_focus_frames: u8,
    login_activate_app: bool,
    dialog_needs_close_pass: bool,
    update_state: UpdateUiState,

    // Scheduler bookkeeping
    last_background_tick: Instant,
    last_insights_tick: Instant,
    applied_dark_mode: Option<bool>,
    applied_theme_pref: Option<crate::models::ThemePreference>,
    logo_texture: Option<egui::TextureHandle>,
    macos_menu_patched: bool,
}

impl BurnrateApp {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        state: Arc<AppState>,
        runtime: Arc<tokio::runtime::Runtime>,
        requested_start_hidden: bool,
    ) -> Self {
        let initial: DashboardState = state.initial_cached_dashboard();
        // Only enable OS desktop notifications in the GUI shell (after seeding
        // deduplication state from startup cache above).
        state.enable_desktop_notifications();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (tray_tx, tray_rx) = std_mpsc::channel();

        let ctx_for_wake = cc.egui_ctx.clone();
        let wake_ui: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ctx_for_wake.request_repaint();
        });

        let tray_handle = match TrayHandle::install(tray_tx, {
            let wake = wake_ui.clone();
            move || wake()
        }) {
            Ok(handle) => {
                handle.update_summary(&initial.tray_summary);
                Some(handle)
            }
            Err(err) => {
                eprintln!("Burnrate: system tray unavailable: {err:#}");
                None
            }
        };

        // Only stay hidden at launch if the system tray icon actually installed.
        let start_hidden = requested_start_hidden && tray_handle.is_some();
        if start_hidden {
            tray::apply_activation_policy(initial.settings.hide_from_dock);
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Visible(false));
        } else {
            tray::apply_activation_policy(false);
            tray::set_dock_icon_if_unbundled();
            if requested_start_hidden {
                cc.egui_ctx
                    .send_viewport_cmd(ViewportCommand::Visible(true));
            }
        }

        let mut app = Self {
            state,
            runtime,
            event_tx,
            event_rx,
            tray_rx,
            tray_handle,
            wake_ui,
            accounts: initial.accounts,
            snapshots: initial.snapshots,
            settings: initial.settings,
            aws_api_usage: initial.aws_api_usage,
            local_usage: None,
            status_error: None,
            busy_dashboard: false,
            pending_dashboard_refresh: None,
            busy_insights: false,
            fetching_accounts: HashSet::new(),
            active_tab: NavTab::Dashboard,
            main_visible: !start_hidden,
            hud_open: false,
            hud_had_focus: false,
            hud_window_configured: false,
            hud_needs_close_pass: false,
            hud_anchor: None,
            hud_max_height: 740.0,
            hud_last_height: 0.0,
            hud_last_closed_at: None,
            hud_expanded_id: None,
            pending_quit: false,
            selected_account_id: None,
            dashboard_filter: DashboardFilter::All,
            dashboard_search: String::new(),
            account_editor: None,
            editor_focus_frames: 0,
            editor_activate_app: false,
            confirm_delete_id: None,
            login_ui: None,
            login_focus_frames: 0,
            login_activate_app: false,
            dialog_needs_close_pass: false,
            update_state: UpdateUiState::default(),
            last_background_tick: Instant::now(),
            last_insights_tick: Instant::now(),
            applied_dark_mode: None,
            applied_theme_pref: None,
            logo_texture: load_logo_texture(&cc.egui_ctx),
            macos_menu_patched: false,
        };

        // Kick off initial scheduled refresh (respects AWS ManualOnly default!) + detached insights + update check.
        app.trigger_dashboard_refresh(FetchMode::Scheduled);
        if app.settings.local_insights {
            app.trigger_insights_refresh();
        }
        app.trigger_update_check(false);
        app
    }

    fn trigger_dashboard_refresh(&mut self, mode: FetchMode) {
        if self.busy_dashboard {
            // Queue a follow-up refresh instead of silently dropping settings/account updates.
            self.pending_dashboard_refresh = Some(match (self.pending_dashboard_refresh, mode) {
                (Some(FetchMode::ManualAll), _) | (_, FetchMode::ManualAll) => FetchMode::ManualAll,
                _ => mode,
            });
            return;
        }
        self.busy_dashboard = true;
        self.status_error = None;
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            let dashboard = state.dashboard(mode).await;
            let _ = tx.send(BackendEvent::DashboardUpdated(dashboard));
            wake();
        });
    }

    fn trigger_single_account_refresh(&mut self, account_id: String) {
        if !self.fetching_accounts.insert(account_id.clone()) {
            return;
        }
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            match state.refresh_single_account(&account_id).await {
                Ok(snapshot) => {
                    let aws_api_usage = state.aws_api_usage();
                    let _ = tx.send(BackendEvent::AccountSnapshotUpdated {
                        snapshot,
                        aws_api_usage,
                    });
                }
                Err(err) => {
                    let _ = tx.send(BackendEvent::StatusError(err.to_string()));
                }
            }
            wake();
        });
    }

    fn trigger_insights_refresh(&mut self) {
        if self.busy_insights {
            return;
        }
        self.busy_insights = true;
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            let report = state.local_usage().await;
            let _ = tx.send(BackendEvent::LocalUsageUpdated(report));
            wake();
        });
    }

    fn trigger_update_check(&mut self, manual: bool) {
        if self.update_state.checking {
            return;
        }
        self.update_state.checking = true;
        if manual {
            self.update_state.up_to_date_note = None;
            self.update_state.error = None;
        }
        let channel = self.settings.update_channel;
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            let result = updater::check_for_updates(channel)
                .await
                .map_err(|err| err.to_string());
            let _ = tx.send(BackendEvent::UpdateChecked { manual, result });
            wake();
        });
    }

    fn handle_detect_accounts(&mut self) {
        match self.state.detect_accounts() {
            Ok(accounts) => {
                self.accounts = accounts;
                self.status_error = None;
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => self.status_error = Some(err.to_string()),
        }
    }

    fn handle_save_account(&mut self, input: AccountInput) {
        match self.state.save_account(input) {
            Ok(accounts) => {
                self.accounts = accounts;
                self.status_error = None;
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => self.status_error = Some(err.to_string()),
        }
    }

    fn handle_save_settings(&mut self, next: AppSettings) {
        match self.state.save_settings(next) {
            Ok(saved) => {
                let insights_turned_on = !self.settings.local_insights && saved.local_insights;
                self.settings = saved;
                self.aws_api_usage = self.state.aws_api_usage();
                if !self.main_visible {
                    tray::apply_activation_policy(self.settings.hide_from_dock);
                }
                if insights_turned_on {
                    self.trigger_insights_refresh();
                }
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => self.status_error = Some(err.to_string()),
        }
    }

    fn handle_start_login(
        &mut self,
        provider: ProviderKind,
        method: LoginMethod,
        label: String,
        reauth_id: Option<String>,
    ) {
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        let result = self
            .runtime
            .block_on(state.start_account_login(provider, method, label, reauth_id, tx, wake));
        match result {
            Ok(view) => {
                self.accounts = self.state.list_accounts();
                self.login_ui = Some(ActiveLoginUi {
                    account_id: view.id,
                    provider,
                    method,
                    url: None,
                    device_code: None,
                    needs_code: false,
                    code_input: String::new(),
                    log_lines: vec!["Starting provider CLI sign-in…".to_string()],
                    error: None,
                });
                self.login_focus_frames = 3;
            }
            Err(err) => {
                self.status_error = Some(err.to_string());
            }
        }
    }

    fn open_account_editor(&mut self, id: &str, activate_app: bool) {
        if let Some(acc) = self.accounts.iter().find(|a| a.id == id).cloned() {
            let snap = self.snapshots.iter().find(|s| s.account_id == id);
            self.account_editor = Some(AccountEditorState::from_account(
                &acc,
                snap,
                self.settings.default_notification_threshold_pct,
            ));
            self.editor_focus_frames = 3;
            self.editor_activate_app = activate_app;
        }
    }

    fn open_new_account_editor(&mut self) {
        self.account_editor = Some(AccountEditorState::new_blank(
            self.settings.default_notification_threshold_pct,
        ));
        self.editor_focus_frames = 3;
        self.editor_activate_app = false;
    }

    fn handle_accounts_action(&mut self, action: AccountsAction) {
        match action {
            AccountsAction::DetectAccounts => self.handle_detect_accounts(),
            AccountsAction::SaveAccount(input) => {
                self.handle_save_account(*input);
            }
            AccountsAction::ToggleAccount { id, enabled } => {
                match self.state.toggle_account(&id, enabled) {
                    Ok(accounts) => {
                        self.accounts = accounts;
                        self.trigger_dashboard_refresh(FetchMode::Scheduled);
                    }
                    Err(err) => self.status_error = Some(err.to_string()),
                }
            }
            AccountsAction::RemoveAccount(id) => {
                if self.selected_account_id.as_deref() == Some(id.as_str()) {
                    self.selected_account_id = None;
                }
                if self
                    .account_editor
                    .as_ref()
                    .and_then(|e| e.editing_id.as_deref())
                    == Some(id.as_str())
                {
                    self.account_editor = None;
                    self.editor_focus_frames = 0;
                    self.dialog_needs_close_pass = true;
                }
                self.trigger_remove_account(id, false);
            }
            AccountsAction::LogoutAccount(id) => {
                if self.selected_account_id.as_deref() == Some(id.as_str()) {
                    self.selected_account_id = None;
                }
                if self
                    .account_editor
                    .as_ref()
                    .and_then(|e| e.editing_id.as_deref())
                    == Some(id.as_str())
                {
                    self.account_editor = None;
                    self.editor_focus_frames = 0;
                    self.dialog_needs_close_pass = true;
                }
                self.trigger_remove_account(id, true);
            }
            AccountsAction::ReorderAccounts(ids) => match self.state.reorder_accounts(&ids) {
                Ok(accounts) => {
                    self.accounts = accounts;
                    self.snapshots.sort_by_key(|s| {
                        ids.iter()
                            .position(|id| id == &s.account_id)
                            .unwrap_or(usize::MAX)
                    });
                }
                Err(err) => self.status_error = Some(err.to_string()),
            },
            AccountsAction::OpenDetail(id) => {
                self.selected_account_id = Some(id);
            }
            AccountsAction::OpenAddAccount => {
                self.open_new_account_editor();
            }
            AccountsAction::EditAccount(id) => {
                self.open_account_editor(&id, false);
            }
            AccountsAction::StartLogin {
                provider,
                method,
                label,
                reauth_id,
            } => {
                self.handle_start_login(provider, method, label, reauth_id);
            }
            AccountsAction::SubmitLoginCode { id, code } => {
                if let Err(err) = self.state.submit_account_login_code(&id, code)
                    && let Some(login) = self.login_ui.as_mut()
                {
                    login.error = Some(err.to_string());
                }
            }
            AccountsAction::CancelLogin(id) => {
                if let Ok((_, accounts)) = self.state.cancel_account_login(&id) {
                    self.accounts = accounts;
                }
            }
        }
    }

    fn render_dialog_viewports(&mut self, ctx: &egui::Context, palette: Palette) {
        // 1. Native macOS / OS window for Add / Edit Account
        if self.account_editor.is_some() {
            let editor_id = ViewportId::from_hash_of("burnrate_account_editor");
            let title = self
                .account_editor
                .as_ref()
                .map(|s| {
                    if s.editing_id.is_some() {
                        format!("Edit Account — {}", s.label)
                    } else {
                        "Add Account".to_string()
                    }
                })
                .unwrap_or_else(|| "Account".to_string());
            let builder = ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([560.0, 680.0])
                .with_min_inner_size([480.0, 460.0])
                .with_active(true)
                .with_resizable(true);
            theme::sync_viewport_theme(ctx, editor_id, self.settings.theme);

            let mut pending_action: Option<AccountsAction> = None;
            let mut close_editor = false;
            let settings_snapshot = self.settings.clone();

            ctx.show_viewport_immediate(editor_id, builder, |ui, _| {
                if ui.input(|i| i.viewport().close_requested())
                    || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W))
                {
                    close_editor = true;
                }
                if let Some(state) = self.account_editor.as_mut() {
                    let (act, close) = accounts_view::render_account_editor_window(
                        ui,
                        palette,
                        state,
                        &settings_snapshot,
                    );
                    if let Some(a) = act {
                        pending_action = Some(a);
                    }
                    if close {
                        close_editor = true;
                    }
                    // Handle Escape safely after widgets so ComboBox popups & focused text
                    // inputs consume Escape first; cancel `confirm_remove` before closing.
                    if !close_editor
                        && !ui.ctx().egui_wants_keyboard_input()
                        && !egui::Popup::is_any_open(ui.ctx())
                        && ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        if state.confirm_remove {
                            state.confirm_remove = false;
                        } else {
                            close_editor = true;
                        }
                    }
                }
            });

            if self.editor_focus_frames > 0 && !close_editor {
                self.editor_focus_frames -= 1;
                if self.editor_activate_app {
                    tray::activate_app();
                }
                ctx.send_viewport_cmd_to(editor_id, ViewportCommand::Visible(true));
                ctx.send_viewport_cmd_to(editor_id, ViewportCommand::Focus);
                ctx.request_repaint();
            }

            if close_editor {
                self.account_editor = None;
                self.editor_focus_frames = 0;
                self.editor_activate_app = false;
                self.dialog_needs_close_pass = true;
                if !self.main_visible && self.login_ui.is_none() && self.settings.hide_from_dock {
                    tray::apply_activation_policy(true);
                }
                ctx.request_repaint();
            }
            if let Some(action) = pending_action {
                self.handle_accounts_action(action);
            }
        }

        // 2. Native macOS / OS window for Interactive CLI Login / Device Auth
        if self.login_ui.is_some() {
            let login_id = ViewportId::from_hash_of("burnrate_login_dialog");
            let title = self
                .login_ui
                .as_ref()
                .map(|l| format!("Sign in — {}", l.provider.display_name()))
                .unwrap_or_else(|| "Sign in".to_string());
            let builder = ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([460.0, 380.0])
                .with_min_inner_size([400.0, 280.0])
                .with_active(true)
                .with_resizable(true);
            theme::sync_viewport_theme(ctx, login_id, self.settings.theme);

            let mut pending_action: Option<AccountsAction> = None;
            let mut close_login = false;
            let mut dismissed_by_key_or_chrome = false;

            ctx.show_viewport_immediate(login_id, builder, |ui, _| {
                if ui.input(|i| i.viewport().close_requested())
                    || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W))
                {
                    close_login = true;
                    dismissed_by_key_or_chrome = true;
                }
                if let Some(login) = self.login_ui.as_mut() {
                    let (act, close) = accounts_view::render_login_window(ui, palette, login);
                    if let Some(a) = act {
                        pending_action = Some(a);
                    }
                    if close {
                        close_login = true;
                    }
                    if !close_login
                        && !ui.ctx().egui_wants_keyboard_input()
                        && !egui::Popup::is_any_open(ui.ctx())
                        && ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        close_login = true;
                        dismissed_by_key_or_chrome = true;
                    }
                }
            });

            if self.login_focus_frames > 0 && !close_login {
                self.login_focus_frames -= 1;
                if self.login_activate_app {
                    tray::activate_app();
                }
                ctx.send_viewport_cmd_to(login_id, ViewportCommand::Visible(true));
                ctx.send_viewport_cmd_to(login_id, ViewportCommand::Focus);
                ctx.request_repaint();
            }

            if close_login {
                if dismissed_by_key_or_chrome
                    && pending_action.is_none()
                    && let Some(login) = self.login_ui.as_ref()
                {
                    pending_action = Some(AccountsAction::CancelLogin(login.account_id.clone()));
                }
                self.login_ui = None;
                self.login_focus_frames = 0;
                self.login_activate_app = false;
                self.dialog_needs_close_pass = true;
                if !self.main_visible
                    && self.account_editor.is_none()
                    && self.settings.hide_from_dock
                {
                    tray::apply_activation_policy(true);
                }
                ctx.request_repaint();
            }
            if let Some(action) = pending_action {
                self.handle_accounts_action(action);
            }
        }
    }

    fn show_main_window(&mut self, ctx: &egui::Context, tab: Option<NavTab>) {
        if let Some(t) = tab {
            self.active_tab = t;
            self.selected_account_id = None;
        }
        self.main_visible = true;
        tray::apply_activation_policy(false);
        tray::set_dock_icon_if_unbundled();
        tray::activate_app();
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn hide_main_window(&mut self, ctx: &egui::Context) {
        self.main_visible = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        if self.settings.hide_from_dock && self.account_editor.is_none() && self.login_ui.is_none()
        {
            tray::apply_activation_policy(true);
        }
    }

    fn toggle_hud(&mut self, ctx: &egui::Context, anchor: Option<TrayClickAnchor>) {
        if self.hud_open {
            self.close_hud(ctx);
            return;
        }
        if self
            .hud_last_closed_at
            .is_some_and(|t| t.elapsed() < HUD_REOPEN_GUARD)
        {
            return;
        }
        let resolved_anchor =
            anchor.or_else(|| self.tray_handle.as_ref().and_then(TrayHandle::anchor));
        let (pos, max_h) = tray::compute_hud_placement(
            resolved_anchor,
            hud::HUD_WIDTH,
            ctx.pixels_per_point(),
            ctx.zoom_factor(),
        );
        self.hud_anchor = pos;
        self.hud_max_height = max_h;
        self.hud_last_height = 0.0;
        self.hud_had_focus = false;
        self.hud_window_configured = false;
        self.hud_needs_close_pass = false;
        self.hud_open = true;
        tray::set_hud_open_flag(true);
        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
    }

    fn close_hud(&mut self, ctx: &egui::Context) {
        if self.hud_open {
            self.hud_open = false;
            self.hud_had_focus = false;
            self.hud_window_configured = false;
            self.hud_needs_close_pass = true;
            tray::set_hud_open_flag(false);
            self.hud_last_closed_at = Some(Instant::now());
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint();
        }
    }

    fn trigger_remove_account(&mut self, id: String, logout: bool) {
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.snapshots.retain(|s| s.account_id != id);
        self.runtime.spawn(async move {
            let res = if logout {
                state.logout_account(&id).await
            } else {
                state.remove_account(&id).await
            };
            match res {
                Ok(accounts) => {
                    let _ = tx.send(BackendEvent::AccountsMutated(accounts));
                }
                Err(err) => {
                    let _ = tx.send(BackendEvent::StatusError(err.to_string()));
                }
            }
            wake();
        });
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(action) = self.tray_rx.try_recv() {
            match action {
                TrayAction::ToggleHud { anchor } => self.toggle_hud(ctx, anchor),
                TrayAction::DismissHud => self.close_hud(ctx),
                TrayAction::OpenDashboard => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, None);
                }
                TrayAction::RefreshFree => self.trigger_dashboard_refresh(FetchMode::ManualAll),
                TrayAction::CheckUpdates => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Settings));
                    self.trigger_update_check(true);
                }
                TrayAction::Quit => {
                    self.pending_quit = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                BackendEvent::DashboardUpdated(dashboard) => {
                    self.busy_dashboard = false;
                    self.accounts = dashboard.accounts;
                    self.snapshots = dashboard.snapshots;
                    self.aws_api_usage = dashboard.aws_api_usage;
                    if let Some(ref tray) = self.tray_handle {
                        tray.update_summary(&dashboard.tray_summary);
                    }
                    if let Some(next_mode) = self.pending_dashboard_refresh.take() {
                        self.trigger_dashboard_refresh(next_mode);
                    }
                }
                BackendEvent::AccountsMutated(accounts) => {
                    self.accounts = accounts;
                    let valid_ids: HashSet<&str> =
                        self.accounts.iter().map(|a| a.id.as_str()).collect();
                    self.snapshots
                        .retain(|s| valid_ids.contains(s.account_id.as_str()));
                    self.trigger_dashboard_refresh(FetchMode::Scheduled);
                }
                BackendEvent::AccountSnapshotUpdated {
                    snapshot,
                    aws_api_usage,
                } => {
                    self.fetching_accounts.remove(&snapshot.account_id);
                    self.aws_api_usage = aws_api_usage;
                    if let Some(slot) = self
                        .snapshots
                        .iter_mut()
                        .find(|s| s.account_id == snapshot.account_id)
                    {
                        *slot = snapshot;
                    } else {
                        self.snapshots.push(snapshot);
                    }
                    self.accounts = self.state.list_accounts();
                    let summary = tray::summarize(&self.snapshots);
                    if let Some(ref tray) = self.tray_handle {
                        tray.update_summary(&summary);
                    }
                }
                BackendEvent::LocalUsageUpdated(report) => {
                    self.busy_insights = false;
                    self.local_usage = Some(report);
                }
                BackendEvent::LoginProgress(prog) => {
                    if let Some(login) = self.login_ui.as_mut()
                        && login.account_id == prog.id
                    {
                        if let Some(url) = prog.url {
                            login.url = Some(url);
                        }
                        if let Some(code) = prog.device_code {
                            login.device_code = Some(code);
                        }
                        if prog.needs_code {
                            login.needs_code = true;
                        }
                        if !prog.line.is_empty() {
                            login.log_lines.push(prog.line);
                            if login.log_lines.len() > 30 {
                                login.log_lines.remove(0);
                            }
                        }
                    }
                }
                BackendEvent::LoginComplete(done) => {
                    if self
                        .login_ui
                        .as_ref()
                        .is_some_and(|l| l.account_id == done.id)
                    {
                        self.login_ui = None;
                        self.login_focus_frames = 0;
                        self.login_activate_app = false;
                        self.dialog_needs_close_pass = true;
                        if !self.main_visible
                            && self.account_editor.is_none()
                            && self.settings.hide_from_dock
                        {
                            tray::apply_activation_policy(true);
                        }
                        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                    }
                    self.accounts = self.state.list_accounts();
                }
                BackendEvent::LoginFailed(fail) => {
                    if let Some(login) = self.login_ui.as_mut()
                        && login.account_id == fail.id
                    {
                        login.error = Some(fail.error);
                    }
                    self.accounts = self.state.list_accounts();
                }
                BackendEvent::UpdateChecked { manual, result } => {
                    self.update_state.checking = false;
                    match result {
                        Ok(Some(info)) => {
                            self.update_state.available = Some(info);
                            self.update_state.up_to_date_note = None;
                            self.update_state.error = None;
                        }
                        Ok(None) => {
                            self.update_state.available = None;
                            if manual {
                                self.update_state.up_to_date_note = Some(format!(
                                    "You are up to date (v{}).",
                                    env!("CARGO_PKG_VERSION")
                                ));
                            }
                        }
                        Err(err) => {
                            if manual {
                                self.update_state.error = Some(err);
                            }
                        }
                    }
                }
                BackendEvent::StatusError(err) => {
                    self.status_error = Some(err);
                    self.fetching_accounts.clear();
                }
            }
        }

        // Background scheduler tick (runs even while hidden when woken!)
        let refresh_interval = Duration::from_secs(self.settings.default_refresh_secs.max(60));
        if self.last_background_tick.elapsed() >= refresh_interval {
            self.last_background_tick = Instant::now();
            self.trigger_dashboard_refresh(FetchMode::Scheduled);
        }
        let insights_interval = Duration::from_secs(self.settings.insights_refresh_secs.max(60));
        if self.settings.local_insights && self.last_insights_tick.elapsed() >= insights_interval {
            self.last_insights_tick = Instant::now();
            self.trigger_insights_refresh();
        }
    }

    fn render_hud_viewport(&mut self, ctx: &egui::Context, palette: Palette) {
        if !self.hud_open {
            return;
        }
        let desired_height = hud::ideal_hud_height(
            &self.accounts,
            &self.snapshots,
            self.local_usage.as_ref(),
            self.hud_expanded_id.as_deref(),
            self.hud_max_height,
        );
        let hud_id = ViewportId::from_hash_of("burnrate_tray_hud");
        let mut builder = ViewportBuilder::default()
            .with_title("Burnrate HUD")
            .with_inner_size([hud::HUD_WIDTH, desired_height])
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_active(false)
            .with_resizable(false)
            .with_taskbar(false);
        if let Some(pos) = self.hud_anchor {
            builder = builder.with_position(pos);
        }

        if (self.hud_last_height - desired_height).abs() > 1.0 && self.hud_last_height > 0.0 {
            ctx.send_viewport_cmd_to(
                hud_id,
                ViewportCommand::InnerSize(Vec2::new(hud::HUD_WIDTH, desired_height)),
            );
            // Re-assert top-left anchor right after resizing: on macOS NSWindow::setContentSize:
            // keeps the bottom-left corner fixed, which would push the HUD into the menu bar.
            if let Some(pos) = self.hud_anchor {
                ctx.send_viewport_cmd_to(hud_id, ViewportCommand::OuterPosition(pos));
            }
        }
        self.hud_last_height = desired_height;

        let mut pending_hud_action: Option<HudAction> = None;
        let mut dismissed_via_esc = false;
        let mut hud_focused: Option<bool> = None;

        ctx.show_viewport_immediate(hud_id, builder, |ui, _| {
            hud_focused = ui.input(|i| i.viewport().focused);
            if ui.input(|i| i.key_pressed(Key::Escape))
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q))
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W))
            {
                dismissed_via_esc = true;
            }
            if ui.input(|i| i.viewport().close_requested()) {
                dismissed_via_esc = true;
            }
            pending_hud_action = hud::render_hud(
                ui,
                palette,
                self.logo_texture.as_ref(),
                &self.accounts,
                &self.snapshots,
                self.local_usage.as_ref(),
                self.update_state.available.as_ref(),
                self.busy_dashboard,
                &self.fetching_accounts,
                &mut self.hud_expanded_id,
            );
        });

        if !self.hud_window_configured {
            self.hud_window_configured = tray::configure_macos_hud_window();
        }

        if hud_focused == Some(true) {
            self.hud_had_focus = true;
        } else if self.hud_had_focus && hud_focused == Some(false) {
            dismissed_via_esc = true;
        }

        if dismissed_via_esc {
            self.close_hud(ctx);
        }
        if let Some(action) = pending_hud_action {
            match action {
                HudAction::RefreshAllFree => self.trigger_dashboard_refresh(FetchMode::ManualAll),
                HudAction::RefreshSingleAccount(id) => self.trigger_single_account_refresh(id),
                HudAction::EditAccount(id) => {
                    self.close_hud(ctx);
                    self.open_account_editor(&id, true);
                    // Activate the app and raise the Edit Account window directly WITHOUT
                    // calling `show_main_window` (which would steal focus in front of the
                    // Edit dialog!).
                    tray::apply_activation_policy(false);
                    tray::set_dock_icon_if_unbundled();
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
                }
                HudAction::ReauthAccount(id) => {
                    self.close_hud(ctx);
                    if let Some(acc) = self.accounts.iter().find(|a| a.id == id).cloned() {
                        tray::apply_activation_policy(false);
                        tray::set_dock_icon_if_unbundled();
                        self.handle_start_login(
                            acc.provider,
                            LoginMethod::Browser,
                            acc.label,
                            Some(acc.id),
                        );
                        self.login_activate_app = true;
                        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                    }
                }
                HudAction::OpenDashboard => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Dashboard));
                }
                HudAction::OpenSettings => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Settings));
                }
                HudAction::CloseHud => self.close_hud(ctx),
            }
        }
    }
}

impl eframe::App for BurnrateApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);

        // Always request a paint pass while any child viewport (HUD or native
        // Account/Login dialog) is open OR closing — even when `main_visible == true` —
        // because Alt-Tabbing away occludes the root Dashboard window on macOS.
        if self.hud_open
            || self.hud_needs_close_pass
            || self.account_editor.is_some()
            || self.login_ui.is_some()
            || self.dialog_needs_close_pass
        {
            ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        }

        // Schedule periodic wakeup so countdowns and scheduled refreshes stay alive.
        if self.main_visible || self.hud_open {
            ctx.request_repaint_after(Duration::from_secs(15));
        } else {
            ctx.request_repaint_after(Duration::from_secs(60));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.hud_needs_close_pass = false;
        self.dialog_needs_close_pass = false;
        let ctx = ui.ctx().clone();
        if self.applied_theme_pref != Some(self.settings.theme) {
            theme::sync_window_theme(&ctx, self.settings.theme);
            self.applied_theme_pref = Some(self.settings.theme);
        }
        let palette = theme::resolve_palette(&ctx, self.settings.theme);
        if self.applied_dark_mode != Some(palette.is_dark) {
            theme::apply_theme(&ctx, palette);
            self.applied_dark_mode = Some(palette.is_dark);
            ctx.request_repaint();
        }

        if !self.macos_menu_patched {
            self.macos_menu_patched = tray::configure_macos_cmd_q_hides_to_tray();
        }
        if self.logo_texture.is_none() {
            self.logo_texture = load_logo_texture(&ctx);
        }

        // Intercept close button and Cmd/Ctrl+Q / Cmd/Ctrl+W on the main window →
        // hide to tray instead of quitting! Only "Quit Burnrate" in the tray menu exits.
        if !self.pending_quit && ui.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_main_window(&ctx);
        }

        // Always render child viewports (HUD popover + native Account/Login dialogs).
        self.render_hud_viewport(&ctx, palette);
        self.render_dialog_viewports(&ctx, palette);

        // When main window is hidden (only painting for HUD/dialogs), skip main window layout.
        if !self.main_visible {
            return;
        }

        // Keyboard shortcuts in main window
        if !self.pending_quit
            && (ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q))
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)))
        {
            self.hide_main_window(&ctx);
            return;
        }
        if self.selected_account_id.is_some()
            && self.account_editor.is_none()
            && self.login_ui.is_none()
            && ui.input(|i| i.key_pressed(Key::Escape))
        {
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.trigger_dashboard_refresh(FetchMode::ManualAll);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.active_tab = NavTab::Settings;
            self.selected_account_id = None;
        }

        // Left navigation sidebar (modern macOS sidebar aesthetic)
        let critical_count = self
            .snapshots
            .iter()
            .filter(|s| matches!(s.status, SnapshotStatus::Exhausted | SnapshotStatus::Error))
            .count();

        let mut quick_theme_change: Option<crate::models::ThemePreference> = None;

        egui::Panel::left("burnrate_sidebar")
            .resizable(false)
            .exact_size(214.0)
            .frame(
                Frame::NONE
                    .fill(palette.bg_sidebar)
                    .stroke(Stroke::new(1.0, palette.border))
                    .inner_margin(Margin::symmetric(14, 16)),
            )
            .show(ui, |ui| {
                // Brand header with real Burnrate app logo
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if let Some(tex) = &self.logo_texture {
                        ui.add(
                            egui::Image::new((tex.id(), Vec2::splat(32.0)))
                                .corner_radius(CornerRadius::same(7)),
                        );
                    } else {
                        let (badge_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(32.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(badge_rect, CornerRadius::same(8), palette.ember);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(
                            RichText::new("Burnrate")
                                .size(15.5)
                                .strong()
                                .color(palette.fg),
                        );
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(10.5)
                                .color(palette.fg_faint),
                        );
                    });
                });

                ui.add_space(18.0);

                for tab in [
                    NavTab::Dashboard,
                    NavTab::Insights,
                    NavTab::Accounts,
                    NavTab::Settings,
                ] {
                    let selected = self.active_tab == tab;
                    let fill = if selected {
                        palette.accent_soft
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let text_color = if selected {
                        palette.accent
                    } else {
                        palette.fg_soft
                    };
                    let mut label = RichText::new(tab.label()).size(13.0).color(text_color);
                    if selected {
                        label = label.strong();
                    }
                    let btn = egui::Button::new(label)
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(ui.available_width(), 32.0));
                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                        self.selected_account_id = None;
                    }
                    ui.add_space(2.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Toggle Quick HUD")
                                    .size(12.0)
                                    .color(palette.fg),
                            )
                            .fill(palette.bg_card)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(ui.available_width(), 30.0)),
                        )
                        .on_hover_text("Open/close the compact menu-bar HUD popover")
                        .clicked()
                    {
                        self.toggle_hud(&ctx, None);
                    }

                    // One-click macOS Appearance segmented switcher right in sidebar
                    let mut theme_draft = self.settings.theme;
                    if widgets::segmented_control(
                        ui,
                        palette,
                        &mut theme_draft,
                        &[
                            (crate::models::ThemePreference::System, "Auto"),
                            (crate::models::ThemePreference::Light, "Light"),
                            (crate::models::ThemePreference::Dark, "Dark"),
                        ],
                        true,
                    ) {
                        quick_theme_change = Some(theme_draft);
                    }

                    if let Some(upd) = &self.update_state.available
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("Update v{} available", upd.version))
                                        .size(11.5)
                                        .color(palette.ember),
                                )
                                .fill(palette.warn_bg)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(ui.available_width(), 26.0)),
                            )
                            .clicked()
                    {
                        self.active_tab = NavTab::Settings;
                    }

                    let summary_txt = if critical_count > 0 {
                        format!(
                            "{critical_count} critical alert{}",
                            if critical_count == 1 { "" } else { "s" }
                        )
                    } else {
                        format!("{} enabled accounts", self.snapshots.len())
                    };
                    ui.label(
                        RichText::new(summary_txt)
                            .size(11.0)
                            .color(if critical_count > 0 {
                                palette.crit
                            } else {
                                palette.fg_faint
                            }),
                    );
                });
            });

        if let Some(next_theme) = quick_theme_change {
            let mut next = self.settings.clone();
            next.theme = next_theme;
            self.handle_save_settings(next);
        }

        // Main content area
        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(palette.bg_root)
                    .inner_margin(Margin::same(18)),
            )
            .show(ui, |ui| {
                if let Some(err) = self.status_error.clone() {
                    Frame::NONE
                        .fill(palette.crit_bg)
                        .stroke(Stroke::new(1.0, palette.crit))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&err).size(12.5).color(palette.crit));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            self.status_error = None;
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(10.0);
                }

                let detail_account = self
                    .selected_account_id
                    .as_deref()
                    .and_then(|id| self.accounts.iter().find(|a| a.id == id).cloned());
                if self.selected_account_id.is_some() && detail_account.is_none() {
                    self.selected_account_id = None;
                }

                if let Some(account) = detail_account {
                    let snapshot = self
                        .snapshots
                        .iter()
                        .find(|s| s.account_id == account.id)
                        .cloned();
                    let multi_account_provider = self
                        .accounts
                        .iter()
                        .filter(|a| a.provider == account.provider)
                        .count()
                        > 1;
                    let is_fetching = self.fetching_accounts.contains(&account.id);
                    if let Some(detail_action) = account_detail_view::render_account_detail(
                        ui,
                        palette,
                        &account,
                        snapshot.as_ref(),
                        self.local_usage.as_ref(),
                        &self.settings,
                        multi_account_provider,
                        is_fetching,
                    ) {
                        match detail_action {
                            DetailAction::Back => {
                                self.selected_account_id = None;
                            }
                            DetailAction::RefreshAccount(id) => {
                                self.trigger_single_account_refresh(id);
                            }
                            DetailAction::EditAccount(id) => {
                                self.open_account_editor(&id, false);
                            }
                            DetailAction::ReauthAccount(id) => {
                                if let Some(acc) =
                                    self.accounts.iter().find(|a| a.id == id).cloned()
                                {
                                    self.handle_start_login(
                                        acc.provider,
                                        LoginMethod::Browser,
                                        acc.label,
                                        Some(acc.id),
                                    );
                                }
                            }
                        }
                    }
                } else {
                    match self.active_tab {
                        NavTab::Dashboard => {
                            if let Some(action) = dashboard::render_dashboard(
                                ui,
                                palette,
                                &self.accounts,
                                &self.snapshots,
                                &self.settings,
                                self.local_usage.as_ref(),
                                &self.aws_api_usage,
                                self.busy_dashboard,
                                &self.fetching_accounts,
                                &mut self.dashboard_filter,
                                &mut self.dashboard_search,
                            ) {
                                match action {
                                    DashboardAction::RefreshAllFree => {
                                        self.trigger_dashboard_refresh(FetchMode::ManualAll);
                                    }
                                    DashboardAction::RefreshSingleAccount(id) => {
                                        self.trigger_single_account_refresh(id);
                                    }
                                    DashboardAction::DetectAccounts => {
                                        self.handle_detect_accounts()
                                    }
                                    DashboardAction::OpenAddAccount => {
                                        self.open_new_account_editor();
                                    }
                                    DashboardAction::EditAccount(id) => {
                                        self.open_account_editor(&id, false);
                                    }
                                    DashboardAction::ReauthAccount(id) => {
                                        if let Some(acc) =
                                            self.accounts.iter().find(|a| a.id == id).cloned()
                                        {
                                            self.handle_start_login(
                                                acc.provider,
                                                LoginMethod::Browser,
                                                acc.label,
                                                Some(acc.id),
                                            );
                                        }
                                    }
                                    DashboardAction::ReorderAccounts(ids) => {
                                        self.handle_accounts_action(
                                            AccountsAction::ReorderAccounts(ids),
                                        );
                                    }
                                    DashboardAction::OpenDetail(id) => {
                                        self.selected_account_id = Some(id);
                                    }
                                }
                            }
                        }
                        NavTab::Insights => {
                            if let Some(action) = insights_view::render_insights(
                                ui,
                                palette,
                                self.settings.local_insights,
                                self.local_usage.as_ref(),
                                self.busy_insights,
                            ) {
                                match action {
                                    InsightsAction::RefreshInsights => {
                                        self.trigger_insights_refresh()
                                    }
                                    InsightsAction::ToggleInsights(enabled) => {
                                        let mut next = self.settings.clone();
                                        next.local_insights = enabled;
                                        self.handle_save_settings(next);
                                    }
                                }
                            }
                        }
                        NavTab::Accounts => {
                            if let Some(action) = accounts_view::render_accounts(
                                ui,
                                palette,
                                &self.accounts,
                                &self.snapshots,
                                &self.settings,
                                &mut self.confirm_delete_id,
                                self.busy_dashboard,
                            ) {
                                self.handle_accounts_action(action);
                            }
                        }
                        NavTab::Settings => {
                            if let Some(action) = settings_view::render_settings(
                                ui,
                                palette,
                                &self.settings,
                                &self.aws_api_usage,
                                &self.update_state,
                            ) {
                                match action {
                                    SettingsAction::SaveSettings(next) => {
                                        self.handle_save_settings(next);
                                    }
                                    SettingsAction::CheckForUpdates => {
                                        self.trigger_update_check(true);
                                    }
                                    SettingsAction::SendTestNotification => {
                                        crate::notifications::send_test_notification();
                                    }
                                }
                            }
                        }
                    }
                }
            });
    }
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    const LOGO_PNG: &[u8] = include_bytes!("../../icons/128x128@2x.png");
    let decoded = image::load_from_memory(LOGO_PNG).ok()?.into_rgba8();
    let (w, h) = decoded.dimensions();
    let color_image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &decoded);
    Some(ctx.load_texture(
        "burnrate_app_logo",
        color_image,
        egui::TextureOptions::LINEAR,
    ))
}
