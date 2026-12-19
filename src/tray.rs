//! Native system tray (`tray-icon` + `muda`), macOS Dock/Activation policy,
//! and tray summary aggregation.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};

use anyhow::{Context, Result};
use chrono::Utc;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::models::{MenuBarDisplay, SnapshotStatus, TraySummary, UsageSnapshot};

pub(crate) const MENU_TOGGLE_HUD: &str = "toggle-hud";
pub(crate) const MENU_OPEN_DASHBOARD: &str = "open-dashboard";
pub(crate) const MENU_REFRESH: &str = "refresh";
#[cfg(feature = "updater")]
const MENU_CHECK_UPDATES: &str = "check-updates";
pub(crate) const MENU_QUIT: &str = "quit";

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrayClickAnchor {
    pub icon_center_x_px: f64,
    /// Used on non-macOS platforms; macOS derives the exact menu-bar bottom from `NSScreen::visibleFrame`.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub icon_bottom_y_px: f64,
}

static HUD_IS_OPEN: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_hud_open_flag(open: bool) {
    HUD_IS_OPEN.store(open, Ordering::Relaxed);
}

#[derive(Debug, Clone)]
pub(crate) enum TrayAction {
    ToggleHud {
        anchor: Option<TrayClickAnchor>,
    },
    #[cfg(target_os = "macos")]
    DismissHud,
    /// macOS reopen Apple Event: the Dock icon was clicked or the app was
    /// launched again while already running.
    #[cfg(target_os = "macos")]
    ReopenMainWindow,
    OpenDashboard,
    OpenFromNotification {
        account_id: Option<String>,
    },
    RefreshFree,
    #[cfg(feature = "updater")]
    CheckUpdates,
    Quit,
}

pub(crate) struct TrayHandle {
    tray: TrayIcon,
    #[cfg(target_os = "macos")]
    _outside_click_monitor: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
}

impl TrayHandle {
    pub(crate) fn install(
        action_tx: Sender<TrayAction>,
        wake_ui: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let toggle_hud = MenuItem::with_id(MENU_TOGGLE_HUD, "Toggle Quick HUD", true, None);
        let open_dashboard =
            MenuItem::with_id(MENU_OPEN_DASHBOARD, "Open Dashboard & Settings", true, None);
        let refresh = MenuItem::with_id(MENU_REFRESH, "Refresh Providers", true, None);
        #[cfg(feature = "updater")]
        let check_updates = MenuItem::with_id(MENU_CHECK_UPDATES, "Check for Updates…", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id(MENU_QUIT, "Quit Burnrate", true, None);

        let menu = Menu::new();
        menu.append(&toggle_hud)?;
        menu.append(&open_dashboard)?;
        menu.append(&refresh)?;
        #[cfg(feature = "updater")]
        menu.append(&check_updates)?;
        menu.append(&separator)?;
        menu.append(&quit)?;

        Self::install_with_menu(action_tx, wake_ui, menu)
    }

    pub(crate) fn install_with_menu(
        action_tx: Sender<TrayAction>,
        wake_ui: impl Fn() + Send + Sync + 'static,
        menu: Menu,
    ) -> Result<Self> {
        let icon = load_tray_icon()?;
        let builder = TrayIconBuilder::new()
            .with_tooltip("Burnrate")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false);
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon);
        let tray = builder
            .build()
            .context("failed to create system tray icon")?;

        // Forward tray icon left-clicks & menu item selections on lightweight threads
        // and immediately wake the egui event loop (including while hidden).
        let wake = std::sync::Arc::new(wake_ui);
        let tx_click = action_tx.clone();
        let wake_click = wake.clone();
        std::thread::Builder::new()
            .name("burnrate-tray-clicks".to_string())
            .spawn(move || {
                let rx = TrayIconEvent::receiver();
                while let Ok(event) = rx.recv() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        position,
                        rect,
                        ..
                    } = event
                    {
                        let anchor = if rect.size.width > 0 && rect.size.height > 0 {
                            TrayClickAnchor {
                                icon_center_x_px: rect.position.x
                                    + f64::from(rect.size.width) * 0.5,
                                icon_bottom_y_px: rect.position.y + f64::from(rect.size.height),
                            }
                        } else {
                            TrayClickAnchor {
                                icon_center_x_px: position.x,
                                icon_bottom_y_px: position.y,
                            }
                        };
                        let _ = tx_click.send(TrayAction::ToggleHud {
                            anchor: Some(anchor),
                        });
                        wake_click();
                    }
                }
            })
            .ok();

        let tx_menu = action_tx.clone();
        let wake_menu = wake.clone();
        std::thread::Builder::new()
            .name("burnrate-tray-menu".to_string())
            .spawn(move || {
                let rx = MenuEvent::receiver();
                while let Ok(event) = rx.recv() {
                    let action = match event.id.as_ref() {
                        MENU_TOGGLE_HUD => Some(TrayAction::ToggleHud { anchor: None }),
                        MENU_OPEN_DASHBOARD => Some(TrayAction::OpenDashboard),
                        MENU_REFRESH => Some(TrayAction::RefreshFree),
                        #[cfg(feature = "updater")]
                        MENU_CHECK_UPDATES => Some(TrayAction::CheckUpdates),
                        MENU_QUIT => Some(TrayAction::Quit),
                        _ => None,
                    };
                    if let Some(action) = action {
                        let _ = tx_menu.send(action);
                        wake_menu();
                    }
                }
            })
            .ok();

        #[cfg(target_os = "macos")]
        let outside_click_monitor =
            install_macos_outside_click_monitor(action_tx, wake, tray.ns_status_item());

        Ok(Self {
            tray,
            #[cfg(target_os = "macos")]
            _outside_click_monitor: outside_click_monitor,
        })
    }

    pub(crate) fn update_summary(&self, summary: &TraySummary) {
        let _ = self.tray.set_tooltip(Some(summary.label.as_str()));
        self.tray.set_title(summary.menubar_title.as_deref());
    }

    pub(crate) fn pointer_over_icon(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            pointer_over_status_item(self.tray.ns_status_item().as_deref())
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    pub(crate) fn anchor(&self) -> Option<TrayClickAnchor> {
        let rect = self.tray.rect()?;
        if rect.size.width > 0 && rect.size.height > 0 {
            Some(TrayClickAnchor {
                icon_center_x_px: rect.position.x + f64::from(rect.size.width) * 0.5,
                icon_bottom_y_px: rect.position.y + f64::from(rect.size.height),
            })
        } else {
            None
        }
    }
}

fn load_tray_icon() -> Result<Icon> {
    #[cfg(target_os = "linux")]
    const PNG_BYTES: &[u8] = include_bytes!("../icons/tray-linux@2x.png");
    #[cfg(not(target_os = "linux"))]
    const PNG_BYTES: &[u8] = include_bytes!("../icons/tray@2x.png");

    let decoded = image::load_from_memory(PNG_BYTES)
        .context("failed to decode embedded tray icon PNG")?
        .into_rgba8();
    let (width, height) = decoded.dimensions();
    Icon::from_rgba(decoded.into_raw(), width, height).context("failed to construct tray Icon")
}

pub(crate) fn load_window_icon() -> Option<egui::IconData> {
    const ICON_PNG: &[u8] = include_bytes!("../icons/128x128.png");
    let decoded = image::load_from_memory(ICON_PNG).ok()?.into_rgba8();
    let (width, height) = decoded.dimensions();
    Some(egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    })
}

#[cfg(test)]
pub(crate) fn summarize(snapshots: &[UsageSnapshot]) -> TraySummary {
    summarize_with_display(snapshots, MenuBarDisplay::StatusBadge)
}

pub(crate) fn summarize_with_display(
    snapshots: &[UsageSnapshot],
    display: MenuBarDisplay,
) -> TraySummary {
    let error_count = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Error)
        .count();
    let exhausted_count = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Exhausted)
        .count();
    let critical_count = error_count + exhausted_count;
    let warning_count = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Warning)
        .count();
    let stale_count = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Stale)
        .count();
    let pending_count = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::ManualPending)
        .count();

    let status = if error_count > 0 {
        SnapshotStatus::Error
    } else if exhausted_count > 0 {
        SnapshotStatus::Exhausted
    } else if warning_count > 0 {
        SnapshotStatus::Warning
    } else if stale_count > 0 {
        SnapshotStatus::Stale
    } else if snapshots.is_empty() {
        SnapshotStatus::NotConfigured
    } else if pending_count == snapshots.len() {
        SnapshotStatus::ManualPending
    } else {
        SnapshotStatus::Healthy
    };

    let plural = |n: usize, singular: &str, plural: &str| {
        if n == 1 {
            format!("{n} {singular}")
        } else {
            format!("{n} {plural}")
        }
    };
    let label = match status {
        SnapshotStatus::Healthy => "Burnrate: all quotas healthy".to_string(),
        SnapshotStatus::Warning => {
            format!(
                "Burnrate: {}",
                plural(warning_count, "low quota", "low quotas")
            )
        }
        SnapshotStatus::Exhausted => format!("Burnrate: {exhausted_count} critical"),
        SnapshotStatus::Error => {
            format!(
                "Burnrate: {}",
                plural(error_count, "refresh error", "refresh errors")
            )
        }
        SnapshotStatus::Stale => {
            format!(
                "Burnrate: {}",
                plural(stale_count, "stale reading", "stale readings")
            )
        }
        SnapshotStatus::NotConfigured => "Burnrate: no enabled accounts".to_string(),
        SnapshotStatus::ManualPending => format!(
            "Burnrate: {} awaiting fetch",
            plural(pending_count, "account", "accounts")
        ),
    };

    let menubar_title = match display {
        MenuBarDisplay::IconOnly => None,
        MenuBarDisplay::StatusBadge => {
            if critical_count > 0 {
                Some(format!("!{critical_count}"))
            } else if warning_count > 0 {
                Some(format!("⚠{warning_count}"))
            } else if stale_count > 0 {
                Some("~".to_string())
            } else {
                None
            }
        }
        MenuBarDisplay::WorstQuota => {
            if error_count > 0 {
                Some(format!("!{error_count}"))
            } else {
                // Find the lowest remaining % across ALL bounded live buckets (skipping projections).
                let worst_rem = snapshots
                    .iter()
                    .filter(|s| {
                        !matches!(
                            s.status,
                            SnapshotStatus::ManualPending | SnapshotStatus::NotConfigured
                        )
                    })
                    .flat_map(|s| s.usage_buckets.iter())
                    .filter(|b| {
                        !b.id.eq_ignore_ascii_case("local-projected")
                            && !b.id.eq_ignore_ascii_case("aws-projected")
                    })
                    .filter_map(|b| {
                        crate::notifications::bucket_used_pct(b)
                            .map(|used| (100.0 - used).clamp(0.0, 100.0))
                    })
                    .fold(f64::INFINITY, f64::min);
                if worst_rem.is_finite() {
                    Some(format!("{:.0}% left", worst_rem.clamp(0.0, 100.0)))
                } else if critical_count > 0 {
                    Some(format!("!{critical_count}"))
                } else if warning_count > 0 {
                    Some(format!("⚠{warning_count}"))
                } else {
                    None
                }
            }
        }
    };

    TraySummary {
        label,
        status,
        critical_count,
        warning_count,
        error_count,
        exhausted_count,
        stale_count,
        menubar_title,
        updated_at: Utc::now(),
    }
}

/// Whether macOS should switch to `NSApplicationActivationPolicy::Accessory`
/// (hidden from the Dock and Command-Tab switcher).
///
/// While the Dashboard window is open, Burnrate stays a `Regular` app so
/// Command-Tab and the Dock always bring you back to it. When `hide_from_dock`
/// is enabled and a menu-bar icon is installed, closing the Dashboard hides the
/// Dock icon while keeping Burnrate running in the menu bar.
pub(crate) fn should_hide_from_dock(
    main_visible: bool,
    hide_from_dock: bool,
    has_tray: bool,
) -> bool {
    !main_visible && hide_from_dock && has_tray
}

#[cfg(target_os = "macos")]
pub(crate) fn apply_activation_policy(hide_from_dock: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let policy = if hide_from_dock {
        NSApplicationActivationPolicy::Accessory
    } else {
        NSApplicationActivationPolicy::Regular
    };
    if app.activationPolicy() != policy {
        app.setActivationPolicy(policy);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn apply_activation_policy(_hide_from_dock: bool) {}

/// Registers a handler for the macOS reopen Apple Event (`aevt`/`rapp`), sent
/// when the Dock icon is clicked or the app is launched again while running.
#[cfg(target_os = "macos")]
pub(crate) fn install_macos_reopen_handler(on_reopen: impl Fn() + Send + Sync + 'static) {
    use std::sync::{Arc, OnceLock};

    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{ClassType, MainThreadMarker, class, define_class, msg_send, sel};

    type ReopenCallback = Arc<dyn Fn() + Send + Sync>;
    static REOPEN_HANDLER: OnceLock<ReopenCallback> = OnceLock::new();
    static HANDLER_PTR: OnceLock<usize> = OnceLock::new();

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "BurnrateReopenHandler"]
        struct BurnrateReopenHandler;

        impl BurnrateReopenHandler {
            #[unsafe(method(handleReopenEvent:withReplyEvent:))]
            fn handle_reopen(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
                if let Some(cb) = REOPEN_HANDLER.get() {
                    cb();
                }
            }
        }
    );

    if MainThreadMarker::new().is_none() {
        return;
    }
    let _ = REOPEN_HANDLER.set(Arc::new(on_reopen));
    autoreleasepool(|_| {
        let ptr = *HANDLER_PTR.get_or_init(|| unsafe {
            // `new` returns a +1 retained object; leak intentionally because
            // NSAppleEventManager does not retain its handlers.
            let obj: *mut BurnrateReopenHandler = msg_send![BurnrateReopenHandler::class(), new];
            obj as usize
        });
        unsafe {
            let manager: *mut AnyObject =
                msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
            if manager.is_null() {
                return;
            }
            let handler = ptr as *mut AnyObject;
            if handler.is_null() {
                return;
            }
            let _: () = msg_send![
                manager,
                setEventHandler: handler,
                andSelector: sel!(handleReopenEvent:withReplyEvent:),
                forEventClass: u32::from_be_bytes(*b"aevt"),
                andEventID: u32::from_be_bytes(*b"rapp")
            ];
        }
    });
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn install_macos_reopen_handler(_on_reopen: impl Fn() + Send + Sync + 'static) {}

#[cfg(target_os = "macos")]
pub(crate) fn activate_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn activate_app() {}

#[cfg(target_os = "macos")]
pub(crate) fn set_dock_icon_if_unbundled() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

    let in_bundle = std::env::current_exe()
        .map(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
        .unwrap_or(false);
    if in_bundle {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(ICON_PNG);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_dock_icon_if_unbundled() {}

/// Rebinds macOS's default winit `⌘Q` ("Quit Burnrate" → `terminate:`) menu item
/// to `performClose:` so pressing `Cmd+Q` hides the Dashboard to the menu bar
/// instead of terminating the background tray agent. Users can still fully exit
/// via "Quit Burnrate" in the system tray menu.
#[cfg(target_os = "macos")]
pub(crate) fn configure_macos_cmd_q_hides_to_tray() -> bool {
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(main_menu) = app.mainMenu() else {
        return false;
    };
    let Some(app_item) = main_menu.itemAtIndex(0) else {
        return false;
    };
    let Some(app_submenu) = app_item.submenu() else {
        return false;
    };
    let q_key = NSString::from_str("q");
    let empty_key = NSString::from_str("");
    let new_title = NSString::from_str("Close to Menu Bar");
    let count = app_submenu.numberOfItems();
    let mut patched = false;
    for idx in 0..count {
        if let Some(item) = app_submenu.itemAtIndex(idx) {
            let is_terminate = item.action() == Some(sel!(terminate:));
            let is_cmd_q = item.keyEquivalent().isEqualToString(&q_key);
            if is_terminate || is_cmd_q {
                item.setTitle(&new_title);
                // Clear AppKit's ⌘Q shortcut so Cmd+Q flows to egui without
                // beeping on the borderless HUD window, and retarget clicks
                // on the menu item to performClose: instead of terminate:.
                item.setKeyEquivalent(&empty_key);
                unsafe {
                    item.setAction(Some(sel!(performClose:)));
                    item.setTarget(None);
                }
                patched = true;
            }
        }
    }
    patched
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn configure_macos_cmd_q_hides_to_tray() -> bool {
    true
}

/// Restores standard opaque macOS window chrome (visible titlebar, window title,
/// and drag handle) on the main "Burnrate" Dashboard window.
///
/// The root viewport is created with `with_transparent(true)` solely so
/// `egui-wgpu` enables transparent backbuffers for the borderless Quick HUD
/// child window; without restoring `opaque` + `windowBackgroundColor` on the
/// main window, macOS renders its titlebar completely transparent.
#[cfg(target_os = "macos")]
pub(crate) fn configure_macos_main_window_opaque() -> bool {
    configure_macos_window_opaque("Burnrate")
}

#[cfg(target_os = "macos")]
pub(crate) fn configure_macos_window_opaque(title: &str) -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSColor, NSWindowTitleVisibility};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let target_title = NSString::from_str(title);
    for window in app.windows().iter() {
        if window.title().isEqualToString(&target_title) {
            window.setOpaque(true);
            let bg = NSColor::windowBackgroundColor();
            window.setBackgroundColor(Some(&bg));
            window.setTitlebarAppearsTransparent(false);
            window.setTitleVisibility(NSWindowTitleVisibility::Visible);
            window.invalidateShadow();
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn configure_macos_main_window_opaque() -> bool {
    true
}

// AppKit may report a menu-bar press as an outside click before tray-icon
// delivers the release. Let the release perform the one and only toggle.
#[cfg(target_os = "macos")]
fn pointer_over_status_item(item: Option<&objc2_app_kit::NSStatusItem>) -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let Some(window) = item.and_then(|i| i.button(mtm)).and_then(|b| b.window()) else {
        return false;
    };
    let frame = window.frame();
    let point = objc2_app_kit::NSEvent::mouseLocation();
    point.x >= frame.origin.x
        && point.x < frame.origin.x + frame.size.width
        && point.y >= frame.origin.y
        && point.y < frame.origin.y + frame.size.height
}

/// Installs a permission-free AppKit global mouse-down monitor that fires ONLY
/// for clicks in OTHER apps, dismissing the non-activating Burnrate HUD without
/// ever stealing focus from the user's active window.
#[cfg(target_os = "macos")]
fn install_macos_outside_click_monitor(
    action_tx: Sender<TrayAction>,
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
    item: Option<objc2::rc::Retained<objc2_app_kit::NSStatusItem>>,
) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2_app_kit::{NSEvent, NSEventMask};

    let mask =
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let block = RcBlock::new(move |_event: NonNull<NSEvent>| {
        if HUD_IS_OPEN.load(Ordering::Relaxed) && !pointer_over_status_item(item.as_deref()) {
            let _ = action_tx.send(TrayAction::DismissHud);
            wake();
        }
    });
    NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &block)
}

/// Configures the borderless HUD window on macOS so it floats over all Spaces
/// and fullscreen apps via `orderFrontRegardless` without activating Burnrate
/// or defocusing the user's current foreground application.
#[cfg(target_os = "macos")]
pub(crate) fn configure_macos_hud_window() -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSWindowCollectionBehavior};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let target_title = NSString::from_str("Burnrate HUD");
    let windows = app.windows();
    for window in windows.iter() {
        if window.title().isEqualToString(&target_title) {
            window.setOpaque(false);
            window.setHasShadow(true);
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::Transient,
            );
            window.orderFrontRegardless();
            window.invalidateShadow();
            return true;
        }
    }
    false
}

/// Refreshes macOS's native drop shadow mask for the transparent rounded HUD window
/// after a height change (e.g. expanding/collapsing an account row).
#[cfg(target_os = "macos")]
pub(crate) fn invalidate_macos_hud_shadow() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let target_title = NSString::from_str("Burnrate HUD");
    for window in app.windows().iter() {
        if window.title().isEqualToString(&target_title) {
            window.invalidateShadow();
            break;
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn configure_macos_hud_window() -> bool {
    true
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn invalidate_macos_hud_shadow() {}

/// Pure helper: compute top-left `(x, y)` in top-down logical coordinates for
/// a HUD popover centered under `anchor_center_x`, tucked `4pt` below the
/// screen's usable top edge (`visible_top`), and clamped inside `[vis_left + 8, vis_right - width - 8]`.
/// Works cleanly across multi-monitor setups including monitors to the left
/// (`vis_left < 0`) or above (`vis_top < 0`) the primary display.
#[cfg(any(target_os = "macos", test))]
fn compute_clamped_hud_pos(
    anchor_center_x: f32,
    hud_width: f32,
    vis_left: f32,
    vis_right: f32,
    vis_top: f32,
) -> egui::Pos2 {
    const EDGE_PAD: f32 = 8.0;
    const MENU_BAR_GAP: f32 = 4.0;
    let min_x = vis_left + EDGE_PAD;
    let max_x = (vis_right - hud_width - EDGE_PAD).max(min_x);
    let x = (anchor_center_x - hud_width * 0.5).clamp(min_x, max_x);
    let y = vis_top + MENU_BAR_GAP;
    egui::Pos2::new(x, y)
}

/// Computes the multi-monitor-aware egui-point `(top_left_pos, max_usable_height)`
/// for the menu-bar HUD popover. Divides OS logical coordinates by `zoom_factor`
/// because `egui-winit` multiplies `ViewportBuilder::position` by `zoom_factor`.
#[cfg(target_os = "macos")]
pub(crate) fn compute_hud_placement(
    anchor: Option<TrayClickAnchor>,
    hud_width: f32,
    _fallback_ppp: f32,
    zoom_factor: f32,
) -> (Option<egui::Pos2>, f32) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSScreen};

    const DEFAULT_MAX_H: f32 = 740.0;

    let Some(mtm) = MainThreadMarker::new() else {
        return (None, DEFAULT_MAX_H);
    };
    let screens = NSScreen::screens(mtm);
    let Some(primary) = screens.firstObject() else {
        return (None, DEFAULT_MAX_H);
    };
    let primary_h = primary.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    let zoom = zoom_factor.max(0.5);
    let hud_width_pt = hud_width * zoom;

    // Prefer the screen containing the live mouse cursor (handles vertically stacked
    // multi-monitor setups cleanly), then the tray icon anchor X/Y, then mainScreen.
    let target_screen = screens
        .iter()
        .find(|screen| {
            let f = screen.frame();
            mouse.x >= f.origin.x
                && mouse.x <= f.origin.x + f.size.width
                && mouse.y >= f.origin.y
                && mouse.y <= f.origin.y + f.size.height
        })
        .or_else(|| {
            anchor.and_then(|a| {
                screens.iter().find(|screen| {
                    let f = screen.frame();
                    let s = screen.backingScaleFactor().max(1.0);
                    let ax = a.icon_center_x_px / s;
                    ax >= f.origin.x - 8.0 && ax <= f.origin.x + f.size.width + 8.0
                })
            })
        })
        .or_else(|| NSScreen::mainScreen(mtm))
        .unwrap_or(primary);

    let full = target_screen.frame();
    let vis = target_screen.visibleFrame();
    let scale = target_screen.backingScaleFactor().max(1.0);

    let vis_left = vis.origin.x as f32;
    let vis_right = (vis.origin.x + vis.size.width) as f32;
    // Cocoa Y increases upward from primary screen's bottom-left; convert the
    // screen's usable top edge (right below that monitor's menu bar) to top-down coords.
    let vis_top = (primary_h - (vis.origin.y + vis.size.height)) as f32;
    let max_usable_h = (((vis.size.height as f32) - 16.0) / zoom).clamp(240.0, DEFAULT_MAX_H);

    // Prefer exact tray icon center X when it maps onto this screen, else logical mouse X.
    let screen_left = full.origin.x as f32;
    let screen_right = (full.origin.x + full.size.width) as f32;
    let center_x = anchor
        .map(|a| (a.icon_center_x_px / scale) as f32)
        .filter(|&x| x >= screen_left - 8.0 && x <= screen_right + 8.0)
        .unwrap_or(mouse.x as f32);

    let pos_pt = compute_clamped_hud_pos(center_x, hud_width_pt, vis_left, vis_right, vis_top);
    (
        Some(egui::Pos2::new(pos_pt.x / zoom, pos_pt.y / zoom)),
        max_usable_h,
    )
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn compute_hud_placement(
    anchor: Option<TrayClickAnchor>,
    hud_width: f32,
    fallback_ppp: f32,
    zoom_factor: f32,
) -> (Option<egui::Pos2>, f32) {
    const DEFAULT_MAX_H: f32 = 740.0;
    let ppp = fallback_ppp.max(1.0);
    let zoom = zoom_factor.max(0.5);
    let pos = anchor.and_then(|a| {
        // Wayland compositors commonly report (0, 0) for StatusNotifierItem Activate;
        // let the window manager place the HUD instead of shoving it half off-screen left.
        if a.icon_center_x_px.abs() < 1.0 && a.icon_bottom_y_px.abs() < 1.0 {
            return None;
        }
        let lx = ((a.icon_center_x_px as f32 / ppp) - hud_width * 0.5).max(8.0);
        let ly = (a.icon_bottom_y_px as f32 / ppp) + 4.0;
        Some(egui::Pos2::new(lx / zoom, ly / zoom))
    });
    (pos, DEFAULT_MAX_H)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProviderKind;

    #[test]
    fn dock_hides_only_when_dashboard_closed_setting_on_and_tray_present() {
        for main_visible in [false, true] {
            for hide_from_dock in [false, true] {
                for has_tray in [false, true] {
                    assert_eq!(
                        should_hide_from_dock(main_visible, hide_from_dock, has_tray),
                        !main_visible && hide_from_dock && has_tray,
                        "visible={main_visible} hide={hide_from_dock} tray={has_tray}"
                    );
                }
            }
        }
        // Open dashboard is never hidden from the Dock / Command-Tab.
        assert!(!should_hide_from_dock(true, true, true));
        assert!(should_hide_from_dock(false, true, true));
    }

    fn snap(status: SnapshotStatus) -> UsageSnapshot {
        UsageSnapshot {
            account_id: "id".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude".to_string(),
            status,
            email: None,
            subscription: None,
            usage_buckets: Vec::new(),
            quota: None,
            message: None,
            fetched_at: Utc::now(),
        }
    }

    #[test]
    fn summarize_prioritizes_critical_over_warning_and_healthy() {
        let summary = summarize(&[snap(SnapshotStatus::Healthy), snap(SnapshotStatus::Warning)]);
        assert_eq!(summary.status, SnapshotStatus::Warning);
        assert_eq!(summary.warning_count, 1);

        let critical = summarize(&[
            snap(SnapshotStatus::Warning),
            snap(SnapshotStatus::Exhausted),
        ]);
        assert_eq!(critical.status, SnapshotStatus::Exhausted);
        assert_eq!(critical.critical_count, 1);
    }

    #[test]
    fn hud_placement_clamps_cleanly_across_primary_and_negative_secondary_monitors() {
        // Primary notched MacBook Pro (1512x982, menu bar 38pt) — tray near right edge
        let pos = compute_clamped_hud_pos(1480.0, 420.0, 0.0, 1512.0, 38.0);
        assert_eq!(pos.x, 1512.0 - 420.0 - 8.0);
        assert_eq!(pos.y, 42.0);

        // External display to the left of primary (x in [-1920, 0], menu bar 24pt)
        let left_pos = compute_clamped_hud_pos(-300.0, 420.0, -1920.0, 0.0, 24.0);
        assert_eq!(left_pos.x, -510.0);
        assert_eq!(left_pos.y, 28.0);
    }
}
