//! Settings view: Appearance, Tray/Dock behavior, Refresh & AWS Cost Safety,
//! Thresholds, Local Insights, and native GitHub Releases Update Checker.

use egui::{ComboBox, RichText, ScrollArea, Slider, Ui};

use crate::models::{
    AppSettings, AwsApiUsageStats, ThemePreference, UpdateChannel, UpdateInfo,
    format_duration_short,
};

use super::{accounts_view::refresh_policy_combo, format, theme::Palette, widgets};

pub(crate) enum SettingsAction {
    SaveSettings(AppSettings),
    CheckForUpdates,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct UpdateUiState {
    pub checking: bool,
    pub available: Option<UpdateInfo>,
    pub up_to_date_note: Option<String>,
    pub error: Option<String>,
}

pub(crate) fn render_settings(
    ui: &mut Ui,
    palette: Palette,
    settings: &AppSettings,
    aws_usage: &AwsApiUsageStats,
    update_state: &UpdateUiState,
) -> Option<SettingsAction> {
    let mut action = None;
    let mut draft = settings.clone();
    let mut changed = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new("Settings").size(22.0).strong().color(palette.fg));
        ui.label(
            RichText::new("Configure refresh intervals, AWS cost safety guardrails, thresholds, and appearance")
                .size(12.0)
                .color(palette.fg_soft),
        );
    });

    ui.add_space(10.0);

    ScrollArea::vertical().show(ui, |ui| {
        // 1. Refresh & Cost Safety (prominent first card!)
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Refresh Schedules & AWS Cost Safety")
                    .size(15.0)
                    .strong()
                    .color(palette.fg),
            );
            ui.label(
                RichText::new(
                    "Free providers poll on your global interval. Billable AWS Cost Explorer accounts default to Manual-only and persist cached snapshots across restarts.",
                )
                .size(11.5)
                .color(palette.fg_soft),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label("Default refresh interval (free providers):");
                ComboBox::from_id_salt("global_refresh_interval")
                    .selected_text(format!("Every {}", format_duration_short(draft.default_refresh_secs)))
                    .show_ui(ui, |ui| {
                        for &secs in &[60u64, 180, 300, 600, 900, 1800, 3600] {
                            let label = format!("Every {}", format_duration_short(secs));
                            if ui
                                .selectable_value(&mut draft.default_refresh_secs, secs, label)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
            });

            ui.horizontal(|ui| {
                ui.label("AWS Cost Explorer default policy:");
                if refresh_policy_combo(
                    ui,
                    "aws_default_policy",
                    &mut draft.aws_default_policy,
                    false,
                ) {
                    changed = true;
                }
            });

            ui.horizontal(|ui| {
                ui.label("AWS monthly Cost Explorer request cap:");
                let cap_text = if draft.aws_monthly_request_cap == 0 {
                    "Unlimited (not recommended)".to_string()
                } else {
                    format!(
                        "{} req/mo (max {}/mo)",
                        draft.aws_monthly_request_cap,
                        format::format_usd(f64::from(draft.aws_monthly_request_cap) * 0.01)
                    )
                };
                ComboBox::from_id_salt("aws_monthly_cap")
                    .selected_text(cap_text)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for &(cap, desc) in &[
                            (30u32, "30 requests / month ($0.30 max)"),
                            (60, "60 requests / month ($0.60 max) — Safe default"),
                            (100, "100 requests / month ($1.00 max)"),
                            (300, "300 requests / month ($3.00 max)"),
                            (0, "Unlimited (disable hard cap)"),
                        ] {
                            if ui
                                .selectable_value(&mut draft.aws_monthly_request_cap, cap, desc)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
            });

            ui.add_space(4.0);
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

        ui.add_space(10.0);

        // 2. Quota Alert Thresholds
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Alert Thresholds")
                    .size(15.0)
                    .strong()
                    .color(palette.fg),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Warning when remaining ≤");
                if ui
                    .add(Slider::new(&mut draft.warning_threshold_pct, 5.0..=50.0).suffix("%"))
                    .changed()
                {
                    if draft.critical_threshold_pct > draft.warning_threshold_pct {
                        draft.critical_threshold_pct = draft.warning_threshold_pct;
                    }
                    changed = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label("Critical when remaining ≤");
                if ui
                    .add(Slider::new(&mut draft.critical_threshold_pct, 1.0..=30.0).suffix("%"))
                    .changed()
                {
                    if draft.critical_threshold_pct > draft.warning_threshold_pct {
                        draft.warning_threshold_pct = draft.critical_threshold_pct;
                    }
                    changed = true;
                }
            });
        });

        ui.add_space(10.0);

        // 3. Appearance & Desktop Behavior
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Appearance & Tray")
                    .size(15.0)
                    .strong()
                    .color(palette.fg),
            );
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label("Theme:");
                for pref in [
                    ThemePreference::System,
                    ThemePreference::Dark,
                    ThemePreference::Light,
                ] {
                    if ui
                        .selectable_value(&mut draft.theme, pref, pref.label())
                        .changed()
                    {
                        changed = true;
                    }
                }
            });

            if ui
                .checkbox(
                    &mut draft.hide_from_dock,
                    "Hide from Dock when Dashboard window is closed (macOS menu-bar mode)",
                )
                .changed()
            {
                changed = true;
            }
            if ui
                .checkbox(&mut draft.start_in_tray, "Start minimized in system tray")
                .changed()
            {
                changed = true;
            }

            ui.horizontal(|ui| {
                ui.label("Local insights sync interval:");
                ComboBox::from_id_salt("insights_sync_interval")
                    .selected_text(format!(
                        "Every {}",
                        format_duration_short(draft.insights_refresh_secs)
                    ))
                    .show_ui(ui, |ui| {
                        for &secs in &[300u64, 600, 1800, 3600] {
                            let label = format!("Every {}", format_duration_short(secs));
                            if ui
                                .selectable_value(&mut draft.insights_refresh_secs, secs, label)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
            });
        });

        ui.add_space(10.0);

        // 4. Native GitHub Releases Update Checker
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Updates")
                        .size(15.0)
                        .strong()
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .size(12.0)
                        .color(palette.fg_faint),
                );
            });
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label("Release channel:");
                for ch in [UpdateChannel::Stable, UpdateChannel::Nightly] {
                    if ui
                        .selectable_value(&mut draft.update_channel, ch, ch.label())
                        .changed()
                    {
                        changed = true;
                    }
                }
                let check_label = if update_state.checking {
                    "Checking…"
                } else {
                    "Check for Updates"
                };
                if ui
                    .add_enabled(!update_state.checking, egui::Button::new(check_label))
                    .clicked()
                {
                    action = Some(SettingsAction::CheckForUpdates);
                }
            });

            if let Some(upd) = &update_state.available {
                ui.add_space(6.0);
                widgets::compact_card_frame(palette).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Burnrate v{} is available (current v{})",
                                upd.version, upd.current_version
                            ))
                            .strong()
                            .color(palette.ember),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Open Release").clicked() {
                                let _ = open::that(&upd.release_url);
                            }
                            if let Some(dl) = &upd.download_url
                                && ui.small_button("Download").clicked()
                            {
                                let _ = open::that(dl);
                            }
                        });
                    });
                    if let Some(body) = &upd.body {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(body.chars().take(600).collect::<String>())
                                .size(11.5)
                                .color(palette.fg_soft),
                        );
                    }
                });
            } else if let Some(note) = &update_state.up_to_date_note {
                ui.add_space(4.0);
                ui.label(RichText::new(note).size(12.0).color(palette.ok));
            } else if let Some(err) = &update_state.error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(12.0).color(palette.crit));
            }
        });
    });

    if changed {
        action = Some(SettingsAction::SaveSettings(draft));
    }

    action
}
