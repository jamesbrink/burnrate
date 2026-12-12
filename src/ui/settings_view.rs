//! Settings view: macOS Appearance (System / Light / Dark), Tray/Dock behavior,
//! Refresh & AWS Cost Safety, Alert Thresholds, and GitHub Releases Updates.

use egui::{ComboBox, RichText, ScrollArea, Slider, Ui, containers::Sides};

use crate::models::{
    AppSettings, AwsApiUsageStats, ThemePreference, UpdateChannel, UpdateInfo,
    format_duration_short,
};

use super::{accounts_view::aws_refresh_policy_editor, format, theme::Palette, widgets};

pub(crate) enum SettingsAction {
    SaveSettings(AppSettings),
    CheckForUpdates,
    SendTestNotification,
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

                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(
                            RichText::new("AWS Cost Explorer default schedule")
                                .size(13.0)
                                .color(palette.fg),
                        );
                        ui.label(
                            RichText::new(
                                "AWS billing data updates ~once per day; Manual or Daily keeps API spend minimal.",
                            )
                            .size(11.0)
                            .color(palette.fg_faint),
                        );
                        ui.add_space(2.0);
                        // Keep a local draft in egui memory so exploring intervals & units
                        // shows live monthly cost safely without firing billable AWS calls
                        // until the user explicitly clicks Apply AWS Schedule!
                        let aws_draft_id = egui::Id::unique("settings_aws_policy_draft");
                        let mut aws_draft = ui
                            .ctx()
                            .data(|d| d.get_temp::<crate::models::RefreshPolicy>(aws_draft_id))
                            .unwrap_or(draft.aws_default_policy);
                        let aws_draft_before = aws_draft;
                        let _ = aws_refresh_policy_editor(
                            ui,
                            palette,
                            "settings_aws_default_policy",
                            &mut aws_draft,
                            false,
                            aws_draft_before,
                            1,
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
                                        d.remove::<crate::models::RefreshPolicy>(aws_draft_id);
                                    });
                                } else if widgets::subtle_button(ui, palette, "Reset", true)
                                    .clicked()
                                {
                                    ui.ctx().data_mut(|d| {
                                        d.remove::<crate::models::RefreshPolicy>(aws_draft_id);
                                    });
                                } else {
                                    ui.ctx().data_mut(|d| {
                                        d.insert_temp(aws_draft_id, aws_draft);
                                    });
                                }
                            });
                        } else {
                            ui.ctx().data_mut(|d| {
                                d.remove::<crate::models::RefreshPolicy>(aws_draft_id);
                            });
                        }
                    });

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

            // 3. Desktop Notifications
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new("Desktop Notifications")
                                    .size(15.0)
                                    .strong()
                                    .color(palette.fg),
                            );
                        },
                        |ui| {
                            if widgets::subtle_button(
                                ui,
                                palette,
                                "Send Test",
                                draft.notifications_enabled,
                            )
                            .on_hover_text("Send a sample desktop notification right now")
                            .clicked()
                            {
                                action = Some(SettingsAction::SendTestNotification);
                            }
                        },
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Notify when any account reaches its quota threshold (e.g. 80% of 5-hour or Weekly) or loses authentication. Fine-tune per account & per quota type in Accounts → Edit.",
                            )
                            .size(11.5)
                            .color(palette.fg_soft),
                        )
                        .wrap(),
                    );
                    if ui
                        .checkbox(
                            &mut draft.notifications_enabled,
                            "Enable desktop notifications globally",
                        )
                        .changed()
                    {
                        changed = true;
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
                                    ui.label("Default usage alert threshold");
                                    ui.label(
                                        RichText::new(format!(
                                            "Notifies at {used_pct}% used ({left_pct}% remaining)"
                                        ))
                                        .size(11.0)
                                        .color(palette.fg_faint),
                                    );
                                });
                            },
                            |ui| {
                                let resp = ui.add(
                                    Slider::new(&mut notif_val, 50.0..=100.0)
                                        .step_by(5.0)
                                        .suffix("% used"),
                                );
                                if resp.dragged() {
                                    ui.ctx().data_mut(|d| d.insert_temp(notif_slider_id, notif_val));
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
                        if ui
                            .checkbox(
                                &mut draft.notify_on_errors,
                                "Notify when an account session expires or errors",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });
                });
            });

            ui.add_space(12.0);

            // 4. Quota Alert Thresholds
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
                    let warn_slider_id = egui::Id::unique("settings_warn_threshold_draft");
                    let crit_slider_id = egui::Id::unique("settings_crit_threshold_draft");
                    let mut warn_val = ui
                        .ctx()
                        .data(|d| d.get_temp::<f64>(warn_slider_id))
                        .unwrap_or(draft.warning_threshold_pct);
                    let mut crit_val = ui
                        .ctx()
                        .data(|d| d.get_temp::<f64>(crit_slider_id))
                        .unwrap_or(draft.critical_threshold_pct);
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Warning when remaining ≤");
                        },
                        |ui| {
                            let resp =
                                ui.add(Slider::new(&mut warn_val, 5.0..=50.0).suffix("%"));
                            if resp.dragged() {
                                ui.ctx().data_mut(|d| d.insert_temp(warn_slider_id, warn_val));
                            } else if resp.drag_stopped() || resp.lost_focus() || resp.changed() {
                                ui.ctx().data_mut(|d| d.remove::<f64>(warn_slider_id));
                                if (warn_val - draft.warning_threshold_pct).abs() > 0.01 {
                                    draft.warning_threshold_pct = warn_val;
                                    if draft.critical_threshold_pct > draft.warning_threshold_pct {
                                        draft.critical_threshold_pct = draft.warning_threshold_pct;
                                    }
                                    changed = true;
                                }
                            }
                        },
                    );
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label("Critical when remaining ≤");
                        },
                        |ui| {
                            let resp =
                                ui.add(Slider::new(&mut crit_val, 1.0..=30.0).suffix("%"));
                            if resp.dragged() {
                                ui.ctx().data_mut(|d| d.insert_temp(crit_slider_id, crit_val));
                            } else if resp.drag_stopped() || resp.lost_focus() || resp.changed() {
                                ui.ctx().data_mut(|d| d.remove::<f64>(crit_slider_id));
                                if (crit_val - draft.critical_threshold_pct).abs() > 0.01 {
                                    draft.critical_threshold_pct = crit_val;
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
