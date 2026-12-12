//! Settings view: macOS Appearance (System / Light / Dark), Tray/Dock behavior,
//! Refresh & AWS Cost Safety, Alert Thresholds, and GitHub Releases Updates.

use egui::{ComboBox, RichText, ScrollArea, Slider, Ui, containers::Sides};

use crate::models::{
    AppSettings, AwsApiUsageStats, ThemePreference, UpdateChannel, UpdateInfo,
    format_duration_short,
};

use super::{
    accounts_view::{aws_refresh_policy_combo, render_aws_schedule_cost_notice},
    format,
    theme::Palette,
    widgets,
};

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
        ui.label(
            RichText::new("Settings")
                .size(23.0)
                .strong()
                .color(palette.fg),
        );
        ui.label(
            RichText::new(
                "Configure macOS appearance, refresh schedules, AWS cost safety guardrails, and thresholds",
            )
            .size(12.5)
            .color(palette.fg_soft),
        );
    });

    ui.add_space(14.0);

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 1. Appearance & Desktop Behavior (top card — easy to find!)
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.label(
                        RichText::new("Appearance & Tray")
                            .size(15.0)
                            .strong()
                            .color(palette.fg),
                    );

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new("Appearance").size(13.0).color(palette.fg));
                                ui.label(
                                    RichText::new(
                                        "Match macOS System appearance or lock Light / Dark mode",
                                    )
                                    .size(11.0)
                                    .color(palette.fg_soft),
                                );
                            });
                        },
                        |ui| {
                            if widgets::segmented_control(
                                ui,
                                palette,
                                &mut draft.theme,
                                &[
                                    (ThemePreference::System, ThemePreference::System.label()),
                                    (ThemePreference::Light, ThemePreference::Light.label()),
                                    (ThemePreference::Dark, ThemePreference::Dark.label()),
                                ],
                                false,
                            ) {
                                changed = true;
                            }
                        },
                    );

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

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new("Local insights sync interval")
                                    .size(13.0)
                                    .color(palette.fg),
                            );
                        },
                        |ui| {
                            ComboBox::from_id_salt("insights_sync_interval")
                                .selected_text(format!(
                                    "Every {}",
                                    format_duration_short(draft.insights_refresh_secs)
                                ))
                                .show_ui(ui, |ui| {
                                    for &secs in &[300u64, 600, 1800, 3600] {
                                        let label =
                                            format!("Every {}", format_duration_short(secs));
                                        if ui
                                            .selectable_value(
                                                &mut draft.insights_refresh_secs,
                                                secs,
                                                label,
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        },
                    );
                });
            });

            ui.add_space(12.0);

            // 2. Refresh & AWS Cost Safety
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.label(
                        RichText::new("Refresh Schedules & AWS Cost Safety")
                            .size(15.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Free providers poll on your global interval. Billable AWS Cost Explorer accounts default to Manual-only and persist cached snapshots across restarts.",
                            )
                            .size(11.5)
                            .color(palette.fg_soft),
                        )
                        .wrap(),
                    );

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Default refresh interval (free providers)");
                        },
                        |ui| {
                            ComboBox::from_id_salt("global_refresh_interval")
                                .selected_text(format!(
                                    "Every {}",
                                    format_duration_short(draft.default_refresh_secs)
                                ))
                                .show_ui(ui, |ui| {
                                    for &secs in &[60u64, 180, 300, 600, 900, 1800, 3600] {
                                        let label =
                                            format!("Every {}", format_duration_short(secs));
                                        if ui
                                            .selectable_value(
                                                &mut draft.default_refresh_secs,
                                                secs,
                                                label,
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        },
                    );

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label("AWS Cost Explorer default policy");
                                ui.label(
                                    RichText::new(
                                        "AWS billing data updates ~once per day; Manual or Daily keeps API spend minimal.",
                                    )
                                    .size(11.0)
                                    .color(palette.fg_faint),
                                );
                            });
                        },
                        |ui| {
                            if aws_refresh_policy_combo(
                                ui,
                                "aws_default_policy",
                                &mut draft.aws_default_policy,
                                false,
                                1,
                            ) {
                                changed = true;
                            }
                        },
                    );
                    render_aws_schedule_cost_notice(
                        ui,
                        palette,
                        draft.aws_default_policy,
                        1,
                        Some(draft.aws_monthly_request_cap),
                    );

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("AWS monthly Cost Explorer request cap");
                        },
                        |ui| {
                            let cap_text = if draft.aws_monthly_request_cap == 0 {
                                "Unlimited (not recommended)".to_string()
                            } else {
                                format!(
                                    "{} req/mo (max {}/mo)",
                                    draft.aws_monthly_request_cap,
                                    format::format_usd(
                                        f64::from(draft.aws_monthly_request_cap) * 0.01
                                    )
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

            // 3. Quota Alert Thresholds
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.label(
                        RichText::new("Alert Thresholds")
                            .size(15.0)
                            .strong()
                            .color(palette.fg),
                    );
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Warning when remaining ≤");
                        },
                        |ui| {
                            if ui
                                .add(
                                    Slider::new(&mut draft.warning_threshold_pct, 5.0..=50.0)
                                        .suffix("%"),
                                )
                                .changed()
                            {
                                if draft.critical_threshold_pct > draft.warning_threshold_pct {
                                    draft.critical_threshold_pct = draft.warning_threshold_pct;
                                }
                                changed = true;
                            }
                        },
                    );
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Critical when remaining ≤");
                        },
                        |ui| {
                            if ui
                                .add(
                                    Slider::new(&mut draft.critical_threshold_pct, 1.0..=30.0)
                                        .suffix("%"),
                                )
                                .changed()
                            {
                                if draft.critical_threshold_pct > draft.warning_threshold_pct {
                                    draft.warning_threshold_pct = draft.critical_threshold_pct;
                                }
                                changed = true;
                            }
                        },
                    );
                });
            });

            ui.add_space(12.0);

            // 4. Updates
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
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
                        },
                        |ui| {
                            let check_label = if update_state.checking {
                                "Checking…"
                            } else {
                                "Check for Updates"
                            };
                            if widgets::subtle_button(
                                ui,
                                palette,
                                check_label,
                                !update_state.checking,
                            )
                            .clicked()
                            {
                                action = Some(SettingsAction::CheckForUpdates);
                            }
                        },
                    );

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Release channel");
                        },
                        |ui| {
                            if widgets::segmented_control(
                                ui,
                                palette,
                                &mut draft.update_channel,
                                &[
                                    (UpdateChannel::Stable, UpdateChannel::Stable.label()),
                                    (UpdateChannel::Nightly, UpdateChannel::Nightly.label()),
                                ],
                                false,
                            ) {
                                changed = true;
                            }
                        },
                    );

                    if let Some(upd) = &update_state.available {
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            Sides::new().shrink_left().show(
                                ui,
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Burnrate v{} is available (current v{})",
                                            upd.version, upd.current_version
                                        ))
                                        .strong()
                                        .color(palette.ember),
                                    );
                                },
                                |ui| {
                                    ui.horizontal(|ui| {
                                        if let Some(dl) = &upd.download_url
                                            && widgets::primary_button(ui, palette, "Download")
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
                            if let Some(body) = &upd.body {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(body.chars().take(600).collect::<String>())
                                            .size(11.5)
                                            .color(palette.fg_soft),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    } else if let Some(note) = &update_state.up_to_date_note {
                        ui.label(RichText::new(note).size(12.0).color(palette.ok));
                    } else if let Some(err) = &update_state.error {
                        ui.label(RichText::new(err).size(12.0).color(palette.crit));
                    }
                });
            });
        });

    if changed {
        action = Some(SettingsAction::SaveSettings(draft));
    }

    action
}
