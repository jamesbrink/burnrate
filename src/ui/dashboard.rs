//! Main Dashboard view: balanced KPI strip, macOS segmented filter bar, and
//! clean 2-column vertical-stack quota cards.

use std::collections::HashSet;

use egui::{
    Align, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke, Ui, containers::Sides,
};

use crate::models::{
    AccountView, AppSettings, AwsApiUsageStats, LocalUsageReport, ProviderCategory, RefreshPolicy,
    SnapshotStatus, UsageSnapshot,
};

use super::{format, theme::Palette, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DashboardFilter {
    #[default]
    All,
    Attention,
    QuotaHarnesses,
    CloudAndApis,
    LocalHarnesses,
}

pub(crate) enum DashboardAction {
    RefreshAllFree,
    RefreshSingleAccount(String),
    DetectAccounts,
    OpenAddAccount,
    EditAccount(String),
    ReauthAccount(String),
    ReorderAccounts(Vec<String>),
    OpenDetail(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_dashboard(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    settings: &AppSettings,
    local_usage: Option<&LocalUsageReport>,
    aws_usage: &AwsApiUsageStats,
    busy: bool,
    fetching_accounts: &HashSet<String>,
    filter: &mut DashboardFilter,
    search: &mut String,
    focus_search: bool,
) -> Option<DashboardAction> {
    let mut action = None;

    // Header bar
    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new("Dashboard")
                        .size(23.0)
                        .strong()
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new("Live quotas, credits, and local burn across your AI stack")
                        .size(12.5)
                        .color(palette.fg_soft),
                );
            });
        },
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                if widgets::primary_button(ui, palette, "+ Add Account").clicked() {
                    action = Some(DashboardAction::OpenAddAccount);
                }
                if widgets::subtle_button(ui, palette, "Detect Local", !busy)
                    .on_hover_text("Scan standard macOS/Linux paths for installed coding harnesses")
                    .clicked()
                {
                    action = Some(DashboardAction::DetectAccounts);
                }
                let refresh_txt = if busy { "Refreshing…" } else { "Refresh" };
                if widgets::subtle_button(ui, palette, refresh_txt, !busy)
                    .on_hover_text(
                        "Refresh non-billable providers (AWS stays safe under its policy)",
                    )
                    .clicked()
                {
                    action = Some(DashboardAction::RefreshAllFree);
                }
            });
        },
    );

    ui.add_space(14.0);

    // KPI Summary Strip (unified health verdict matching Tray & HUD + conditional 4th card)
    let errors = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Error)
        .count();
    let exhausted = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Exhausted)
        .count();
    let warnings = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Warning)
        .count();
    let stale = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Stale)
        .count();
    let pending = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::ManualPending)
        .count();
    let enabled_accounts = accounts.iter().filter(|a| a.enabled).count();

    let (health_val, health_sub, health_col) = if errors > 0 {
        (
            format!(
                "{errors} Refresh Error{}",
                if errors == 1 { "" } else { "s" }
            ),
            format!(
                "{exhausted} critical · {warnings} low · {} active",
                snapshots.len()
            ),
            palette.crit,
        )
    } else if exhausted > 0 {
        (
            format!("{exhausted} Critical"),
            format!(
                "{warnings} low · {stale} stale · {} active",
                snapshots.len()
            ),
            palette.crit,
        )
    } else if warnings > 0 {
        (
            format!("{warnings} Low Quota"),
            format!("{} active accounts", snapshots.len()),
            palette.warn,
        )
    } else if stale > 0 {
        (
            format!("{stale} Stale"),
            format!("Cached data · {} active", snapshots.len()),
            palette.warn,
        )
    } else if snapshots.is_empty() && enabled_accounts > 0 {
        (
            if busy { "Checking…" } else { "Pending" }.to_string(),
            format!(
                "Fetching {enabled_accounts} enabled account{}",
                if enabled_accounts == 1 { "" } else { "s" }
            ),
            palette.info,
        )
    } else if accounts.is_empty() {
        (
            "No Accounts".to_string(),
            "Click Detect Local or + Add Account".to_string(),
            palette.fg_soft,
        )
    } else if enabled_accounts == 0 {
        (
            "All Disabled".to_string(),
            format!("{} disabled in Accounts", accounts.len()),
            palette.fg_soft,
        )
    } else if pending == snapshots.len() {
        (
            "Not Fetched".to_string(),
            format!(
                "{pending} manual account{} awaiting fetch",
                if pending == 1 { "" } else { "s" }
            ),
            palette.info,
        )
    } else {
        (
            "All Healthy".to_string(),
            format!("{} active accounts", snapshots.len()),
            palette.ok,
        )
    };

    let active_local = if settings.local_insights {
        local_usage.filter(|r| r.available)
    } else {
        None
    };

    let (today_val, today_sub) = if !settings.local_insights {
        (
            "Off".to_string(),
            "Enable in Insights / Settings".to_string(),
        )
    } else if let Some(r) = active_local {
        (
            format::format_usd(r.total_today_cost_usd),
            format!(
                "API-equiv · {} session{} today",
                r.total_today_sessions,
                if r.total_today_sessions == 1 { "" } else { "s" }
            ),
        )
    } else {
        ("—".to_string(), "Indexing local sessions…".to_string())
    };

    let (mtd_val, mtd_sub) = if !settings.local_insights {
        ("Off".to_string(), "Local Insights paused".to_string())
    } else if let Some(r) = active_local {
        (
            format::format_usd(r.total_month_cost_usd),
            r.total_projected_month_cost_usd
                .map(|p| format!("API-equiv · ~{}/mo proj", format::format_usd(p)))
                .unwrap_or_else(|| "API-equiv · local agents".to_string()),
        )
    } else {
        ("—".to_string(), "Local session index".to_string())
    };

    let has_aws_account = accounts
        .iter()
        .any(|a| a.provider == crate::models::ProviderKind::Aws);
    let (fourth_title, fourth_val, fourth_sub, fourth_col) = if has_aws_account {
        let cap_str = if aws_usage.monthly_cap > 0 {
            format!("{}/{}", aws_usage.requests_used, aws_usage.monthly_cap)
        } else {
            format!("{} req", aws_usage.requests_used)
        };
        let half_cap = aws_usage.monthly_cap > 0
            && aws_usage.requests_used.saturating_mul(2) >= aws_usage.monthly_cap;
        let col = if aws_usage.cap_reached() {
            palette.crit
        } else if half_cap {
            palette.warn
        } else {
            palette.ok
        };
        let sub = format!(
            "{} est. in {}",
            format::format_usd(aws_usage.estimated_cost_usd()),
            aws_usage.month_key
        );
        ("AWS CE API Calls", cap_str, sub, col)
    } else if !settings.local_insights {
        (
            "Local Burn 7d",
            "Off".to_string(),
            "Local Insights paused".to_string(),
            palette.fg_soft,
        )
    } else if let Some(r) = active_local {
        (
            "Local Burn 7d",
            format::format_usd(r.total_week_cost_usd),
            "API-equiv · rolling 7 days".to_string(),
            palette.info,
        )
    } else {
        (
            "Local Burn 7d",
            "—".to_string(),
            "Indexing local sessions…".to_string(),
            palette.fg_soft,
        )
    };

    if ui.available_width() >= 680.0 {
        ui.columns(4, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Quota Health",
                &health_val,
                &health_sub,
                health_col,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                "Local Burn Today",
                &today_val,
                &today_sub,
                palette.ember,
            );
            widgets::kpi_card(
                &mut cols[2],
                palette,
                "Local Burn MTD",
                &mtd_val,
                &mtd_sub,
                palette.accent,
            );
            widgets::kpi_card(
                &mut cols[3],
                palette,
                fourth_title,
                &fourth_val,
                &fourth_sub,
                fourth_col,
            );
        });
    } else {
        ui.columns(2, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Quota Health",
                &health_val,
                &health_sub,
                health_col,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                "Local Burn Today",
                &today_val,
                &today_sub,
                palette.ember,
            );
        });
        ui.add_space(8.0);
        ui.columns(2, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Local Burn MTD",
                &mtd_val,
                &mtd_sub,
                palette.accent,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                fourth_title,
                &fourth_val,
                &fourth_sub,
                fourth_col,
            );
        });
    }

    ui.add_space(14.0);

    // Segmented filter control with counts + clean search field with clear button (⌘F)
    let attention_n = snapshots
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                SnapshotStatus::Warning
                    | SnapshotStatus::Exhausted
                    | SnapshotStatus::Error
                    | SnapshotStatus::Stale
            )
        })
        .count();
    let subs_n = snapshots
        .iter()
        .filter(|s| s.provider.category() == ProviderCategory::QuotaHarness)
        .count();
    let cloud_n = snapshots
        .iter()
        .filter(|s| s.provider.category() == ProviderCategory::CloudAndApi)
        .count();
    let local_n = snapshots
        .iter()
        .filter(|s| s.provider.category() == ProviderCategory::LocalHarness)
        .count();

    let lbl_all = format!("All ({})", snapshots.len());
    let lbl_attn = if attention_n > 0 {
        format!("Attention ({attention_n})")
    } else {
        "Attention".to_string()
    };
    let lbl_subs = format!("Subscriptions ({subs_n})");
    let lbl_cloud = format!("Cloud & APIs ({cloud_n})");
    let lbl_local = format!("Local ({local_n})");

    let filter_options = [
        (DashboardFilter::All, lbl_all.as_str()),
        (DashboardFilter::Attention, lbl_attn.as_str()),
        (DashboardFilter::QuotaHarnesses, lbl_subs.as_str()),
        (DashboardFilter::CloudAndApis, lbl_cloud.as_str()),
        (DashboardFilter::LocalHarnesses, lbl_local.as_str()),
    ];
    let search_id = egui::Id::unique("burnrate_dashboard_search_input");
    let render_search = |ui: &mut Ui, search: &mut String, width: f32| {
        Frame::NONE
            .fill(palette.bg_card)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let clear_w = if search.is_empty() { 0.0 } else { 20.0 };
                    let search_hint = if cfg!(target_os = "macos") {
                        "Search (⌘F)…"
                    } else {
                        "Search (Ctrl+F)…"
                    };
                    let resp = ui.add(
                        egui::TextEdit::singleline(search)
                            .id(search_id)
                            .frame(Frame::NONE)
                            .hint_text(search_hint)
                            .desired_width((width - clear_w).max(80.0)),
                    );
                    if focus_search {
                        resp.request_focus();
                    }
                    if resp.has_focus()
                        && !search.is_empty()
                        && ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        search.clear();
                    }
                    if !search.is_empty()
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").size(12.0).color(palette.fg_soft),
                                )
                                .fill(egui::Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                            )
                            .on_hover_text("Clear search")
                            .clicked()
                    {
                        search.clear();
                    }
                });
            });
    };
    if ui.available_width() >= 660.0 {
        Sides::new().shrink_left().show(
            ui,
            |ui| {
                widgets::segmented_control(ui, palette, filter, &filter_options, false);
            },
            |ui| {
                render_search(ui, search, 170.0);
            },
        );
    } else {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            widgets::segmented_control(ui, palette, filter, &filter_options, true);
            render_search(ui, search, (ui.available_width() - 20.0).max(120.0));
        });
    }

    ui.add_space(12.0);

    let query = search.trim().to_ascii_lowercase();
    let filtered: Vec<&UsageSnapshot> = snapshots
        .iter()
        .filter(|s| match *filter {
            DashboardFilter::All => true,
            DashboardFilter::Attention => matches!(
                s.status,
                SnapshotStatus::Warning
                    | SnapshotStatus::Exhausted
                    | SnapshotStatus::Error
                    | SnapshotStatus::Stale
            ),
            DashboardFilter::QuotaHarnesses => {
                s.provider.category() == ProviderCategory::QuotaHarness
            }
            DashboardFilter::CloudAndApis => s.provider.category() == ProviderCategory::CloudAndApi,
            DashboardFilter::LocalHarnesses => {
                s.provider.category() == ProviderCategory::LocalHarness
            }
        })
        .filter(|s| {
            query.is_empty()
                || s.label.to_ascii_lowercase().contains(&query)
                || s.provider
                    .display_name()
                    .to_ascii_lowercase()
                    .contains(&query)
                || s.email
                    .as_deref()
                    .is_some_and(|e| e.to_ascii_lowercase().contains(&query))
        })
        .collect();

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if accounts.is_empty() && snapshots.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(22.0);
                    ui.label(
                        RichText::new("Welcome to Burnrate")
                            .size(18.0)
                            .strong()
                            .color(palette.fg),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Auto-discover Claude Code, Codex, Antigravity, Copilot, Nous, Gemini CLI, Pi, OMP, OpenCode, and more — or add API keys & AWS profiles.",
                        )
                        .color(palette.fg_soft),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, palette, "Auto-Detect Local Harnesses")
                            .clicked()
                        {
                            action = Some(DashboardAction::DetectAccounts);
                        }
                        if widgets::subtle_button(ui, palette, "+ Add Account Manually", true)
                            .clicked()
                        {
                            action = Some(DashboardAction::OpenAddAccount);
                        }
                    });
                    ui.add_space(22.0);
                });
            });
            return;
        }

        if filtered.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if snapshots.is_empty() && enabled_accounts > 0 {
                    ui.horizontal(|ui| {
                        widgets::throttled_spinner(ui);
                        ui.label(
                            RichText::new(format!(
                                "Found {enabled_accounts} enabled account{} — fetching live usage…",
                                if enabled_accounts == 1 { "" } else { "s" }
                            ))
                            .color(palette.fg_soft),
                        );
                    });
                } else if snapshots.is_empty() && !accounts.is_empty() {
                    ui.label(
                        RichText::new(
                            "All configured accounts are currently disabled. Enable one in Accounts to monitor it here.",
                        )
                        .color(palette.fg_soft),
                    );
                } else {
                    ui.label(
                        RichText::new("No accounts match the active filter or search query.")
                            .color(palette.fg_soft),
                    );
                }
            });
            return;
        }

        let can_reorder = *filter == DashboardFilter::All && query.is_empty();
        let drag_state_id = egui::Id::unique("burnrate_dashboard_drag_id");
        let mut dragging_id: Option<String> = if can_reorder {
            ui.ctx().data(|d| d.get_temp::<String>(drag_state_id))
        } else {
            None
        };
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            dragging_id = None;
        }
        if dragging_id
            .as_deref()
            .is_some_and(|id| !filtered.iter().any(|s| s.account_id == id))
        {
            dragging_id = None;
        }

        let mut card_slots: Vec<(String, egui::Rect)> = Vec::with_capacity(filtered.len());
        let mut started_drag_id: Option<String> = None;

        let avail = ui.available_width();
        let cols = if avail >= 740.0 { 2 } else { 1 };
        let col_gap = 12.0;

        if cols == 2 {
            // Deterministic row-major 2-column grid (left-to-right pairs) so dragging a
            // card to a new slot preserves predictable positions without teleporting neighbors!
            let card_width = ((avail - col_gap) * 0.5).floor();
            ui.spacing_mut().item_spacing.y = 12.0;
            for pair in filtered.chunks(2) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = col_gap;
                    for snap in pair {
                        ui.allocate_ui_with_layout(
                            egui::vec2(card_width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                let account_meta =
                                    accounts.iter().find(|a| a.id == snap.account_id);
                                let is_fetching = fetching_accounts.contains(&snap.account_id);
                                let is_dragging =
                                    dragging_id.as_deref() == Some(snap.account_id.as_str());
                                let (card_rect, drag_started, card_action) = render_dashboard_card(
                                    ui,
                                    palette,
                                    snap,
                                    account_meta,
                                    settings,
                                    is_fetching,
                                    is_dragging,
                                    can_reorder,
                                );
                                card_slots.push((snap.account_id.clone(), card_rect));
                                if drag_started {
                                    started_drag_id = Some(snap.account_id.clone());
                                }
                                if let Some(a) = card_action {
                                    action = Some(a);
                                }
                            },
                        );
                    }
                });
            }
        } else {
            ui.spacing_mut().item_spacing.y = 12.0;
            for snap in filtered {
                let account_meta = accounts.iter().find(|a| a.id == snap.account_id);
                let is_fetching = fetching_accounts.contains(&snap.account_id);
                let is_dragging = dragging_id.as_deref() == Some(snap.account_id.as_str());
                let (card_rect, drag_started, card_action) = render_dashboard_card(
                    ui,
                    palette,
                    snap,
                    account_meta,
                    settings,
                    is_fetching,
                    is_dragging,
                    can_reorder,
                );
                card_slots.push((snap.account_id.clone(), card_rect));
                if drag_started {
                    started_drag_id = Some(snap.account_id.clone());
                }
                if let Some(a) = card_action {
                    action = Some(a);
                }
            }
        }

        if let Some(new_drag) = started_drag_id {
            dragging_id = Some(new_drag);
        }

        if let Some(from_id) = dragging_id.clone() {
            let pointer_pos = ui.input(|i| i.pointer.interact_pos());
            let pointer_down = ui.input(|i| i.pointer.primary_down());

            let target = pointer_pos.and_then(|pos| find_card_drop_target(&card_slots, &from_id, pos));

            if pointer_down {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some((_target_id, target_rect, insert_after)) = target {
                    let y = if insert_after {
                        target_rect.bottom() + 6.0
                    } else {
                        target_rect.top() - 6.0
                    };
                    let left = target_rect.left() + 8.0;
                    let right = target_rect.right() - 8.0;
                    let painter = ui.painter();
                    painter.line_segment(
                        [egui::Pos2::new(left, y), egui::Pos2::new(right, y)],
                        Stroke::new(2.5, palette.accent),
                    );
                    painter.circle_filled(egui::Pos2::new(left, y), 4.0, palette.accent);
                    painter.circle_filled(egui::Pos2::new(right, y), 4.0, palette.accent);
                }
            } else {
                if let Some((target_id, _rect, insert_after)) = target {
                    let all_ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
                    if let Some(reordered) =
                        reorder_relative_to_target(&all_ids, &from_id, &target_id, insert_after)
                    {
                        action = Some(DashboardAction::ReorderAccounts(reordered));
                    }
                }
                dragging_id = None;
            }
        }

        ui.ctx().data_mut(|d| {
            if let Some(id) = dragging_id {
                d.insert_temp(drag_state_id, id);
            } else {
                d.remove::<String>(drag_state_id);
            }
        });
    });

    action
}

fn find_card_drop_target(
    slots: &[(String, egui::Rect)],
    from_id: &str,
    pointer: egui::Pos2,
) -> Option<(String, egui::Rect, bool)> {
    // Prefer the card directly under the pointer (with slight vertical padding for the gap).
    for (id, rect) in slots {
        let expanded = rect.expand2(egui::vec2(6.0, 7.0));
        if expanded.contains(pointer) {
            if id == from_id {
                return None;
            }
            return Some((id.clone(), *rect, pointer.y >= rect.center().y));
        }
    }
    // Otherwise pick the closest card in the same horizontal column.
    let mut best: Option<(&str, egui::Rect, f32)> = None;
    for (id, rect) in slots {
        if pointer.x >= rect.left() - 12.0 && pointer.x <= rect.right() + 12.0 {
            let dy = (pointer.y - rect.center().y).abs();
            if best.is_none_or(|(_, _, d)| dy < d) {
                best = Some((id.as_str(), *rect, dy));
            }
        }
    }
    let (id, rect, _) = best?;
    if id == from_id {
        return None;
    }
    Some((id.to_string(), rect, pointer.y >= rect.center().y))
}

fn reorder_relative_to_target(
    ids: &[String],
    from_id: &str,
    target_id: &str,
    insert_after: bool,
) -> Option<Vec<String>> {
    if from_id == target_id {
        return None;
    }
    let from_idx = ids.iter().position(|id| id == from_id)?;
    let mut next = ids.to_vec();
    let item = next.remove(from_idx);
    let target_idx = next.iter().position(|id| id == target_id)?;
    let insert_at = if insert_after {
        target_idx + 1
    } else {
        target_idx
    };
    next.insert(insert_at, item);
    if next == ids { None } else { Some(next) }
}

#[allow(clippy::too_many_arguments)]
fn render_dashboard_card(
    ui: &mut Ui,
    palette: Palette,
    snapshot: &UsageSnapshot,
    account: Option<&AccountView>,
    settings: &AppSettings,
    is_fetching: bool,
    is_dragging: bool,
    can_reorder: bool,
) -> (egui::Rect, bool, Option<DashboardAction>) {
    let mut action = None;
    let mut drag_started = false;

    let card_hover_id =
        ui.make_persistent_id(("dashboard_card_hover", snapshot.account_id.as_str()));
    let was_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(card_hover_id).unwrap_or(false));

    let mut frame = widgets::card_frame(palette);
    if is_dragging {
        frame = frame
            .fill(palette.bg_card_hover)
            .stroke(Stroke::new(1.5, palette.accent));
    } else if was_hovered {
        frame = frame
            .fill(palette.bg_card_hover)
            .stroke(Stroke::new(1.0, palette.border_strong));
    }

    let card_resp = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 10.0;

            // 1. Header row (grip + identity on left, status pill on right — never overlaps!)
            let mut grip_rect = egui::Rect::NOTHING;
            let header_resp = ui.scope(|ui| {
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if can_reorder {
                                let grip_resp = widgets::drag_grip_handle(
                                    ui,
                                    palette,
                                    is_dragging,
                                    ("dashboard_drag_grip", snapshot.account_id.as_str()),
                                );
                                grip_rect = grip_resp.rect;
                                if grip_resp.drag_started() {
                                    drag_started = true;
                                }
                            }
                            let ident_resp = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                widgets::provider_badge(ui, snapshot.provider, false);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.5;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let badge_reserve =
                                            snapshot.subscription.as_ref().map_or(0.0, |sub| {
                                                ui.painter()
                                                    .layout_no_wrap(
                                                        sub.plan_label.clone(),
                                                        egui::FontId::proportional(10.5),
                                                        palette.accent,
                                                    )
                                                    .size()
                                                    .x
                                                    + 18.0
                                            });
                                        let label_max_w =
                                            (ui.available_width() - badge_reserve).max(40.0);
                                        ui.scope(|ui| {
                                            ui.set_max_width(label_max_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&snapshot.label)
                                                        .size(14.5)
                                                        .strong()
                                                        .color(palette.fg),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        if let Some(sub) = &snapshot.subscription {
                                            Frame::NONE
                                                .fill(palette.accent_soft)
                                                .corner_radius(CornerRadius::same(5))
                                                .inner_margin(Margin::symmetric(5, 1))
                                                .show(ui, |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&sub.plan_label)
                                                                .size(10.5)
                                                                .strong()
                                                                .color(palette.accent),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                        }
                                    });
                                    let subtitle = match &snapshot.email {
                                        Some(email) => {
                                            format!(
                                                "{} · {email}",
                                                snapshot.provider.display_name()
                                            )
                                        }
                                        None => snapshot.provider.display_name().to_string(),
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(subtitle)
                                                .size(11.5)
                                                .color(palette.fg_soft),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                            if ui
                                .interact(
                                    ident_resp.response.rect,
                                    ui.make_persistent_id((
                                        "dashboard_card_header_click",
                                        snapshot.account_id.as_str(),
                                    )),
                                    egui::Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Click to view usage details & insights")
                                .clicked()
                                && !is_dragging
                            {
                                action =
                                    Some(DashboardAction::OpenDetail(snapshot.account_id.clone()));
                            }
                        });
                    },
                    |ui| {
                        widgets::status_pill(ui, palette, snapshot.status, false);
                    },
                );
            });

            // 2. Quota buckets (clean vertical stack) or concise status/error callout
            // Clicking anywhere on the body opens the Account Detail & Insights page.
            let body_resp = ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let buckets = format::display_buckets(snapshot);
                if buckets.is_empty() {
                    let raw_msg = snapshot
                        .message
                        .as_deref()
                        .unwrap_or("No quota metrics available.");
                    let display_msg = if snapshot.status == SnapshotStatus::Error {
                        format::concise_error_message(raw_msg)
                    } else {
                        raw_msg.to_string()
                    };
                    let (fg, bg) = match snapshot.status {
                        SnapshotStatus::Error => (palette.crit, palette.crit_bg),
                        SnapshotStatus::ManualPending => (palette.info, palette.info_bg),
                        _ => (palette.fg_soft, palette.bg_elevated),
                    };
                    let resp = Frame::NONE
                        .fill(bg)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(RichText::new(&display_msg).size(12.0).color(fg))
                                    .wrap(),
                            );
                        })
                        .response;
                    if snapshot.status == SnapshotStatus::Error && display_msg != raw_msg {
                        resp.on_hover_text(format!("{raw_msg}\n\nClick card for full details."));
                    }
                } else {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 9.0;
                        for bucket in buckets {
                            widgets::quota_bucket_row(ui, palette, bucket, false);
                        }
                    });
                    if let Some(msg) = &snapshot.message {
                        let is_stale_or_err = matches!(
                            snapshot.status,
                            SnapshotStatus::Error | SnapshotStatus::Stale
                        );
                        let display = if is_stale_or_err {
                            format::concise_error_message(msg)
                        } else {
                            msg.clone()
                        };
                        let color = match snapshot.status {
                            SnapshotStatus::Error => palette.crit,
                            SnapshotStatus::Stale => palette.warn,
                            _ => palette.fg_soft,
                        };
                        let resp = ui.add(
                            egui::Label::new(RichText::new(&display).size(11.5).color(color))
                                .wrap(),
                        );
                        if is_stale_or_err && display != *msg {
                            resp.on_hover_text(format!("{msg}\n\nClick card for full details."));
                        }
                    }
                }
            });
            // Open Account Detail when clicking anywhere in the card header or body
            // (excluding drag grip) without swallowing child hover tooltips!
            let clickable_rect = header_resp.response.rect.union(body_resp.response.rect);
            if !is_dragging
                && !drag_started
                && ui.rect_contains_pointer(clickable_rect)
                && !ui.rect_contains_pointer(grip_rect)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if ui.input(|i| i.pointer.primary_clicked()) && action.is_none() {
                    action = Some(DashboardAction::OpenDetail(snapshot.account_id.clone()));
                }
            }

            // Subtle divider line
            ui.add_space(1.0);
            let (sep_rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(sep_rect, CornerRadius::ZERO, palette.border_subtle);

            // 3. Footer row (freshness left, clean Fetch & Edit buttons right)
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let freshness = if snapshot.status == SnapshotStatus::ManualPending {
                            "Not fetched yet".to_string()
                        } else {
                            format!("Updated {}", format::format_ago(snapshot.fetched_at))
                        };
                        ui.label(RichText::new(freshness).size(11.0).color(palette.fg_faint));
                        if let Some(acc) = account
                            && snapshot.provider.is_billable()
                        {
                            let policy_text = if acc.refresh_policy == RefreshPolicy::Inherit {
                                format!("Default ({})", settings.aws_default_policy.label())
                            } else {
                                acc.refresh_policy.label()
                            };
                            ui.label(
                                RichText::new(format!("· {policy_text}"))
                                    .size(11.0)
                                    .color(palette.warn),
                            );
                        }
                    });
                },
                |ui| {
                    // Sides lays out right slot right-to-left, so add rightmost button first
                    // to render visually left-to-right as: [Re-auth] [Fetch] [Edit].
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        let edit_btn = egui::Button::new(
                            RichText::new("Edit").size(11.5).color(palette.fg_soft),
                        )
                        .fill(egui::Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, palette.border_subtle))
                        .corner_radius(CornerRadius::same(6));
                        if ui.add(edit_btn).clicked() {
                            action =
                                Some(DashboardAction::EditAccount(snapshot.account_id.clone()));
                        }

                        let fetch_label = if is_fetching {
                            "Fetching…"
                        } else if snapshot.provider.is_billable() {
                            "Fetch AWS ($0.01+)"
                        } else {
                            "Fetch"
                        };
                        let fetch_btn =
                            egui::Button::new(RichText::new(fetch_label).size(11.5).color(
                                if snapshot.provider.is_billable() {
                                    palette.warn
                                } else {
                                    palette.fg
                                },
                            ))
                            .fill(palette.bg_elevated)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(6));
                        if ui.add_enabled(!is_fetching, fetch_btn).clicked() {
                            action = Some(DashboardAction::RefreshSingleAccount(
                                snapshot.account_id.clone(),
                            ));
                        }

                        let show_reauth = snapshot.status == SnapshotStatus::Error
                            && account.is_some_and(AccountView::can_reauth);
                        if show_reauth
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Re-auth")
                                            .size(11.5)
                                            .strong()
                                            .color(palette.accent_fg),
                                    )
                                    .fill(palette.accent_btn)
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .on_hover_text("Sign in again in place via the provider CLI")
                                .clicked()
                        {
                            action =
                                Some(DashboardAction::ReauthAccount(snapshot.account_id.clone()));
                        }
                    });
                },
            );
        });
    });

    let hovered_now = ui.rect_contains_pointer(card_resp.response.rect);
    ui.ctx()
        .data_mut(|d| d.insert_temp(card_hover_id, hovered_now));
    (card_resp.response.rect, drag_started, action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_reorder_moves_card_before_and_after_target_preserving_other_accounts() {
        let ids: Vec<String> = ["a", "b", "disabled", "c", "d"]
            .into_iter()
            .map(String::from)
            .collect();

        // Move "d" before "b" -> ["a", "d", "b", "disabled", "c"]
        assert_eq!(
            reorder_relative_to_target(&ids, "d", "b", false).unwrap(),
            vec!["a", "d", "b", "disabled", "c"]
        );

        // Move "a" after "c" -> ["b", "disabled", "c", "a", "d"]
        assert_eq!(
            reorder_relative_to_target(&ids, "a", "c", true).unwrap(),
            vec!["b", "disabled", "c", "a", "d"]
        );

        // Moving onto self or to same effective slot is a no-op
        assert_eq!(reorder_relative_to_target(&ids, "b", "b", false), None);
        assert_eq!(reorder_relative_to_target(&ids, "a", "b", false), None);
    }
}
