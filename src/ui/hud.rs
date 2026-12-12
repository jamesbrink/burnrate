//! Compact menu-bar HUD popover rendered inside its own borderless egui viewport.

use std::collections::HashMap;

use egui::{CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui, Vec2};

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
    fetching_accounts: &std::collections::HashSet<String>,
    expanded_id: &mut Option<String>,
) -> Option<HudAction> {
    let mut action: Option<HudAction> = None;

    Frame::NONE
        .fill(palette.bg_root)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            // Header
            ui.horizontal(|ui| {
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
                            action = Some(HudAction::OpenSettings);
                        }
                    });
                    let summary = hud_summary_line(snapshots);
                    let updated = newest_fetched_at(snapshots)
                        .map(|ts| format!(" · {}", format::format_ago(ts)))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!("{summary}{updated}"))
                            .size(11.5)
                            .color(palette.fg_soft),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text("Close HUD (Esc)")
                        .clicked()
                    {
                        action = Some(HudAction::CloseHud);
                    }
                    if ui
                        .small_button("Dashboard")
                        .on_hover_text("Open full Dashboard & Settings")
                        .clicked()
                    {
                        action = Some(HudAction::OpenDashboard);
                    }
                    let refresh_label = if busy { "…" } else { "Refresh" };
                    if ui
                        .add_enabled(!busy, egui::Button::new(refresh_label).small())
                        .on_hover_text("Refresh non-billable providers (AWS stays manual/safe)")
                        .clicked()
                    {
                        action = Some(HudAction::RefreshAllFree);
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            // Compute first-card-per-provider map for provider-level local usage sparklines.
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
                .max_height(460.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if snapshots.is_empty() {
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("No active accounts yet.").color(palette.fg_soft),
                                );
                                ui.add_space(6.0);
                                if ui.button("Open Dashboard").clicked() {
                                    action = Some(HudAction::OpenDashboard);
                                }
                                ui.add_space(8.0);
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
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{disabled_count} account{} disabled",
                                    if disabled_count == 1 { "" } else { "s" }
                                ))
                                .size(11.0)
                                .color(palette.fg_faint),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Manage").clicked() {
                                        action = Some(HudAction::OpenDashboard);
                                    }
                                },
                            );
                        });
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
        // Card header row
        ui.horizontal(|ui| {
            widgets::provider_badge(ui, snapshot.provider, true);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&snapshot.label)
                            .size(13.0)
                            .strong()
                            .color(palette.fg),
                    );
                    if let Some(sub) = &snapshot.subscription {
                        ui.label(
                            RichText::new(format!("· {}", sub.plan_label))
                                .size(11.0)
                                .color(palette.fg_soft),
                        );
                    }
                });
                if let Some(email) = &snapshot.email {
                    ui.label(RichText::new(email).size(11.0).color(palette.fg_faint));
                }
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let chev = if is_expanded { "▾" } else { "▸" };
                if ui.small_button(chev).clicked() {
                    if is_expanded {
                        *expanded_id = None;
                    } else {
                        *expanded_id = Some(snapshot.account_id.clone());
                    }
                }
                if snapshot.provider.is_billable()
                    || snapshot.status == SnapshotStatus::ManualPending
                {
                    let btn_label = if is_fetching { "…" } else { "Fetch" };
                    let tip = if snapshot.provider.is_billable() {
                        "Explicitly fetch AWS Cost Explorer (~$0.01/request)"
                    } else {
                        "Fetch this account now"
                    };
                    if ui
                        .add_enabled(!is_fetching, egui::Button::new(btn_label).small())
                        .on_hover_text(tip)
                        .clicked()
                    {
                        action = Some(HudAction::RefreshSingleAccount(snapshot.account_id.clone()));
                    }
                }
                widgets::status_pill(ui, palette, snapshot.status, true);
            });
        });

        let buckets = format::display_buckets(snapshot);
        if !buckets.is_empty() {
            ui.add_space(5.0);
            for bucket in buckets {
                widgets::quota_bucket_row(ui, palette, bucket, true);
                ui.add_space(2.0);
            }
        }

        if let Some(usage) = local {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let accent = provider_accent(snapshot.provider);
                widgets::sparkline(ui, palette, &usage.daily, Vec2::new(62.0, 18.0), accent);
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
                    .size(11.0)
                    .color(palette.fg_soft),
                );
            });
            if multi_account {
                ui.label(
                    RichText::new("Local session history spans all accounts on this machine")
                        .size(10.0)
                        .color(palette.fg_faint),
                );
            }
        }

        if is_expanded {
            ui.add_space(5.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Fetched {}",
                        format::format_ago(snapshot.fetched_at)
                    ))
                    .size(11.0)
                    .color(palette.fg_faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = if is_fetching {
                        "Fetching…"
                    } else {
                        "Fetch now"
                    };
                    if ui
                        .add_enabled(!is_fetching, egui::Button::new(btn).small())
                        .clicked()
                    {
                        action = Some(HudAction::RefreshSingleAccount(snapshot.account_id.clone()));
                    }
                });
            });
            if let Some(msg) = &snapshot.message {
                ui.label(RichText::new(msg).size(11.5).color(palette.fg_soft));
            }
        } else if let Some(msg) = &snapshot.message
            && matches!(
                snapshot.status,
                SnapshotStatus::Error | SnapshotStatus::ManualPending | SnapshotStatus::Stale
            )
        {
            ui.add_space(3.0);
            ui.label(RichText::new(msg).size(11.0).color(palette.fg_soft));
        }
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
