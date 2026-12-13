//! Settings view: Appearance & Menu Bar, Open at Login, Local Insights,
//! Refresh & AWS Cost Safety, unified Alerts & Notifications, Agent Integration, and Updates.

use std::collections::BTreeSet;

use egui::{ComboBox, Frame, Margin, RichText, ScrollArea, Ui, containers::Sides};

use crate::agent_skill::{AgentIntegrationStatus, TargetInstallState};
#[cfg(feature = "updater")]
use crate::models::UpdateChannel;
use crate::models::{
    AccountView, AppSettings, AwsApiUsageStats, AwsCostFilter, MenuBarDisplay, ProviderKind,
    RefreshPolicy, ThemePreference, UpdateInfo, format_duration_short,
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_settings(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    settings: &AppSettings,
    aws_usage: &AwsApiUsageStats,
    update_state: &UpdateUiState,
    agent_state: &mut AgentIntegrationUiState,
    open_at_login: bool,
    sending_test_notif: bool,
    test_notif_feedback: Option<&Result<String, String>>,
    scroll_to_updates: bool,
) -> Vec<SettingsAction> {
    let mut actions: Vec<SettingsAction> = Vec::new();
    let mut draft = settings.clone();
    let mut changed = false;

    let platform_subtitle = if cfg!(target_os = "macos") {
        "Configure macOS appearance, menu-bar readout, refresh schedules, AWS cost guardrails, and alerts"
    } else {
        "Configure appearance, system tray, refresh schedules, AWS cost guardrails, and alerts"
    };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new("Settings")
                .size(23.0)
                .strong()
                .color(palette.fg),
        );
        ui.label(
            RichText::new(platform_subtitle)
                .size(12.5)
                .color(palette.fg_soft),
        );
    });

    ui.add_space(14.0);

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Reserve clean breathing room on the right so the scrollbar never crowds card borders.
            Frame::NONE
                .inner_margin(Margin {
                    left: 0,
                    right: 12,
                    top: 0,
                    bottom: 8,
                })
                .show(ui, |ui| {
            // 1. Appearance, Menu Bar & Startup
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.label(
                        RichText::new("Appearance & Menu Bar")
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
                                        "Follow system appearance or lock Light / Dark mode",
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

                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new("Menu bar indicator")
                                        .size(13.0)
                                        .color(palette.fg),
                                );
                                ui.label(
                                    RichText::new(
                                        "Show live alert badge or worst remaining quota next to the tray icon",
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
                                &mut draft.menubar_display,
                                &[
                                    (MenuBarDisplay::IconOnly, MenuBarDisplay::IconOnly.label()),
                                    (
                                        MenuBarDisplay::StatusBadge,
                                        MenuBarDisplay::StatusBadge.label(),
                                    ),
                                    (
                                        MenuBarDisplay::WorstQuota,
                                        MenuBarDisplay::WorstQuota.label(),
                                    ),
                                ],
                                false,
                            ) {
                                changed = true;
                            }
                        },
                    );

                    let mut login_draft = open_at_login;
                    if ui
                        .checkbox(&mut login_draft, "Open Burnrate automatically at login")
                        .changed()
                    {
                        actions.push(SettingsAction::ToggleOpenAtLogin(login_draft));
                    }

                    if cfg!(target_os = "macos")
                        && ui
                            .checkbox(
                                &mut draft.hide_from_dock,
                                "Hide Dock icon (run in menu bar only)",
                            )
                            .on_hover_text(
                                "Removes Burnrate from the macOS Dock and Cmd+Tab switcher while keeping the menu-bar icon active.",
                            )
                            .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut draft.start_in_tray,
                            "Start silently in menu bar / system tray on subsequent launches",
                        )
                        .changed()
                    {
                        changed = true;
                    }

                    ui.separator();

                    if ui
                        .checkbox(
                            &mut draft.local_insights,
                            "Enable Local Insights (index local AI agent session logs for API-equivalent burn)",
                        )
                        .changed()
                    {
                        changed = true;
                    }

                    ui.add_enabled_ui(draft.local_insights, |ui| {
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
            });

            ui.add_space(12.0);

            // 2. Refresh & AWS Cost Safety
            let aws_inherited_reqs = total_inherited_aws_requests(accounts);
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
                                "Free providers poll on your global interval. AWS Cost Explorer accounts default to Daily (24h) and persist cached snapshots across restarts.",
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
                        let inherited_note = if aws_inherited_reqs > 1 {
                            format!(
                                "Estimates below reflect {aws_inherited_reqs} total req/fetch across AWS accounts using this default."
                            )
                        } else {
                            "AWS billing data updates ~once per day; Manual or Daily keeps API spend minimal.".to_string()
                        };
                        ui.label(
                            RichText::new(inherited_note)
                                .size(11.0)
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
                            ui.label("AWS monthly Cost Explorer request cap");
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

            // 3. Unified Alerts & Desktop Notifications (consistent `% used` scale!)
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 9.0;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new("Alerts & Desktop Notifications")
                                    .size(15.0)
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
                                "All alert thresholds use the same % used scale. Customize per-account & per-quota-type rules (e.g. 5-hour vs Weekly) in Accounts → Edit.",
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

                    if draft.notifications_enabled
                        && let Some(feedback) = test_notif_feedback
                    {
                        let (msg, col) = match feedback {
                            Ok(ok) => (ok.as_str(), palette.ok),
                            Err(err) => (err.as_str(), palette.crit),
                        };
                        ui.add(egui::Label::new(RichText::new(msg).size(11.5).color(col)).wrap());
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
                                    ui.label("Default push notification threshold");
                                    ui.label(
                                        RichText::new(format!(
                                            "Notifies at {used_pct}% used ({left_pct}% left)"
                                        ))
                                        .size(11.0)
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

                    ui.separator();

                    ui.label(
                        RichText::new("Dashboard Status Colors")
                            .size(13.0)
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
                                ui.label("Warning status color at");
                                ui.label(
                                    RichText::new(format!(
                                        "Turns amber at {warn_u}% used ({}% left)",
                                        100u32.saturating_sub(warn_u)
                                    ))
                                    .size(11.0)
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
                                ui.label("Critical / exhausted color at");
                                ui.label(
                                    RichText::new(format!(
                                        "Turns red at {crit_u}% used ({}% left)",
                                        100u32.saturating_sub(crit_u)
                                    ))
                                    .size(11.0)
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

            // 4. Agent Integration (optional CLI link, standard SKILL.md installer, MCP snippet)
            render_agent_integration_card(ui, palette, agent_state, &mut actions);

            ui.add_space(12.0);

            // 5. Updates (compiled out when built with `--no-default-features`)
            #[cfg(feature = "updater")]
            {
                let updates_card = widgets::card_frame(palette).show(ui, |ui| {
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
                            let busy_update = update_state.checking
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
                            if widgets::subtle_button(
                                ui,
                                palette,
                                check_label,
                                !busy_update,
                            )
                            .clicked()
                            {
                                actions.push(SettingsAction::CheckForUpdates);
                            }
                        },
                    );

                    if ui
                        .checkbox(
                            &mut draft.auto_check_updates,
                            "Automatically check for updates",
                        )
                        .on_hover_text(
                            "Checks GitHub Releases on launch and periodically in the background (or set BURNRATE_NO_UPDATE_CHECK=1 to suppress).",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    let auto_install_tip = if cfg!(target_os = "macos") {
                        "Verifies SHA-256 & macOS code signature, replaces Burnrate.app in place, and reloads automatically — no DMG download needed."
                    } else {
                        "Verifies SHA-256 checksum & binary integrity, replaces Burnrate in place, and reloads automatically."
                    };
                    ui.add_enabled_ui(
                        draft.auto_check_updates && update_state.self_update_supported,
                        |ui| {
                            if ui
                                .checkbox(
                                    &mut draft.auto_install_updates,
                                    "Automatically download, install, and relaunch updates",
                                )
                                .on_hover_text(auto_install_tip)
                                .changed()
                            {
                                changed = true;
                            }
                        },
                    );
                    if !update_state.self_update_supported
                        && let Some(reason) = &update_state.self_update_unsupported_reason
                    {
                        ui.add(
                            egui::Label::new(
                                RichText::new(reason).size(11.0).color(palette.fg_faint),
                            )
                            .wrap(),
                        );
                    }
                    if std::env::var_os("BURNRATE_NO_UPDATE_CHECK").is_some() {
                        ui.label(
                            RichText::new(
                                "Automatic checks are currently suppressed by BURNRATE_NO_UPDATE_CHECK.",
                            )
                            .size(11.0)
                            .color(palette.fg_faint),
                        );
                    }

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
                                        if widgets::primary_button(ui, palette, "Restart Now")
                                            .clicked()
                                        {
                                            actions.push(SettingsAction::RestartToApplyUpdate);
                                        }
                                    },
                                );
                            } else if let Some(phase) = &update_state.installing {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(
                                            RichText::new(phase.label(&version_display))
                                                .strong()
                                                .color(palette.ember),
                                        );
                                    });
                                    let frac = phase.progress_fraction().unwrap_or(0.25);
                                    widgets::full_width_progress_bar(
                                        ui,
                                        palette,
                                        frac,
                                        palette.ember,
                                        6.0,
                                    );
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
                                            if update_state.self_update_supported
                                                && upd.download_url.is_some()
                                            {
                                                if widgets::primary_button(
                                                    ui,
                                                    palette,
                                                    "Update & Restart",
                                                )
                                                .clicked()
                                                {
                                                    actions.push(SettingsAction::InstallUpdateNow);
                                                }
                                            } else if let Some(dl) = &upd.download_url
                                                && widgets::subtle_button(
                                                    ui, palette, "Download", true,
                                                )
                                                .clicked()
                                            {
                                                let _ = open::that(dl);
                                            }
                                            if widgets::subtle_button(
                                                ui,
                                                palette,
                                                "Release Notes",
                                                true,
                                            )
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
                                            .size(11.5)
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
                        ui.add(
                            egui::Label::new(RichText::new(err).size(12.0).color(palette.crit))
                                .wrap(),
                        );
                    }
                });
                });
                if scroll_to_updates {
                    ui.scroll_to_rect_animation(
                        updates_card.response.rect,
                        Some(egui::Align::BOTTOM),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            }
            #[cfg(not(feature = "updater"))]
            let _ = (update_state, scroll_to_updates);
                });
        });

    if changed {
        actions.insert(0, SettingsAction::SaveSettings(draft));
    }

    actions
}

fn render_agent_integration_card(
    ui: &mut Ui,
    palette: Palette,
    agent_state: &mut AgentIntegrationUiState,
    actions: &mut Vec<SettingsAction>,
) {
    widgets::card_frame(palette).show(ui, |ui| {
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
                                .size(15.0)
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
                        "Expose live quotas, spend, budgets, and alerts to AI coding agents via the open Agent Skills standard (SKILL.md), the local CLI, or optional MCP.",
                    )
                    .size(11.5)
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
                                    .size(11.0)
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
                                .size(11.0)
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
                                        ui.label(RichText::new(label).size(11.0).color(color));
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
                                .size(11.0)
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
                    RichText::new("Unable to inspect local agent skill directories.")
                        .size(11.5)
                        .color(palette.fg_faint),
                );
            }

            if let Some(feedback) = &agent_state.feedback {
                let (msg, color) = match feedback {
                    Ok(ok) => (ok.as_str(), palette.ok),
                    Err(err) => (err.as_str(), palette.crit),
                };
                ui.add(egui::Label::new(RichText::new(msg).size(11.5).color(color)).wrap());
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
            let extra = a
                .aws_categories
                .iter()
                .filter(|c| c.enabled && c.id != "all-aws")
                .filter(|c| {
                    !matches!(
                        &c.filter,
                        AwsCostFilter::Dimension { key, values }
                            if key.eq_ignore_ascii_case("SERVICE") && !values.is_empty()
                    )
                })
                .count() as u32;
            1 + extra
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
