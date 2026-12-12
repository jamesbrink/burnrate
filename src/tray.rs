//! Native system tray (`tray-icon` + `muda`), macOS Dock/Activation policy,
//! and tray summary aggregation.

use std::sync::mpsc::Sender;

use anyhow::{Context, Result};
use chrono::Utc;
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::models::{SnapshotStatus, TraySummary, UsageSnapshot};

const MENU_TOGGLE_HUD: &str = "toggle-hud";
const MENU_OPEN_DASHBOARD: &str = "open-dashboard";
const MENU_REFRESH: &str = "refresh";
const MENU_CHECK_UPDATES: &str = "check-updates";
const MENU_QUIT: &str = "quit";

#[derive(Debug, Clone)]
pub(crate) enum TrayAction {
    ToggleHud { anchor: Option<(f64, f64)> },
    OpenDashboard,
    RefreshFree,
    CheckUpdates,
    Quit,
}

pub(crate) struct TrayHandle {
    tray: TrayIcon,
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
        let check_updates = MenuItem::with_id(MENU_CHECK_UPDATES, "Check for Updates…", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id(MENU_QUIT, "Quit Burnrate", true, None);

        let menu = Menu::new();
        menu.append(&toggle_hud)?;
        menu.append(&open_dashboard)?;
        menu.append(&refresh)?;
        menu.append(&check_updates)?;
        menu.append(&separator)?;
        menu.append(&quit)?;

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
                        ..
                    } = event
                    {
                        let _ = tx_click.send(TrayAction::ToggleHud {
                            anchor: Some((position.x, position.y)),
                        });
                        wake_click();
                    }
                }
            })
            .ok();

        std::thread::Builder::new()
            .name("burnrate-tray-menu".to_string())
            .spawn(move || {
                let rx = MenuEvent::receiver();
                while let Ok(event) = rx.recv() {
                    let action = match event.id.as_ref() {
                        MENU_TOGGLE_HUD => Some(TrayAction::ToggleHud { anchor: None }),
                        MENU_OPEN_DASHBOARD => Some(TrayAction::OpenDashboard),
                        MENU_REFRESH => Some(TrayAction::RefreshFree),
                        MENU_CHECK_UPDATES => Some(TrayAction::CheckUpdates),
                        MENU_QUIT => Some(TrayAction::Quit),
                        _ => None,
                    };
                    if let Some(action) = action {
                        let _ = action_tx.send(action);
                        wake();
                    }
                }
            })
            .ok();

        Ok(Self { tray })
    }

    pub(crate) fn update_summary(&self, summary: &TraySummary) {
        let _ = self.tray.set_tooltip(Some(summary.label.as_str()));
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

pub(crate) fn summarize(snapshots: &[UsageSnapshot]) -> TraySummary {
    let critical_count = snapshots
        .iter()
        .filter(|snapshot| {
            matches!(
                snapshot.status,
                SnapshotStatus::Exhausted | SnapshotStatus::Error
            )
        })
        .count();
    let warning_count = snapshots
        .iter()
        .filter(|snapshot| snapshot.status == SnapshotStatus::Warning)
        .count();
    let stale_count = snapshots
        .iter()
        .filter(|snapshot| snapshot.status == SnapshotStatus::Stale)
        .count();

    let status = if critical_count > 0 {
        SnapshotStatus::Exhausted
    } else if warning_count > 0 {
        SnapshotStatus::Warning
    } else if stale_count > 0 {
        SnapshotStatus::Stale
    } else if snapshots.is_empty() {
        SnapshotStatus::NotConfigured
    } else {
        SnapshotStatus::Healthy
    };

    let label = match status {
        SnapshotStatus::Healthy => "Burnrate: all quotas healthy".to_string(),
        SnapshotStatus::Warning => format!("Burnrate: {warning_count} warning"),
        SnapshotStatus::Exhausted => format!("Burnrate: {critical_count} critical"),
        SnapshotStatus::NotConfigured => "Burnrate: no enabled accounts".to_string(),
        SnapshotStatus::Error => "Burnrate: refresh error".to_string(),
        SnapshotStatus::Stale => "Burnrate: data is stale".to_string(),
        SnapshotStatus::ManualPending => "Burnrate: manual fetch pending".to_string(),
    };

    TraySummary {
        label,
        status,
        critical_count,
        warning_count,
        updated_at: Utc::now(),
    }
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
    app.setActivationPolicy(policy);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn apply_activation_policy(_hide_from_dock: bool) {}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ProviderKind;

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
}
