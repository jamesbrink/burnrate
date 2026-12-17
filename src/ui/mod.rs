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

#[cfg(feature = "updater")]
use crate::updater;
use crate::{
    agent_skill::{self, SkillEnv},
    autostart, ipc,
    models::{
        AccountInput, AccountNotificationConfig, AccountView, AppSettings, AwsApiUsageStats,
        DashboardState, LocalUsageReport, LoginMethod, ProviderKind, RefreshPolicy, SnapshotStatus,
        UsageSnapshot,
    },
    providers::FetchMode,
    state::{AppState, BackendEvent},
    tray::{self, TrayAction, TrayClickAnchor, TrayHandle},
};

use self::{
    account_detail_view::DetailAction,
    accounts_view::{AccountEditorState, AccountsAction, ActiveLoginUi},
    dashboard::{DashboardAction, DashboardFilter},
    hud::HudAction,
    insights_view::InsightsAction,
    settings_view::{AgentIntegrationUiState, SettingsAction, UpdateUiState},
    theme::Palette,
};

const HUD_REOPEN_GUARD: Duration = Duration::from_millis(250);
#[cfg(feature = "updater")]
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(4 * 3600);

type HudLayoutKey = (
    usize,
    Option<String>,
    bool,
    usize,
    Option<(SnapshotStatus, usize, bool)>,
);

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
    status_notice: Option<String>,
    open_at_login: bool,
    sending_test_notif: bool,
    test_notif_feedback: Option<Result<String, String>>,

    // Async busy flags
    busy_dashboard: bool,
    pending_dashboard_refresh: Option<FetchMode>,
    busy_insights: bool,
    fetching_accounts: HashSet<String>,

    // Navigation & window state
    active_tab: NavTab,
    main_visible: bool,
    main_focus_frames: u8,
    hud_open: bool,
    hud_had_focus: bool,
    hud_window_configured: bool,
    hud_needs_close_pass: bool,
    hud_anchor: Option<Pos2>,
    hud_max_height: f32,
    hud_last_height: f32,
    hud_measured_height: Option<f32>,
    hud_layout_key: HudLayoutKey,
    hud_last_closed_at: Option<Instant>,
    hud_expanded_id: Option<String>,
    pending_quit: bool,

    // Sub-view state
    selected_account_id: Option<String>,
    detail_return_tab: NavTab,
    dashboard_filter: DashboardFilter,
    dashboard_search: String,
    focus_dashboard_search: bool,
    account_editor: Option<AccountEditorState>,
    editor_focus_frames: u8,
    editor_activate_app: bool,
    confirm_delete_id: Option<String>,
    login_ui: Option<ActiveLoginUi>,
    login_focus_frames: u8,
    login_activate_app: bool,
    dialog_needs_close_pass: bool,
    scroll_settings_to_updates_frames: u8,
    agent_state: AgentIntegrationUiState,
    _ipc_server: Option<ipc::IpcServerHandle>,
    update_state: UpdateUiState,
    #[cfg(feature = "updater")]
    update_capability: updater::SelfUpdateCapability,
    #[cfg(feature = "updater")]
    auto_install_failed_release_id: Option<String>,
    #[cfg(feature = "updater")]
    update_check_seq: u64,

    // Scheduler bookkeeping
    last_background_tick: Instant,
    last_insights_tick: Instant,
    #[cfg(feature = "updater")]
    last_update_check: Instant,
    applied_dark_mode: Option<bool>,
    applied_theme_pref: Option<crate::models::ThemePreference>,
    logo_texture: Option<egui::TextureHandle>,
    macos_menu_patched: bool,
    macos_main_window_opaque: bool,
}

impl BurnrateApp {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        state: Arc<AppState>,
        runtime: Arc<tokio::runtime::Runtime>,
        requested_start_hidden: bool,
    ) -> Self {
        theme::install_system_fonts(&cc.egui_ctx);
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

        {
            let notif_tx = tray_tx.clone();
            let notif_wake = Arc::clone(&wake_ui);
            crate::notifications::install_notification_click_handler(move |account_id| {
                let _ = notif_tx.send(TrayAction::OpenFromNotification { account_id });
                notif_wake();
            });
        }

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
        let hide_dock = initial.settings.hide_from_dock && tray_handle.is_some();
        tray::apply_activation_policy(hide_dock);
        if !hide_dock {
            tray::set_dock_icon_if_unbundled();
        }
        if start_hidden {
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Visible(false));
        } else if requested_start_hidden {
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Visible(true));
        }

        #[cfg(feature = "updater")]
        let update_capability = updater::self_update_capability();
        #[cfg(feature = "updater")]
        if let Some(target) = update_capability.target() {
            updater::cleanup_stale_backups(target);
        }
        #[cfg(feature = "updater")]
        let initial_update_state = UpdateUiState {
            self_update_supported: update_capability.target().is_some(),
            self_update_unsupported_reason: update_capability
                .unsupported_reason()
                .map(str::to_string),
            ..UpdateUiState::default()
        };
        #[cfg(not(feature = "updater"))]
        let initial_update_state = UpdateUiState::default();

        let mut agent_state = AgentIntegrationUiState::default();
        if let Ok(skill_env) = SkillEnv::current() {
            agent_state.sync_from_status(agent_skill::inspect_status(&skill_env));
        }
        let ipc_server = match ipc::start_server(
            &runtime,
            Arc::clone(&state),
            event_tx.clone(),
            Arc::clone(&wake_ui),
        ) {
            Ok(handle) => handle,
            Err(err) => {
                eprintln!("Burnrate: local IPC socket unavailable: {err:#}");
                None
            }
        };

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
            status_notice: None,
            open_at_login: autostart::is_enabled(),
            sending_test_notif: false,
            test_notif_feedback: None,
            busy_dashboard: false,
            pending_dashboard_refresh: None,
            busy_insights: false,
            fetching_accounts: HashSet::new(),
            active_tab: NavTab::Dashboard,
            main_visible: !start_hidden,
            main_focus_frames: 0,
            hud_open: false,
            hud_had_focus: false,
            hud_window_configured: false,
            hud_needs_close_pass: false,
            hud_anchor: None,
            hud_max_height: 740.0,
            hud_last_height: 0.0,
            hud_measured_height: None,
            hud_layout_key: (0, None, false, 0, None),
            hud_last_closed_at: None,
            hud_expanded_id: None,
            pending_quit: false,
            selected_account_id: None,
            detail_return_tab: NavTab::Dashboard,
            dashboard_filter: DashboardFilter::All,
            dashboard_search: String::new(),
            focus_dashboard_search: false,
            account_editor: None,
            editor_focus_frames: 0,
            editor_activate_app: false,
            confirm_delete_id: None,
            login_ui: None,
            login_focus_frames: 0,
            login_activate_app: false,
            dialog_needs_close_pass: false,
            scroll_settings_to_updates_frames: 0,
            agent_state,
            _ipc_server: ipc_server,
            update_state: initial_update_state,
            #[cfg(feature = "updater")]
            update_capability,
            #[cfg(feature = "updater")]
            auto_install_failed_release_id: None,
            #[cfg(feature = "updater")]
            update_check_seq: 0,
            last_background_tick: Instant::now(),
            last_insights_tick: Instant::now(),
            #[cfg(feature = "updater")]
            last_update_check: Instant::now(),
            applied_dark_mode: None,
            applied_theme_pref: None,
            logo_texture: load_logo_texture(&cc.egui_ctx),
            macos_menu_patched: false,
            macos_main_window_opaque: false,
        };

        // Kick off initial scheduled refresh (respects AWS Daily cache & cap!) + detached insights + optional update check.
        app.trigger_dashboard_refresh(FetchMode::Scheduled);
        if app.settings.local_insights {
            app.trigger_insights_refresh();
        }
        #[cfg(feature = "updater")]
        if app.settings.auto_check_updates && std::env::var_os("BURNRATE_NO_UPDATE_CHECK").is_none()
        {
            app.trigger_update_check(false);
        }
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
                    let _ = tx.send(BackendEvent::SingleAccountError {
                        account_id,
                        error: err.to_string(),
                    });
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

    #[cfg(feature = "updater")]
    fn trigger_update_check(&mut self, manual: bool) {
        self.trigger_update_check_inner(manual, false);
    }

    #[cfg(feature = "updater")]
    fn trigger_update_check_inner(&mut self, manual: bool, supersede: bool) {
        if (!supersede && self.update_state.checking)
            || self.update_state.installing.is_some()
            || self.update_state.pending_relaunch.is_some()
        {
            return;
        }
        self.update_check_seq = self.update_check_seq.wrapping_add(1);
        let seq = self.update_check_seq;
        self.update_state.checking = true;
        self.last_update_check = Instant::now();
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
            let _ = tx.send(BackendEvent::UpdateChecked {
                seq,
                manual,
                result,
            });
            wake();
        });
    }

    #[cfg(feature = "updater")]
    fn trigger_update_install(&mut self, info: crate::models::UpdateInfo) {
        if self.update_state.installing.is_some() || self.update_state.pending_relaunch.is_some() {
            return;
        }
        let Some(target) = self.update_capability.target().cloned() else {
            self.update_state.error = Some(
                self.update_capability
                    .unsupported_reason()
                    .unwrap_or("Automatic self-update is not available for this installation.")
                    .to_string(),
            );
            return;
        };
        if info.download_url.is_none() {
            self.update_state.error =
                Some("No compatible release package was found for this platform.".to_string());
            return;
        }
        self.update_state.installing = Some(updater::UpdatePhase::CheckingChecksum);
        self.update_state.error = None;
        self.update_state.up_to_date_note = None;
        self.auto_install_failed_release_id = None;

        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            let tx_prog = tx.clone();
            let wake_prog = Arc::clone(&wake);
            let result = updater::download_and_install_update(&info, &target, move |phase| {
                let _ = tx_prog.send(BackendEvent::UpdateProgress(phase));
                wake_prog();
            })
            .await;
            match result {
                Ok(prepared) => {
                    let _ = tx.send(BackendEvent::UpdateReadyToReload(prepared));
                }
                Err(err) => {
                    let _ = tx.send(BackendEvent::UpdateInstallFailed {
                        release_id: info.release_id,
                        error: format!("{err:#}"),
                    });
                }
            }
            wake();
        });
    }

    #[cfg(feature = "updater")]
    fn is_busy_for_auto_reload(&self) -> bool {
        self.account_editor.is_some()
            || self.login_ui.is_some()
            || self.confirm_delete_id.is_some()
            || self.hud_open
            || !self.fetching_accounts.is_empty()
    }

    #[cfg(feature = "updater")]
    fn execute_update_reload(&mut self, prepared: updater::PreparedRelaunch, ctx: &egui::Context) {
        self.update_state.installing = Some(updater::UpdatePhase::Restarting);
        self.update_state.pending_relaunch = None;
        let show_window = self.main_visible;
        match updater::spawn_relauncher(&prepared, show_window) {
            Ok(()) => {
                self.pending_quit = true;
                self.close_hud(ctx);
                ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                ctx.send_viewport_cmd(ViewportCommand::Close);
                ctx.request_repaint();
                // Safety watchdog: if the main viewport is hidden in the tray and winit
                // defers Close, exit cleanly after 1.5s so the relauncher immediately
                // boots the updated version.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(1500));
                    std::process::exit(0);
                });
            }
            Err(err) => {
                // Keep `pending_relaunch` intact so clicking "Restart Now" retries
                // relaunching the already-installed bundle instead of re-downloading.
                self.update_state.installing = None;
                self.update_state.pending_relaunch = Some(prepared);
                self.update_state.error = Some(format!(
                    "Update installed, but automatic reload failed: {err:#}. Click Restart Now or restart Burnrate manually."
                ));
            }
        }
    }

    fn handle_detect_accounts(&mut self) {
        match self.state.detect_accounts() {
            Ok((accounts, added)) => {
                self.accounts = accounts;
                self.status_error = None;
                self.status_notice = Some(if added == 0 {
                    "Scan complete — all installed local harnesses are already configured."
                        .to_string()
                } else {
                    format!(
                        "Detected {added} new local account{}.",
                        if added == 1 { "" } else { "s" }
                    )
                });
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => self.status_error = Some(err.to_string()),
        }
    }

    fn handle_save_account(&mut self, input: AccountInput, ctx: &egui::Context) {
        match self.state.save_account(input) {
            Ok(accounts) => {
                self.accounts = accounts;
                self.status_error = None;
                if self.account_editor.is_some() {
                    self.account_editor = None;
                    self.editor_focus_frames = 0;
                    self.editor_activate_app = false;
                    self.dialog_needs_close_pass = true;
                    ctx.request_repaint();
                }
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => {
                if let Some(editor) = self.account_editor.as_mut() {
                    editor.error = Some(err.to_string());
                } else {
                    self.status_error = Some(err.to_string());
                }
            }
        }
    }

    fn handle_save_settings(&mut self, next: AppSettings) {
        match self.state.save_settings(next) {
            Ok(saved) => {
                let insights_turned_on = !self.settings.local_insights && saved.local_insights;
                let insights_turned_off = self.settings.local_insights && !saved.local_insights;
                #[cfg(feature = "updater")]
                let channel_changed = self.settings.update_channel != saved.update_channel;
                #[cfg(feature = "updater")]
                let auto_install_turned_on =
                    !self.settings.auto_install_updates && saved.auto_install_updates;
                self.settings = saved;
                self.aws_api_usage = self.state.aws_api_usage();
                if let Some(ref tray) = self.tray_handle {
                    let summary = tray::summarize_with_display(
                        &self.snapshots,
                        self.settings.menubar_display,
                    );
                    tray.update_summary(&summary);
                }
                let hide_dock = self.settings.hide_from_dock && self.tray_handle.is_some();
                tray::apply_activation_policy(hide_dock);
                if !hide_dock {
                    tray::set_dock_icon_if_unbundled();
                }
                if insights_turned_off {
                    self.local_usage = None;
                } else if insights_turned_on {
                    self.trigger_insights_refresh();
                }
                #[cfg(feature = "updater")]
                if channel_changed
                    && self.update_state.installing.is_none()
                    && self.update_state.pending_relaunch.is_none()
                {
                    self.update_state.available = None;
                    self.update_state.up_to_date_note = None;
                    self.update_state.error = None;
                    self.auto_install_failed_release_id = None;
                    if std::env::var_os("BURNRATE_NO_UPDATE_CHECK").is_none() {
                        self.trigger_update_check_inner(false, true);
                    }
                } else if auto_install_turned_on
                    && self.settings.auto_check_updates
                    && let Some(info) = self.update_state.available.clone()
                    && self.update_capability.target().is_some()
                    && info.download_url.is_some()
                {
                    self.trigger_update_install(info);
                }
                self.trigger_dashboard_refresh(FetchMode::Scheduled);
            }
            Err(err) => self.status_error = Some(err.to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_start_login(
        &mut self,
        provider: ProviderKind,
        method: LoginMethod,
        label: String,
        reauth_id: Option<String>,
        draft_refresh_policy: Option<RefreshPolicy>,
        draft_notifications: Option<AccountNotificationConfig>,
        draft_monthly_budget_usd: Option<f64>,
        activate_app: bool,
    ) {
        let state = Arc::clone(&self.state);
        let tx = self.event_tx.clone();
        let wake = Arc::clone(&self.wake_ui);
        self.runtime.spawn(async move {
            let result = state
                .start_account_login(
                    provider,
                    method,
                    label,
                    reauth_id,
                    draft_refresh_policy,
                    draft_notifications,
                    draft_monthly_budget_usd,
                    tx.clone(),
                    Arc::clone(&wake),
                )
                .await;
            match result {
                Ok(view) => {
                    let _ = tx.send(BackendEvent::LoginStarted {
                        view,
                        provider,
                        method,
                        activate_app,
                    });
                }
                Err(err) => {
                    let _ = tx.send(BackendEvent::StatusError(err.to_string()));
                }
            }
            wake();
        });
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
        // Don't clobber an already-open Add/Edit draft; just focus it.
        if self.account_editor.is_some() {
            self.editor_focus_frames = 3;
            return;
        }
        self.account_editor = Some(AccountEditorState::new_blank(
            self.settings.default_notification_threshold_pct,
        ));
        self.editor_focus_frames = 3;
        self.editor_activate_app = false;
    }

    fn handle_accounts_action(&mut self, action: AccountsAction, ctx: &egui::Context) {
        match action {
            AccountsAction::DetectAccounts => self.handle_detect_accounts(),
            AccountsAction::SaveAccount(input) => {
                self.handle_save_account(*input, ctx);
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
                self.detail_return_tab = NavTab::Accounts;
                self.selected_account_id = Some(id);
            }
            AccountsAction::OpenAddAccount => {
                self.open_new_account_editor();
            }
            AccountsAction::EditAccount(id) => {
                self.open_account_editor(&id, false);
            }
            AccountsAction::OpenSettings => {
                self.show_main_window(ctx, Some(NavTab::Settings));
            }
            AccountsAction::StartLogin {
                provider,
                method,
                label,
                reauth_id,
                draft_refresh_policy,
                draft_notifications,
                draft_monthly_budget_usd,
            } => {
                self.handle_start_login(
                    provider,
                    method,
                    label,
                    reauth_id,
                    draft_refresh_policy,
                    draft_notifications,
                    draft_monthly_budget_usd,
                    false,
                );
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
                .with_transparent(false)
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
                ctx.request_repaint();
            }
            if let Some(action) = pending_action {
                self.handle_accounts_action(action, ctx);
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
                .with_transparent(false)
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
                ctx.request_repaint();
            }
            if let Some(action) = pending_action {
                self.handle_accounts_action(action, ctx);
            }
        }
    }

    fn show_main_window(&mut self, ctx: &egui::Context, tab: Option<NavTab>) {
        if let Some(t) = tab {
            self.active_tab = t;
            self.selected_account_id = None;
        }
        self.main_visible = true;
        self.main_focus_frames = 3;
        let hide_dock = self.settings.hide_from_dock && self.tray_handle.is_some();
        tray::apply_activation_policy(hide_dock);
        if !hide_dock {
            tray::set_dock_icon_if_unbundled();
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        tray::activate_app();
        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
    }

    fn hide_main_window(&mut self, ctx: &egui::Context) {
        self.main_visible = false;
        self.main_focus_frames = 0;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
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
        self.hud_measured_height = None;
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
                #[cfg(target_os = "macos")]
                TrayAction::DismissHud => self.close_hud(ctx),
                TrayAction::OpenDashboard => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, None);
                }
                TrayAction::OpenFromNotification { account_id } => {
                    self.close_hud(ctx);
                    if let Some(id) = account_id
                        && self.accounts.iter().any(|a| a.id == id)
                    {
                        self.detail_return_tab = NavTab::Dashboard;
                        self.selected_account_id = Some(id);
                        self.show_main_window(ctx, None);
                    } else {
                        self.show_main_window(ctx, Some(NavTab::Dashboard));
                    }
                }
                TrayAction::RefreshFree => self.trigger_dashboard_refresh(FetchMode::ManualAll),
                #[cfg(feature = "updater")]
                TrayAction::CheckUpdates => {
                    self.close_hud(ctx);
                    self.selected_account_id = None;
                    self.scroll_settings_to_updates_frames = 3;
                    self.show_main_window(ctx, Some(NavTab::Settings));
                    self.trigger_update_check(true);
                }
                TrayAction::Quit => {
                    #[cfg(feature = "updater")]
                    if let Some(prepared) = self.update_state.pending_relaunch.take() {
                        updater::remove_backup_path(&prepared.backup_path);
                    }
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
                BackendEvent::ExternalStateSync(dashboard) => {
                    let dock_changed =
                        self.settings.hide_from_dock != dashboard.settings.hide_from_dock;
                    let insights_enabled_now =
                        !self.settings.local_insights && dashboard.settings.local_insights;
                    #[cfg(feature = "updater")]
                    let channel_changed =
                        self.settings.update_channel != dashboard.settings.update_channel;
                    self.accounts = dashboard.accounts;
                    self.snapshots = dashboard.snapshots;
                    self.settings = dashboard.settings;
                    self.aws_api_usage = dashboard.aws_api_usage;
                    self.open_at_login = crate::autostart::is_enabled();

                    let valid_ids: HashSet<&str> =
                        self.accounts.iter().map(|a| a.id.as_str()).collect();
                    if self
                        .selected_account_id
                        .as_deref()
                        .is_some_and(|id| !valid_ids.contains(id))
                    {
                        self.selected_account_id = None;
                    }
                    if self
                        .confirm_delete_id
                        .as_deref()
                        .is_some_and(|id| !valid_ids.contains(id))
                    {
                        self.confirm_delete_id = None;
                    }
                    if self
                        .hud_expanded_id
                        .as_deref()
                        .is_some_and(|id| !valid_ids.contains(id))
                    {
                        self.hud_expanded_id = None;
                    }

                    if dock_changed {
                        let hide_dock = self.settings.hide_from_dock && self.tray_handle.is_some();
                        tray::apply_activation_policy(hide_dock);
                        if !hide_dock {
                            tray::set_dock_icon_if_unbundled();
                        }
                    }
                    if !self.settings.local_insights {
                        self.local_usage = None;
                    } else if insights_enabled_now {
                        self.trigger_insights_refresh();
                    }
                    #[cfg(feature = "updater")]
                    if channel_changed {
                        self.update_state.available = None;
                        self.update_state.up_to_date_note = None;
                        self.update_state.error = None;
                    }
                    if let Some(ref tray) = self.tray_handle {
                        tray.update_summary(&dashboard.tray_summary);
                    }
                    // If an account was added or enabled over IPC and has no snapshot yet,
                    // kick off a scheduled refresh (respects AWS Daily/Manual policies).
                    let missing_snapshot = self.accounts.iter().any(|acc| {
                        acc.enabled && !self.snapshots.iter().any(|s| s.account_id == acc.id)
                    });
                    if missing_snapshot {
                        self.trigger_dashboard_refresh(FetchMode::Scheduled);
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
                    let summary = tray::summarize_with_display(
                        &self.snapshots,
                        self.settings.menubar_display,
                    );
                    if let Some(ref tray) = self.tray_handle {
                        tray.update_summary(&summary);
                    }
                }
                BackendEvent::LocalUsageUpdated(report) => {
                    self.busy_insights = false;
                    if self.settings.local_insights {
                        self.local_usage = Some(report);
                    } else {
                        self.local_usage = None;
                    }
                }
                BackendEvent::LoginStarted {
                    view,
                    provider,
                    method,
                    activate_app,
                } => {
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
                    self.login_activate_app = activate_app;
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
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
                #[cfg(feature = "updater")]
                BackendEvent::UpdateChecked {
                    seq,
                    manual,
                    result,
                } => {
                    if seq != self.update_check_seq {
                        continue;
                    }
                    self.update_state.checking = false;
                    if manual && self.active_tab == NavTab::Settings {
                        self.scroll_settings_to_updates_frames =
                            self.scroll_settings_to_updates_frames.max(2);
                    }
                    match result {
                        Ok(Some(info)) => {
                            let release_id = info.release_id.clone();
                            let can_auto_install = !manual
                                && self.settings.auto_check_updates
                                && self.settings.auto_install_updates
                                && self.update_capability.target().is_some()
                                && info.download_url.is_some()
                                && self.auto_install_failed_release_id.as_deref()
                                    != Some(release_id.as_str());
                            self.update_state.available = Some(info.clone());
                            self.update_state.up_to_date_note = None;
                            self.update_state.error = None;
                            if can_auto_install {
                                self.trigger_update_install(info);
                            }
                        }
                        Ok(None) => {
                            if self.update_state.installing.is_none()
                                && self.update_state.pending_relaunch.is_none()
                            {
                                self.update_state.available = None;
                            }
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
                #[cfg(feature = "updater")]
                BackendEvent::UpdateProgress(phase) => {
                    self.update_state.installing = Some(phase);
                }
                #[cfg(feature = "updater")]
                BackendEvent::UpdateReadyToReload(prepared) => {
                    if self.is_busy_for_auto_reload() {
                        // Don't interrupt an active account edit, OAuth login, HUD
                        // interaction, delete confirmation, or in-flight AWS fetch;
                        // reload automatically once idle or when user clicks Restart.
                        self.update_state.installing = None;
                        self.update_state.pending_relaunch = Some(prepared);
                    } else {
                        self.execute_update_reload(prepared, ctx);
                    }
                }
                #[cfg(feature = "updater")]
                BackendEvent::UpdateInstallFailed { release_id, error } => {
                    self.update_state.installing = None;
                    self.update_state.error = Some(error);
                    self.auto_install_failed_release_id = Some(release_id);
                }
                BackendEvent::SingleAccountError { account_id, error } => {
                    self.fetching_accounts.remove(&account_id);
                    self.status_error = Some(error);
                }
                BackendEvent::TestNotificationResult(result) => {
                    self.sending_test_notif = false;
                    self.test_notif_feedback =
                        Some(result.map(|()| "Test notification delivered.".to_string()));
                }
                BackendEvent::StatusError(err) => {
                    // Never clear unrelated in-flight `fetching_accounts` here (could allow double-clicking a billable AWS fetch).
                    self.status_error = Some(err);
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
        #[cfg(feature = "updater")]
        {
            if !self.is_busy_for_auto_reload()
                && self.update_state.error.is_none()
                && let Some(prepared) = self.update_state.pending_relaunch.take()
            {
                self.execute_update_reload(prepared, ctx);
            }
            if self.settings.auto_check_updates
                && std::env::var_os("BURNRATE_NO_UPDATE_CHECK").is_none()
                && self.last_update_check.elapsed() >= UPDATE_CHECK_INTERVAL
            {
                self.trigger_update_check(false);
            }
        }
    }

    fn render_hud_viewport(&mut self, ctx: &egui::Context, palette: Palette) {
        if !self.hud_open {
            return;
        }
        let visible_local_usage = if self.settings.local_insights {
            self.local_usage.as_ref()
        } else {
            None
        };
        let disabled_count = self.accounts.iter().filter(|a| !a.enabled).count();
        let expanded_fingerprint = self.hud_expanded_id.as_deref().and_then(|id| {
            self.snapshots
                .iter()
                .find(|s| s.account_id == id)
                .map(|s| (s.status, s.usage_buckets.len(), s.message.is_some()))
        });
        let layout_key = (
            self.snapshots.len(),
            self.hud_expanded_id.clone(),
            visible_local_usage.is_some_and(|r| r.available),
            disabled_count,
            expanded_fingerprint,
        );
        if layout_key != self.hud_layout_key {
            self.hud_layout_key = layout_key;
            self.hud_measured_height = None;
        }
        let estimated_height = hud::ideal_hud_height(
            &self.accounts,
            &self.snapshots,
            visible_local_usage,
            self.hud_expanded_id.as_deref(),
            self.hud_max_height,
        );
        let desired_height = self
            .hud_measured_height
            .map(|h| h.clamp(140.0, self.hud_max_height.max(240.0)))
            .unwrap_or(estimated_height);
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

        let mut resized = false;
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
            resized = true;
        }
        self.hud_last_height = desired_height;

        let mut pending_hud_action: Option<HudAction> = None;
        let mut dismissed_via_esc = false;
        let mut hud_focused: Option<bool> = None;
        let mut painted_height: Option<f32> = None;
        let prev_expanded = self.hud_expanded_id.clone();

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
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
                pending_hud_action = Some(HudAction::RefreshAllFree);
            }
            let (act, frame_h) = hud::render_hud_with_height(
                ui,
                palette,
                self.logo_texture.as_ref(),
                &self.accounts,
                &self.snapshots,
                visible_local_usage,
                self.update_state.available.as_ref(),
                self.busy_dashboard,
                &self.fetching_accounts,
                &mut self.hud_expanded_id,
                self.hud_max_height,
            );
            if let Some(act) = act {
                pending_hud_action = Some(act);
            }
            if frame_h > 40.0 {
                painted_height = Some(frame_h.ceil());
            }
        });

        // Snap viewport height cleanly to the measured natural height in a single step.
        // When `hud_expanded_id` just changed on this frame's click, trigger an immediate
        // repaint so the next frame measures and resizes to the exact expanded/collapsed
        // height without lagging.
        if self.hud_expanded_id != prev_expanded {
            self.hud_measured_height = None;
            ctx.request_repaint();
        } else if let Some(h) = painted_height {
            let clamped = h.clamp(140.0, self.hud_max_height.max(240.0));
            if (clamped - desired_height).abs() > 1.5 {
                self.hud_measured_height = Some(clamped);
                ctx.request_repaint();
            }
        }

        if !self.hud_window_configured {
            self.hud_window_configured = tray::configure_macos_hud_window();
        } else if resized {
            tray::invalidate_macos_hud_shadow();
        }

        if hud_focused == Some(true) {
            self.hud_had_focus = true;
        } else if self.hud_had_focus
            && hud_focused == Some(false)
            && !self
                .tray_handle
                .as_ref()
                .is_some_and(TrayHandle::pointer_over_icon)
        {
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
                    ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                    ctx.request_repaint();
                }
                HudAction::ReauthAccount(id) => {
                    self.close_hud(ctx);
                    if let Some(acc) = self.accounts.iter().find(|a| a.id == id).cloned() {
                        self.handle_start_login(
                            acc.provider,
                            LoginMethod::Browser,
                            acc.label,
                            Some(acc.id),
                            None,
                            None,
                            None,
                            true,
                        );
                        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
                        ctx.request_repaint();
                    }
                }
                HudAction::OpenDashboard => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Dashboard));
                }
                HudAction::OpenAccounts => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Accounts));
                }
                HudAction::OpenDetail(id) => {
                    self.close_hud(ctx);
                    self.detail_return_tab = NavTab::Dashboard;
                    self.selected_account_id = Some(id);
                    self.show_main_window(ctx, None);
                }
                HudAction::OpenSettings => {
                    self.close_hud(ctx);
                    self.show_main_window(ctx, Some(NavTab::Settings));
                }
                HudAction::OpenUpdates => {
                    self.close_hud(ctx);
                    self.selected_account_id = None;
                    self.scroll_settings_to_updates_frames = 3;
                    self.show_main_window(ctx, Some(NavTab::Settings));
                }
            }
        }
    }
}

impl eframe::App for BurnrateApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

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
            || self.main_focus_frames > 0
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
        if !self.macos_main_window_opaque {
            self.macos_main_window_opaque = tray::configure_macos_main_window_opaque();
        }
        if self.logo_texture.is_none() {
            self.logo_texture = load_logo_texture(&ctx);
        }

        // Intercept close button and Cmd/Ctrl+Q / Cmd/Ctrl+W on the main window →
        // hide to tray instead of quitting when a system tray icon is available.
        // If no tray icon exists, let the window close cleanly so the user is never trapped.
        if !self.pending_quit
            && self.tray_handle.is_some()
            && ui.input(|i| i.viewport().close_requested())
        {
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

        if self.main_focus_frames > 0 {
            self.main_focus_frames -= 1;
            tray::activate_app();
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.request_repaint();
        }

        // Clicking inside the Burnrate Dashboard dismisses an open always-on-top HUD popover.
        if self.hud_open && ui.input(|i| i.pointer.any_pressed()) {
            self.close_hud(&ctx);
        }

        // Keyboard shortcuts in main window
        if !self.pending_quit
            && self.tray_handle.is_some()
            && (ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q))
                || ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)))
        {
            self.hide_main_window(&ctx);
            return;
        }
        if self.selected_account_id.is_some()
            && self.account_editor.is_none()
            && self.login_ui.is_none()
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input(|i| i.key_pressed(Key::Escape))
        {
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            if let Some(detail_id) = self.selected_account_id.clone() {
                if let Some(acc) = self.accounts.iter().find(|a| a.id == detail_id)
                    && !acc.provider.is_billable()
                {
                    self.trigger_single_account_refresh(detail_id);
                }
            } else if self.active_tab == NavTab::Insights {
                if self.settings.local_insights {
                    self.trigger_insights_refresh();
                }
            } else {
                self.trigger_dashboard_refresh(FetchMode::ManualAll);
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.active_tab = NavTab::Settings;
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num1)) {
            self.active_tab = NavTab::Dashboard;
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num2)) {
            self.active_tab = NavTab::Insights;
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num3)) {
            self.active_tab = NavTab::Accounts;
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num4)) {
            self.active_tab = NavTab::Settings;
            self.selected_account_id = None;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N)) {
            self.open_new_account_editor();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.active_tab = NavTab::Dashboard;
            self.selected_account_id = None;
            self.focus_dashboard_search = true;
        }

        // Left navigation sidebar (modern macOS sidebar aesthetic)
        let critical_count = self
            .snapshots
            .iter()
            .filter(|s| matches!(s.status, SnapshotStatus::Exhausted | SnapshotStatus::Error))
            .count();

        let sidebar_resp = egui::Panel::left("burnrate_sidebar")
            .resizable(false)
            .exact_size(214.0)
            .frame(
                Frame::NONE
                    .fill(palette.bg_sidebar)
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
                    let selected = self.active_tab == tab && self.selected_account_id.is_none();
                    let badge = match tab {
                        NavTab::Dashboard | NavTab::Accounts if critical_count > 0 => {
                            Some(critical_count)
                        }
                        _ => None,
                    };
                    if render_sidebar_nav_item(ui, palette, tab, selected, badge).clicked() {
                        self.active_tab = tab;
                        self.selected_account_id = None;
                    }
                    ui.add_space(3.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;

                    if let Some(upd) = &self.update_state.available {
                        #[cfg(feature = "updater")]
                        let sidebar_update_label = if self.update_state.pending_relaunch.is_some() {
                            format!("Restart to apply {}", upd.display_version())
                        } else if self.update_state.installing.is_some() {
                            format!("Updating to {}…", upd.display_version())
                        } else {
                            format!("Update {} available", upd.display_version())
                        };
                        #[cfg(not(feature = "updater"))]
                        let sidebar_update_label =
                            format!("Update {} available", upd.display_version());

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(sidebar_update_label)
                                        .size(11.5)
                                        .color(palette.warn),
                                )
                                .fill(palette.warn_bg)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(7))
                                .min_size(Vec2::new(ui.available_width(), 28.0)),
                            )
                            .clicked()
                        {
                            self.active_tab = NavTab::Settings;
                            self.selected_account_id = None;
                            self.scroll_settings_to_updates_frames = 3;
                        }
                    }

                    let enabled_count = self.accounts.iter().filter(|a| a.enabled).count();
                    let summary_txt = if critical_count > 0 {
                        format!(
                            "{critical_count} critical alert{}",
                            if critical_count == 1 { "" } else { "s" }
                        )
                    } else {
                        format!(
                            "{enabled_count} enabled account{}",
                            if enabled_count == 1 { "" } else { "s" }
                        )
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

        // Clean single right-edge divider (Apple sidebar style instead of 4-sided box stroke).
        let srect = sidebar_resp.response.rect;
        ui.painter().line_segment(
            [
                Pos2::new(srect.right() - 0.5, srect.top()),
                Pos2::new(srect.right() - 0.5, srect.bottom()),
            ],
            Stroke::new(1.0, palette.border),
        );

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
                            egui::containers::Sides::new().shrink_left().show(
                                ui,
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format::concise_error_message(&err))
                                                .size(12.5)
                                                .color(palette.crit),
                                        )
                                        .wrap(),
                                    );
                                },
                                |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            self.status_error = None;
                                        }
                                        if ui.small_button("Copy").clicked() {
                                            ui.ctx().copy_text(err.clone());
                                        }
                                    });
                                },
                            );
                        });
                    ui.add_space(10.0);
                }

                if let Some(notice) = self.status_notice.clone() {
                    Frame::NONE
                        .fill(palette.info_bg)
                        .stroke(Stroke::new(1.0, palette.info))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            egui::containers::Sides::new().shrink_left().show(
                                ui,
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&notice).size(12.5).color(palette.info),
                                        )
                                        .wrap(),
                                    );
                                },
                                |ui| {
                                    if ui.small_button("Dismiss").clicked() {
                                        self.status_notice = None;
                                    }
                                },
                            );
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

                let visible_local_usage = if self.settings.local_insights {
                    self.local_usage.as_ref()
                } else {
                    None
                };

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
                        visible_local_usage,
                        &self.settings,
                        self.detail_return_tab.label(),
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
                                        None,
                                        None,
                                        None,
                                        false,
                                    );
                                }
                            }
                        }
                    }
                } else {
                    match self.active_tab {
                        NavTab::Dashboard => {
                            let focus_search = std::mem::take(&mut self.focus_dashboard_search);
                            if let Some(action) = dashboard::render_dashboard(
                                ui,
                                palette,
                                &self.accounts,
                                &self.snapshots,
                                &self.settings,
                                visible_local_usage,
                                &self.aws_api_usage,
                                self.busy_dashboard,
                                &self.fetching_accounts,
                                &mut self.dashboard_filter,
                                &mut self.dashboard_search,
                                focus_search,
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
                                                None,
                                                None,
                                                None,
                                                false,
                                            );
                                        }
                                    }
                                    DashboardAction::ReorderAccounts(ids) => {
                                        self.handle_accounts_action(
                                            AccountsAction::ReorderAccounts(ids),
                                            &ctx,
                                        );
                                    }
                                    DashboardAction::OpenDetail(id) => {
                                        self.detail_return_tab = NavTab::Dashboard;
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
                                visible_local_usage,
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
                                self.handle_accounts_action(action, &ctx);
                            }
                        }
                        NavTab::Settings => {
                            let scroll_to_updates = self.scroll_settings_to_updates_frames > 0;
                            if self.scroll_settings_to_updates_frames > 0 {
                                self.scroll_settings_to_updates_frames -= 1;
                                if self.scroll_settings_to_updates_frames > 0 {
                                    ctx.request_repaint();
                                }
                            }
                            for action in settings_view::render_settings(
                                ui,
                                palette,
                                &self.accounts,
                                &self.settings,
                                &self.aws_api_usage,
                                &self.update_state,
                                &mut self.agent_state,
                                self.open_at_login,
                                self.sending_test_notif,
                                self.test_notif_feedback.as_ref(),
                                scroll_to_updates,
                            ) {
                                match action {
                                    SettingsAction::SaveSettings(next) => {
                                        self.handle_save_settings(next);
                                    }
                                    SettingsAction::ToggleOpenAtLogin(enabled) => {
                                        match autostart::set_enabled(enabled) {
                                            Ok(()) => {
                                                self.open_at_login = autostart::is_enabled();
                                                self.status_error = None;
                                            }
                                            Err(err) => {
                                                self.status_error = Some(err.to_string());
                                            }
                                        }
                                    }
                                    SettingsAction::RefreshAgentIntegration => {
                                        self.agent_state.mcp_copied_note = false;
                                        match SkillEnv::current() {
                                            Ok(env) => {
                                                self.agent_state.sync_from_status(
                                                    agent_skill::inspect_status(&env),
                                                );
                                                self.agent_state.feedback = None;
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    SettingsAction::InstallAgentSkill(targets) => {
                                        self.agent_state.mcp_copied_note = false;
                                        match SkillEnv::current().and_then(|env| {
                                            let report = agent_skill::install_skill(
                                                &env,
                                                Some(&targets),
                                                false,
                                            )?;
                                            let status = agent_skill::inspect_status(&env);
                                            Ok((report, status))
                                        }) {
                                            Ok((report, status)) => {
                                                self.agent_state.sync_from_status(status);
                                                self.agent_state.feedback = Some(Ok(format!(
                                                    "Installed Burnrate Agent Skill v{} ({}).",
                                                    report.version,
                                                    report.installed_targets.join(", ")
                                                )));
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    SettingsAction::UninstallAgentSkill => {
                                        self.agent_state.mcp_copied_note = false;
                                        match SkillEnv::current().and_then(|env| {
                                            let report =
                                                agent_skill::uninstall_skill(&env, None)?;
                                            let status = agent_skill::inspect_status(&env);
                                            Ok((report, status))
                                        }) {
                                            Ok((report, status)) => {
                                                self.agent_state.sync_from_status(status);
                                                self.agent_state.feedback = Some(Ok(format!(
                                                    "Removed {} Burnrate skill path(s).",
                                                    report.removed_paths.len()
                                                )));
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    SettingsAction::InstallCliLink => {
                                        self.agent_state.mcp_copied_note = false;
                                        match SkillEnv::current().and_then(|env| {
                                            let link = agent_skill::install_cli_link(&env, false)?;
                                            let status = agent_skill::inspect_status(&env);
                                            Ok((link, status))
                                        }) {
                                            Ok((link, status)) => {
                                                self.agent_state.sync_from_status(status);
                                                let note = if link.local_bin_in_path {
                                                    format!(
                                                        "Linked {} -> {}",
                                                        link.link_path.display(),
                                                        link.current_exe.display()
                                                    )
                                                } else {
                                                    format!(
                                                        "Linked {}. Add ~/.local/bin to your shell PATH to invoke `burnrate` directly.",
                                                        link.link_path.display()
                                                    )
                                                };
                                                self.agent_state.feedback = Some(Ok(note));
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    SettingsAction::UninstallCliLink => {
                                        self.agent_state.mcp_copied_note = false;
                                        match SkillEnv::current().and_then(|env| {
                                            let _ = agent_skill::uninstall_cli_link(&env)?;
                                            Ok(agent_skill::inspect_status(&env))
                                        }) {
                                            Ok(status) => {
                                                self.agent_state.sync_from_status(status);
                                                self.agent_state.feedback = Some(Ok(
                                                    "Removed ~/.local/bin/burnrate symlink."
                                                        .to_string(),
                                                ));
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    SettingsAction::CopyMcpConfig => {
                                        match SkillEnv::current() {
                                            Ok(env) => {
                                                let snippet = agent_skill::mcp_config_snippet(&env);
                                                ctx.copy_text(snippet);
                                                self.agent_state.mcp_copied_note = true;
                                                self.agent_state.feedback = Some(Ok(
                                                    "Copied `burnrate mcp` JSON config to clipboard."
                                                        .to_string(),
                                                ));
                                            }
                                            Err(err) => {
                                                self.agent_state.feedback =
                                                    Some(Err(format!("{err:#}")));
                                            }
                                        }
                                    }
                                    #[cfg(feature = "updater")]
                                    SettingsAction::CheckForUpdates => {
                                        self.trigger_update_check(true);
                                    }
                                    #[cfg(feature = "updater")]
                                    SettingsAction::InstallUpdateNow => {
                                        if let Some(info) = self.update_state.available.clone() {
                                            self.trigger_update_install(info);
                                        }
                                    }
                                    #[cfg(feature = "updater")]
                                    SettingsAction::RestartToApplyUpdate => {
                                        if let Some(prepared) =
                                            self.update_state.pending_relaunch.take()
                                        {
                                            self.execute_update_reload(prepared, &ctx);
                                        }
                                    }
                                    SettingsAction::SendTestNotification => {
                                        if !self.sending_test_notif {
                                            self.sending_test_notif = true;
                                            self.test_notif_feedback = None;
                                            let tx = self.event_tx.clone();
                                            let wake = Arc::clone(&self.wake_ui);
                                            self.runtime.spawn(async move {
                                                let res = tokio::task::spawn_blocking(
                                                    crate::notifications::send_test_notification_blocking,
                                                )
                                                .await
                                                .unwrap_or_else(|e| {
                                                    Err(format!("Notification task failed: {e}"))
                                                });
                                                let _ = tx.send(
                                                    BackendEvent::TestNotificationResult(res),
                                                );
                                                wake();
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            });
    }
}

fn render_sidebar_nav_item(
    ui: &mut egui::Ui,
    palette: Palette,
    tab: NavTab,
    selected: bool,
    badge_count: Option<usize>,
) -> egui::Response {
    let desired = Vec2::new(ui.available_width(), 32.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, tab.label())
    });
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            palette.accent_soft
        } else if resp.hovered() {
            palette.bg_card_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        if fill != egui::Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.5, palette.accent),
                egui::StrokeKind::Inside,
            );
        }
        let fg = if selected {
            palette.accent
        } else if resp.hovered() {
            palette.fg
        } else {
            palette.fg_soft
        };

        // Crisp 14x14 monochrome vector icon on the left
        let icon_rect = egui::Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Vec2::splat(14.0),
        );
        paint_nav_icon(ui.painter(), icon_rect, tab, fg);

        // Label
        let font = egui::FontId::proportional(13.0);
        ui.painter().text(
            Pos2::new(rect.left() + 33.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            tab.label(),
            font,
            fg,
        );

        // Optional critical alert count badge on the right
        if let Some(count) = badge_count {
            let txt = if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            };
            let badge_w = (txt.len() as f32 * 6.5 + 10.0).max(20.0);
            let badge_rect = egui::Rect::from_center_size(
                Pos2::new(rect.right() - 10.0 - badge_w * 0.5, rect.center().y),
                Vec2::new(badge_w, 17.0),
            );
            ui.painter()
                .rect_filled(badge_rect, CornerRadius::same(9), palette.crit_bg);
            ui.painter().text(
                badge_rect.center(),
                egui::Align2::CENTER_CENTER,
                txt,
                egui::FontId::proportional(10.5),
                palette.crit,
            );
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_nav_icon(painter: &egui::Painter, rect: egui::Rect, tab: NavTab, color: egui::Color32) {
    let stroke = Stroke::new(1.4, color);
    match tab {
        NavTab::Dashboard => {
            // 2x2 rounded grid
            let gap = 2.0;
            let cell = (rect.width() - gap) * 0.5;
            for (cx, cy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let r = egui::Rect::from_min_size(
                    Pos2::new(
                        rect.left() + cx as f32 * (cell + gap),
                        rect.top() + cy as f32 * (cell + gap),
                    ),
                    Vec2::splat(cell),
                );
                painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            }
        }
        NavTab::Insights => {
            // 3 ascending bar chart columns
            let w = 2.6;
            let base = rect.bottom() - 1.0;
            let heights = [
                rect.height() * 0.40,
                rect.height() * 0.68,
                rect.height() * 0.92,
            ];
            for (i, h) in heights.iter().enumerate() {
                let x = rect.left() + 1.0 + i as f32 * 4.7;
                let r = egui::Rect::from_min_max(Pos2::new(x, base - h), Pos2::new(x + w, base));
                painter.rect_filled(r, CornerRadius::same(1), color);
            }
        }
        NavTab::Accounts => {
            // Head + shoulders silhouette
            let cx = rect.center().x;
            painter.circle_stroke(Pos2::new(cx, rect.top() + 4.3), 2.7, stroke);
            let pts: Vec<Pos2> = (0..=8)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    let angle = std::f32::consts::PI * (1.0 + t);
                    Pos2::new(
                        cx + angle.cos() * 5.2,
                        rect.bottom() - 0.8 + angle.sin() * 4.2,
                    )
                })
                .collect();
            painter.add(egui::Shape::line(pts, stroke));
        }
        NavTab::Settings => {
            // Two horizontal slider lines with knobs
            let y1 = rect.top() + 4.0;
            let y2 = rect.bottom() - 4.0;
            painter.line_segment(
                [Pos2::new(rect.left(), y1), Pos2::new(rect.right(), y1)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(rect.left(), y2), Pos2::new(rect.right(), y2)],
                stroke,
            );
            painter.circle_filled(Pos2::new(rect.left() + 4.5, y1), 2.1, color);
            painter.circle_filled(Pos2::new(rect.right() - 4.5, y2), 2.1, color);
        }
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
