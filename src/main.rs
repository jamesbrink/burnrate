#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_api;
mod agent_skill;
mod autostart;
mod cli;
mod config;
mod debug;
mod insights;
mod ipc;
mod key_store;
mod mcp;
mod models;
mod notifications;
mod providers;
mod state;
mod storage;
mod tray;
mod ui;
#[cfg(feature = "updater")]
mod updater;
mod web;

use std::sync::Arc;

use egui::ViewportBuilder;
use state::AppState;
use ui::BurnrateApp;

fn fail_startup(error: &anyhow::Error) -> ! {
    eprintln!("Burnrate failed to start: {error:#}");
    #[cfg(target_os = "macos")]
    {
        use std::io::IsTerminal;
        if !std::io::stderr().is_terminal() {
            show_fatal_alert(&format!("{error:#}"));
        }
    }
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn show_fatal_alert(message: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication, NSApplicationActivationPolicy};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);

    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str("Burnrate failed to start"));
    alert.setInformativeText(&NSString::from_str(message));
    alert.runModal();
}

/// A menu-bar monitor does not need a high-throughput GPU setup: prefer the
/// integrated GPU, the driver's memory-saving allocation strategy and a single
/// frame of latency (already eframe's default, kept explicit).
fn low_memory_wgpu() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{SurfaceConfig, WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
    use eframe::wgpu;

    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let base = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..base(adapter)
    });
    WgpuConfiguration {
        surface: SurfaceConfig::LOW_LATENCY,
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = cli::maybe_run(&args) {
        std::process::exit(code);
    }

    insights::remember_launch_binary();
    let state = match AppState::load() {
        Ok(state) => state,
        Err(error) => fail_startup(&error),
    };

    let runtime = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .enable_all()
            .build()
            .expect("failed to build Tokio runtime"),
    );

    let force_show = args.iter().any(|arg| arg == "--show");
    // Always show the main window on first launch (`is_first_run`) so new users
    // never experience a confusing silent "ghost launch".
    let start_hidden = state.settings().start_in_tray && !force_show && !state.is_first_run();

    let mut viewport = ViewportBuilder::default()
        .with_title("Burnrate")
        .with_inner_size([1260.0, 830.0])
        .with_min_inner_size([980.0, 650.0])
        .with_transparent(true)
        .with_visible(!start_hidden)
        .with_active(!start_hidden);
    if let Some(icon) = tray::load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        wgpu_options: low_memory_wgpu(),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "Burnrate",
        native_options,
        Box::new(move |cc| Ok(Box::new(BurnrateApp::new(cc, state, runtime, start_hidden)))),
    ) {
        eprintln!("Burnrate UI exited with error: {err}");
        std::process::exit(1);
    }
}
