//! Compact menu-bar HUD popover rendered inside its own borderless egui viewport.

use std::collections::{HashMap, HashSet};

use egui::{
    CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui, Vec2, containers::Sides,
};

use crate::models::{
    AccountView, LocalUsageReport, ProviderKind, ProviderLocalUsage, SnapshotStatus, UpdateInfo,
    UsageSnapshot,
};

use super::{
    format,
    theme::{Palette, provider_accent},
    widgets,
};

pub(crate) enum HudAction {
    RefreshAllFree,
    RefreshSingleAccount(String),
    OpenDashboard,
    OpenSettings,
    CloseHud,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_hud(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    local_usage: Option<&LocalUsageReport>,
    update_available: Option<&UpdateInfo>,
    busy: bool,
    fetching_accounts: &HashSet<String>,
    expanded_id: &mut Option<String>,
) -> Option<HudAction> {
    let mut action: Option<HudAction> = None;

    Frame::NONE
        .fill(palette.bg_root)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            // Header
            let (left_action, right_action) = Sides::new().shrink_left().show(
                ui,
                |ui| {
                    let mut left = None;
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Burnrate")
                                    .size(16.0)
                                    .strong()
                                    .color(palette.fg),
                            );
                            if let Some(upd) = update_available
                                && ui
                                    .small_button(
                                        RichText::new(format!("v{}", upd.version))
                                            .size(10.5)
                                            .color(palette.ember),
                                    )
                                    .on_hover_text("Update available — open Settings")
                                    .clicked()
                            {
                                left = Some(HudAction::OpenSettings);
                            }
                        });
                        let summary = hud_summary_line(snapshots);
                        let updated = newest_fetched_at(snapshots)
                            .map(|ts| format!(" · {}", format::format_ago(ts)))
                            .unwrap_or_default();
                        ui.label(
                            RichText::new(format!("{summary}{updated}"))
                                .size(11.0)
                                .color(palette.fg_soft),
                        );
                    });
                    left
                },
                |ui| {
                    let mut right = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let refresh_label = if busy { "…" } else { "Refresh" };
                        if widgets::subtle_button(ui, palette, refresh_label, !busy)
                            .on_hover_text("Refresh non-billable providers (AWS stays safe)")
                            .clicked()
                        {
                            right = Some(HudAction::RefreshAllFree);
                        }
                        if widgets::subtle_button(ui, palette, "Open", true)
                            .on_hover_text("Open full Dashboard & Settings")
                            .clicked()
                        {
                            right = Some(HudAction::OpenDashboard);
                        }
                        if widgets::subtle_button(ui, palette, "×", true)
                            .on_hover_text("Close HUD (Esc)")
                            .clicked()
                        {
                            right = Some(HudAction::CloseHud);
                        }
                    });
                    right
                },
            );
            if let Some(a) = right_action.or(left_action) {
                action = Some(a);
            }

            ui.add_space(8.0);
            let (sep_rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(sep_rect, CornerRadius::ZERO, palette.border_subtle);
            ui.add_space(8.0);

            let mut first_card: HashMap<ProviderKind, &str> = HashMap::new();
            let mut provider_counts: HashMap<ProviderKind, usize> = HashMap::new();
            for snap in snapshots {
                first_card
                    .entry(snap.provider)
                    .or_insert(snap.account_id.as_str());
                *provider_counts.entry(snap.provider).or_default() += 1;
            }

            let disabled_count = accounts.iter().filter(|a| !a.enabled).count();

            ScrollArea::vertical()
                .max_height(455.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if snapshots.is_empty() {
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical_centered(|ui| {
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new("No active accounts yet.").color(palette.fg_soft),
                                );
                                ui.add_space(8.0);
                                if widgets::primary_button(ui, palette, "Open Dashboard").clicked()
                                {
                                    action = Some(HudAction::OpenDashboard);
                                }
                                ui.add_space(10.0);
                            });
                        });
                        return;
                    }

                    ui.spacing_mut().item_spacing.y = 8.0;
                    for snap in snapshots {
                        let is_first = first_card
                            .get(&snap.provider)
                            .is_some_and(|id| *id == snap.account_id);
                        let local = if is_first {
                            local_usage.filter(|r| r.available).and_then(|r| {
                                r.providers.iter().find(|p| p.provider == snap.provider)
                            })
                        } else {
                            None
                        };
                        let multi_account =
                            provider_counts.get(&snap.provider).copied().unwrap_or(0) > 1;
                        let is_fetching = fetching_accounts.contains(&snap.account_id);

                        if let Some(card_action) = render_hud_card(
                            ui,
                            palette,
                            snap,
                            local,
                            multi_account,
                            is_fetching,
                            expanded_id,
                        ) {
                            action = Some(card_action);
                        }
                    }

                    if disabled_count > 0 {
                        ui.add_space(4.0);
                        Sides::new().shrink_left().show(
                            ui,
                            |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{disabled_count} account{} disabled",
                                        if disabled_count == 1 { "" } else { "s" }
                                    ))
                                    .size(11.0)
                                    .color(palette.fg_faint),
                                );
                            },
                            |ui| {
                                if widgets::subtle_button(ui, palette, "Manage", true).clicked() {
                                    action = Some(HudAction::OpenDashboard);
                                }
                            },
                        );
                    }
                });
        });

    action
}

fn render_hud_card(
    ui: &mut Ui,
    palette: Palette,
    snapshot: &UsageSnapshot,
    local: Option<&ProviderLocalUsage>,
    multi_account: bool,
    is_fetching: bool,
    expanded_id: &mut Option<String>,
) -> Option<HudAction> {
    let mut action = None;
    let is_expanded = expanded_id.as_deref() == Some(snapshot.account_id.as_str());

    widgets::compact_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;

            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        widgets::provider_badge(ui, snapshot.provider, true);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let plan_reserve =
                                    snapshot.subscription.as_ref().map_or(0.0, |sub| {
                                        ui.painter()
                                            .layout_no_wrap(
                                                sub.plan_label.clone(),
                                                egui::FontId::proportional(10.5),
                                                palette.accent,
                                            )
                                            .size()
                                            .x
                                            + 8.0
                                    });
                                let label_max_w = (ui.available_width() - plan_reserve).max(36.0);
                                ui.scope(|ui| {
                                    ui.set_max_width(label_max_w);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&snapshot.label)
                                                .size(13.0)
                                                .strong()
                                                .color(palette.fg),
                                        )
                                        .truncate(),
                                    );
                                });
                                if let Some(sub) = &snapshot.subscription {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&sub.plan_label)
                                                .size(10.5)
                                                .color(palette.accent),
                                        )
                                        .truncate(),
                                    );
                                }
                            });
                            if let Some(email) = &snapshot.email {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(email).size(10.5).color(palette.fg_faint),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    });
                },
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        widgets::status_pill(ui, palette, snapshot.status, true);
                        if snapshot.provider.is_billable()
                            || snapshot.status == SnapshotStatus::ManualPending
                        {
                            let btn_label = if is_fetching { "…" } else { "Fetch" };
                            if widgets::subtle_button(ui, palette, btn_label, !is_fetching)
                                .clicked()
                            {
                                action = Some(HudAction::RefreshSingleAccount(
                                    snapshot.account_id.clone(),
                                ));
                            }
                        }
                        let chev = if is_expanded { "▾" } else { "▸" };
                        if ui.small_button(chev).clicked() {
                            if is_expanded {
                                *expanded_id = None;
                            } else {
                                *expanded_id = Some(snapshot.account_id.clone());
                            }
                        }
                    });
                },
            );

            let buckets = format::display_buckets(snapshot);
            if !buckets.is_empty() {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    for bucket in buckets {
                        widgets::quota_bucket_row(ui, palette, bucket, true);
                    }
                });
            }

            if let Some(usage) = local {
                ui.horizontal(|ui| {
                    let accent = provider_accent(snapshot.provider);
                    widgets::sparkline(ui, palette, &usage.daily, Vec2::new(56.0, 16.0), accent);
                    ui.label(
                        RichText::new(format!(
                            "Today {} · MTD {}{}",
                            format::format_usd(usage.today_cost_usd),
                            format::format_usd(usage.month_cost_usd),
                            usage
                                .projected_month_cost_usd
                                .map(|p| format!(" · ~{}/mo", format::format_usd(p)))
                                .unwrap_or_default()
                        ))
                        .size(10.5)
                        .color(palette.fg_soft),
                    );
                });
                if multi_account {
                    ui.label(
                        RichText::new("Local sessions span all accounts on this machine")
                            .size(10.0)
                            .color(palette.fg_faint),
                    );
                }
            }

            if is_expanded {
                let (sep_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter()
                    .rect_filled(sep_rect, CornerRadius::ZERO, palette.border_subtle);
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Fetched {}",
                                format::format_ago(snapshot.fetched_at)
                            ))
                            .size(10.5)
                            .color(palette.fg_faint),
                        );
                    },
                    |ui| {
                        let btn = if is_fetching {
                            "Fetching…"
                        } else {
                            "Fetch now"
                        };
                        if widgets::subtle_button(ui, palette, btn, !is_fetching).clicked() {
                            action =
                                Some(HudAction::RefreshSingleAccount(snapshot.account_id.clone()));
                        }
                    },
                );
                if let Some(msg) = &snapshot.message {
                    Frame::NONE
                        .fill(if snapshot.status == SnapshotStatus::Error {
                            palette.crit_bg
                        } else {
                            palette.bg_elevated
                        })
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg).size(11.0).monospace().color(
                                            if snapshot.status == SnapshotStatus::Error {
                                                palette.crit
                                            } else {
                                                palette.fg_soft
                                            },
                                        ),
                                    )
                                    .wrap(),
                                );
                                if snapshot.status == SnapshotStatus::Error
                                    && ui.small_button("Copy error").clicked()
                                {
                                    ui.ctx().copy_text(msg.clone());
                                }
                            });
                        });
                }
            } else if let Some(msg) = &snapshot.message
                && matches!(
                    snapshot.status,
                    SnapshotStatus::Error | SnapshotStatus::ManualPending | SnapshotStatus::Stale
                )
            {
                let concise = if snapshot.status == SnapshotStatus::Error {
                    format::concise_error_message(msg)
                } else {
                    msg.clone()
                };
                let label_resp = ui.add(
                    egui::Label::new(RichText::new(&concise).size(11.5).color(
                        if snapshot.status == SnapshotStatus::Error {
                            palette.crit
                        } else {
                            palette.fg_soft
                        },
                    ))
                    .wrap(),
                );
                if snapshot.status == SnapshotStatus::Error && concise != *msg {
                    label_resp.on_hover_text("Click ▸ to view full error details");
                }
            }
        });
    });

    action
}

fn hud_summary_line(snapshots: &[UsageSnapshot]) -> &'static str {
    if snapshots
        .iter()
        .any(|s| matches!(s.status, SnapshotStatus::Exhausted | SnapshotStatus::Error))
    {
        "Critical usage"
    } else if snapshots
        .iter()
        .any(|s| s.status == SnapshotStatus::Warning)
    {
        "Approaching a limit"
    } else if snapshots.iter().any(|s| s.status == SnapshotStatus::Stale) {
        "Data is stale"
    } else if snapshots.is_empty() {
        "No enabled accounts"
    } else {
        "All quotas healthy"
    }
}

fn newest_fetched_at(snapshots: &[UsageSnapshot]) -> Option<chrono::DateTime<chrono::Utc>> {
    snapshots.iter().map(|s| s.fetched_at).max()
}
