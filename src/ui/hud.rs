//! Ultra-compact, scannable macOS-style menu-bar HUD popover rendered inside
//! its own borderless egui viewport.
//!
//! Designed so all active accounts are visible at a glance with zero scrolling:
//! each account renders as a crisp ~33px row (micro badge + name + inline
//! micro-progress bar + primary metric + status dot + expand chevron). Clicking
//! a row expands inline details (all buckets, reset timers, local sparkline,
//! full raw error + copy button, and Re-auth / Fetch / Edit controls).

use std::collections::{HashMap, HashSet};

use egui::{
    Color32, CornerRadius, FontId, Frame, Margin, Pos2, RichText, ScrollArea, Sense, Stroke, Ui,
    Vec2, containers::Sides,
};

use crate::models::{
    AccountView, LocalUsageReport, ProviderKind, ProviderLocalUsage, SnapshotStatus, UpdateInfo,
    UsageSnapshot,
};

use super::{
    format,
    theme::{Palette, provider_accent_for_theme},
    widgets,
};

pub(crate) const HUD_WIDTH: f32 = 456.0;
const ROW_HEIGHT: f32 = 37.5;

pub(crate) enum HudAction {
    RefreshAllFree,
    RefreshSingleAccount(String),
    EditAccount(String),
    ReauthAccount(String),
    OpenDetail(String),
    OpenDashboard,
    OpenAccounts,
    OpenSettings,
    OpenUpdates,
    /// Switch the menu-bar popover between its compact and full layouts.
    SetCompact(bool),
}

/// Computes the ideal HUD viewport height so all accounts fit tightly with zero
/// wasted space and zero scrolling (unless the monitor itself is shorter).
pub(crate) fn ideal_hud_height(
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    local_usage: Option<&LocalUsageReport>,
    expanded_id: Option<&str>,
    max_usable_height: f32,
) -> f32 {
    let mut h = 58.0; // outer padding + compact header + hairline divider
    if local_usage.is_some_and(|r| r.available) {
        h += 48.0;
    }
    if snapshots.is_empty() {
        h += 108.0;
    } else {
        h += 12.0; // list frame border/padding
        h += (snapshots.len() as f32) * ROW_HEIGHT;
        if let Some(exp) = expanded_id.and_then(|id| snapshots.iter().find(|s| s.account_id == id))
        {
            let buckets = format::display_buckets(exp);
            let mut extra = 44.0; // drawer padding + footer action row
            if exp.email.is_some() {
                extra += 20.0;
            }
            for b in &buckets {
                extra += if b.reset_at.is_some() { 50.0 } else { 36.0 };
            }
            if local_usage
                .filter(|r| r.available)
                .is_some_and(|r| r.providers.iter().any(|p| p.provider == Some(exp.provider)))
            {
                extra += 24.0;
                if snapshots
                    .iter()
                    .filter(|s| s.provider == exp.provider)
                    .count()
                    > 1
                {
                    extra += 16.0;
                }
            }
            if let Some(msg) = &exp.message {
                let lines = ((msg.chars().count() as f32) / 48.0).ceil().clamp(1.0, 9.0);
                extra += 26.0 + lines * 14.5;
                if exp.status == SnapshotStatus::Error {
                    extra += 26.0; // Copy error button
                }
            }
            h += extra;
        }
    }
    if accounts.iter().any(|a| !a.enabled) {
        h += 28.0;
    }
    h.clamp(170.0, max_usable_height.max(240.0))
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn render_hud(
    ui: &mut Ui,
    palette: Palette,
    logo: Option<&egui::TextureHandle>,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    local_usage: Option<&LocalUsageReport>,
    update_available: Option<&UpdateInfo>,
    busy: bool,
    fetching_accounts: &HashSet<String>,
    expanded_id: &mut Option<String>,
) -> Option<HudAction> {
    render_hud_with_height(
        ui,
        palette,
        logo,
        accounts,
        snapshots,
        local_usage,
        update_available,
        busy,
        fetching_accounts,
        expanded_id,
        740.0,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_hud_with_height(
    ui: &mut Ui,
    palette: Palette,
    logo: Option<&egui::TextureHandle>,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    local_usage: Option<&LocalUsageReport>,
    update_available: Option<&UpdateInfo>,
    busy: bool,
    fetching_accounts: &HashSet<String>,
    expanded_id: &mut Option<String>,
    max_hud_height: f32,
) -> (Option<HudAction>, f32) {
    let mut action: Option<HudAction> = None;
    let mut natural_height = 240.0_f32;
    let outer_margin_v = 9.0_f32;
    let outer_stroke_v = 2.0_f32;

    let _frame_resp = Frame::NONE
        .fill(palette.bg_root)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::symmetric(10, outer_margin_v as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let content_top = ui.cursor().top();

            // 1. Compact Header Row (visual left-to-right: Burnrate [status] ... [Full] [Refresh] [Dashboard] [⚙])
            let (left_action, right_action) = Sides::new().shrink_left().show(
                ui,
                |ui| {
                    let mut left = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if let Some(tex) = logo {
                            ui.add(
                                egui::Image::new((tex.id(), Vec2::splat(18.0)))
                                    .corner_radius(CornerRadius::same(4)),
                            );
                        }
                        ui.label(
                            RichText::new("Burnrate")
                                .size(14.0)
                                .strong()
                                .color(palette.fg),
                        );
                        hud_health_chip(ui, palette, accounts, snapshots, busy);
                        if let Some(ts) = newest_fetched_at(snapshots) {
                            ui.label(
                                RichText::new(format::format_ago(ts))
                                    .size(10.5)
                                    .color(palette.fg_faint),
                            );
                        }
                        if let Some(upd) = update_available {
                            let full_ver = upd.display_version();
                            let compact_ver = if full_ver.to_ascii_lowercase().starts_with("nightly")
                            {
                                "nightly".to_string()
                            } else {
                                full_ver.clone()
                            };
                            if ui
                                .small_button(
                                    RichText::new(compact_ver).size(10.0).color(palette.ember),
                                )
                                .on_hover_text(format!("Update {full_ver} available — open Settings"))
                                .clicked()
                            {
                                left = Some(HudAction::OpenUpdates);
                            }
                        }
                    });
                    left
                },
                |ui| {
                    // Sides lays out the right slot right-to-left, so add rightmost button first
                    // to render visually left-to-right as: [Full] [Refresh] [Dashboard] [⚙].
                    let mut right = None;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if compact_header_btn(ui, palette, "⚙", true)
                            .on_hover_text("Open Settings")
                            .clicked()
                        {
                            right = Some(HudAction::OpenSettings);
                        }
                        if compact_header_btn(ui, palette, "Dashboard", true)
                            .on_hover_text("Open Burnrate Dashboard")
                            .clicked()
                        {
                            right = Some(HudAction::OpenDashboard);
                        }
                        let refresh_label = if busy { "…" } else { "Refresh" };
                        let refresh_tip = if cfg!(target_os = "macos") {
                            "Refresh free providers (⌘R · AWS stays safe)"
                        } else {
                            "Refresh free providers (Ctrl+R · AWS stays safe)"
                        };
                        if compact_header_btn(ui, palette, refresh_label, !busy)
                            .on_hover_text(refresh_tip)
                            .clicked()
                        {
                            right = Some(HudAction::RefreshAllFree);
                        }
                        if compact_header_btn(ui, palette, "Full", true)
                            .on_hover_text("Switch to the full menu bar dropdown")
                            .clicked()
                        {
                            right = Some(HudAction::SetCompact(false));
                        }
                    });
                    right
                },
            );
            if let Some(a) = right_action.or(left_action) {
                action = Some(a);
            }

            // 2. Scannable 3-column Local Burn KPI Strip (Today · This Month · Projected / mo)
            if let Some(report) = local_usage.filter(|r| r.available) {
                ui.add_space(7.0);
                let today_val = format::format_usd(report.total_today_cost_usd);
                let month_val = format::format_usd(report.total_month_cost_usd);
                let proj_val = report
                    .total_projected_month_cost_usd
                    .map(|p| format!("~{}", format::format_usd(p)))
                    .unwrap_or_else(|| "—".to_string());
                let total_tokens = report
                    .total_month_input_tokens
                    .saturating_add(report.total_month_output_tokens);
                let tooltip = format!(
                    "Local AI burn (API-equivalent estimate across installed harnesses)\n{} session{} today · {} tokens this month",
                    report.total_today_sessions,
                    if report.total_today_sessions == 1 { "" } else { "s" },
                    format::format_tokens(total_tokens),
                );

                let strip_resp = Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_subtle))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let mut div_xs = [0.0f32; 2];
                        let row_rect = ui
                            .scope(|ui| {
                                ui.columns(3, |cols| {
                                    hud_burn_metric(
                                        &mut cols[0],
                                        palette,
                                        "Today",
                                        &today_val,
                                        palette.ember,
                                    );
                                    div_xs[0] = cols[1].max_rect().left() - 4.0;
                                    hud_burn_metric(
                                        &mut cols[1],
                                        palette,
                                        "This Month",
                                        &month_val,
                                        palette.fg,
                                    );
                                    div_xs[1] = cols[2].max_rect().left() - 4.0;
                                    hud_burn_metric(
                                        &mut cols[2],
                                        palette,
                                        "Projected / mo",
                                        &proj_val,
                                        palette.accent,
                                    );
                                });
                            })
                            .response
                            .rect;
                        let top = row_rect.top() + 2.0;
                        let bottom = row_rect.bottom() - 2.0;
                        if bottom > top {
                            for x in div_xs {
                                ui.painter().line_segment(
                                    [Pos2::new(x, top), Pos2::new(x, bottom)],
                                    Stroke::new(1.0, palette.border_subtle),
                                );
                            }
                        }
                    })
                    .response;
                strip_resp.on_hover_text(tooltip);
            }

            ui.add_space(7.0);

            let mut provider_counts: HashMap<ProviderKind, usize> = HashMap::new();
            for snap in snapshots {
                *provider_counts.entry(snap.provider).or_default() += 1;
            }
            let disabled_count = accounts.iter().filter(|a| !a.enabled).count();

            // 3. Account Rows inside a single unified macOS list card.
            // Crucially, compute `scroll_max` solely from the fixed screen ceiling
            // `max_hud_height` (NEVER from `ui.available_height()`), and measure the
            // natural height from `scroll_out.content_size.y`. That guarantees a
            // single-step fixed-point height with zero viewport resize oscillation.
            let max_hud_height = max_hud_height.max(240.0);
            let list_top = ui.cursor().top();
            let chrome_above = (list_top - content_top).max(0.0) + outer_margin_v;
            let footer_reserve =
                if disabled_count > 0 { 42.0 } else { 0.0 } + outer_margin_v + outer_stroke_v;
            let scroll_max = (max_hud_height - chrome_above - footer_reserve).max(120.0);
            let scroll_out = ScrollArea::vertical()
                .max_height(scroll_max)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if snapshots.is_empty() {
                        let enabled_count = accounts.iter().filter(|a| a.enabled).count();
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.vertical_centered(|ui| {
                                ui.add_space(8.0);
                                if enabled_count > 0 {
                                    ui.horizontal(|ui| {
                                        widgets::throttled_spinner(ui);
                                        ui.label(
                                            RichText::new(format!(
                                                "Checking usage for {enabled_count} account{}…",
                                                if enabled_count == 1 { "" } else { "s" }
                                            ))
                                            .color(palette.fg_soft),
                                        );
                                    });
                                } else if !accounts.is_empty() {
                                    ui.label(
                                        RichText::new("All configured accounts are disabled.")
                                            .color(palette.fg_soft),
                                    );
                                    ui.add_space(6.0);
                                    if widgets::primary_button(ui, palette, "Manage Accounts")
                                        .clicked()
                                    {
                                        action = Some(HudAction::OpenAccounts);
                                    }
                                } else {
                                    ui.label(
                                        RichText::new("No accounts configured yet.")
                                            .color(palette.fg_soft),
                                    );
                                    ui.add_space(6.0);
                                    if widgets::primary_button(ui, palette, "Open Dashboard")
                                        .clicked()
                                    {
                                        action = Some(HudAction::OpenDashboard);
                                    }
                                }
                                ui.add_space(8.0);
                            });
                        });
                        return;
                    }

                    Frame::NONE
                        .fill(palette.bg_card)
                        .stroke(Stroke::new(1.0, palette.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(0, 2))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.0;

                            for (idx, snap) in snapshots.iter().enumerate() {
                                if idx > 0 {
                                    let (sep_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 1.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        sep_rect,
                                        CornerRadius::ZERO,
                                        palette.border_subtle,
                                    );
                                }

                                let account = accounts.iter().find(|a| a.id == snap.account_id);
                                let local = local_usage.filter(|r| r.available).and_then(|r| {
                                    r.providers.iter().find(|p| p.provider == Some(snap.provider))
                                });
                                let multi_account =
                                    provider_counts.get(&snap.provider).copied().unwrap_or(0) > 1;
                                let is_fetching = fetching_accounts.contains(&snap.account_id);

                                if let Some(row_action) = render_compact_hud_row(
                                    ui,
                                    palette,
                                    snap,
                                    account,
                                    local,
                                    multi_account,
                                    is_fetching,
                                    expanded_id,
                                ) {
                                    action = Some(row_action);
                                }
                            }
                        });
                });

            // 4. Compact Disabled Accounts Footer (only if any accounts are disabled)
            let footer_start = ui.cursor().top();
            if disabled_count > 0 {
                ui.add_space(6.0);
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{disabled_count} account{} disabled",
                                if disabled_count == 1 { "" } else { "s" }
                            ))
                            .size(10.5)
                            .color(palette.fg_faint),
                        );
                    },
                    |ui| {
                        if compact_header_btn(ui, palette, "Manage", true).clicked() {
                            action = Some(HudAction::OpenAccounts);
                        }
                    },
                );
            }
            let footer_h = if disabled_count > 0 {
                (ui.cursor().top() - footer_start).max(0.0)
            } else {
                0.0
            };
            let list_h = scroll_out.content_size.y.min(scroll_max);
            natural_height = (chrome_above + list_h + footer_h + outer_margin_v + outer_stroke_v)
                .ceil()
                .clamp(140.0, max_hud_height);
        });

    (action, natural_height)
}

#[allow(clippy::too_many_arguments)]
fn render_compact_hud_row(
    ui: &mut Ui,
    palette: Palette,
    snapshot: &UsageSnapshot,
    account: Option<&AccountView>,
    local: Option<&ProviderLocalUsage>,
    multi_account: bool,
    is_fetching: bool,
    expanded_id: &mut Option<String>,
) -> Option<HudAction> {
    let mut action = None;
    let is_expanded = expanded_id.as_deref() == Some(snapshot.account_id.as_str());
    let buckets = format::display_buckets(snapshot);
    let primary = format::pick_primary_bucket(&buckets);

    let mut toggle_clicked = false;
    let mut fetch_btn_rect: Option<egui::Rect> = None;
    let row_hover_id = ui.make_persistent_id(("hud_row_hover", snapshot.account_id.as_str()));
    let was_hovered = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(row_hover_id).unwrap_or(false));
    // Compact 1-line summary row with subtle hover highlight
    let row_resp = Frame::NONE
        .fill(if is_expanded {
            palette.bg_elevated
        } else if was_hovered {
            palette.bg_card_hover
        } else {
            Color32::TRANSPARENT
        })
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (left_toggle, right_toggle) = Sides::new().shrink_left().show(
                ui,
                |ui| {
                    let mut clicked = false;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        micro_provider_badge(ui, snapshot.provider);
                        let plan_reserve = snapshot.subscription.as_ref().map_or(0.0, |sub| {
                            ui.painter()
                                .layout_no_wrap(
                                    sub.plan_label.clone(),
                                    FontId::proportional(10.0),
                                    palette.accent,
                                )
                                .size()
                                .x
                                + 8.0
                        });
                        let label_max_w = (ui.available_width() - plan_reserve).max(40.0);
                        ui.scope(|ui| {
                            ui.set_max_width(label_max_w);
                            let resp = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(&snapshot.label)
                                            .size(12.5)
                                            .strong()
                                            .color(palette.fg),
                                    )
                                    .truncate()
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                clicked = true;
                            }
                        });
                        if let Some(sub) = &snapshot.subscription {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&sub.plan_label)
                                        .size(10.0)
                                        .color(palette.accent),
                                )
                                .truncate(),
                            );
                        }
                    });
                    clicked
                },
                |ui| {
                    // Added rightmost-first inside Sides right_to_left so visual order
                    // left-to-right is: [micro-bar] [value / error / Fetch] [+N] [●] [▸]
                    let mut clicked = false;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if paint_disclosure_chevron(ui, palette, is_expanded) {
                            clicked = true;
                        }

                        status_dot(ui, palette, snapshot.status);

                        if snapshot.status == SnapshotStatus::ManualPending {
                            let btn_label = if is_fetching {
                                "…"
                            } else if snapshot.provider.is_billable() {
                                "Fetch ($0.01+)"
                            } else {
                                "Fetch"
                            };
                            let resp = compact_header_btn_colored(
                                ui,
                                palette,
                                btn_label,
                                if snapshot.provider.is_billable() {
                                    palette.warn
                                } else {
                                    palette.fg
                                },
                                !is_fetching,
                            );
                            fetch_btn_rect = Some(resp.rect);
                            if resp.clicked() {
                                action = Some(HudAction::RefreshSingleAccount(
                                    snapshot.account_id.clone(),
                                ));
                            }
                        } else if snapshot.status == SnapshotStatus::Error && buckets.is_empty() {
                            let raw = snapshot.message.as_deref().unwrap_or("Refresh error");
                            let badge = format::hud_error_badge(raw);
                            let resp = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(&badge).size(11.0).color(palette.crit),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                clicked = true;
                            }
                            resp.on_hover_text("Click to inspect full error details");
                        } else if let Some(bucket) = primary {
                            if buckets.len() > 1 {
                                let extra = buckets.len() - 1;
                                let summary_tip = buckets
                                    .iter()
                                    .map(|b| {
                                        format!("{}: {}", b.label, format::format_bucket_value(b))
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                ui.label(
                                    RichText::new(format!("+{extra}"))
                                        .size(10.0)
                                        .color(palette.fg_faint),
                                )
                                .on_hover_text(summary_tip);
                            }

                            if let Some(reset) = format::format_reset_short(bucket.reset_at) {
                                ui.label(
                                    RichText::new(format!("· {reset}"))
                                        .size(10.0)
                                        .color(palette.fg_faint),
                                );
                            }

                            let val_color = match bucket.status {
                                SnapshotStatus::Exhausted | SnapshotStatus::Error => palette.crit,
                                SnapshotStatus::Warning => palette.warn,
                                _ => palette.fg,
                            };
                            let base_val = format::format_compact_bucket_value(bucket);
                            let val_str = if let Some(tag) = format::short_bucket_tag(bucket) {
                                format!("{tag} {base_val}")
                            } else {
                                base_val
                            };
                            let val_resp = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(val_str).size(11.0).strong().color(val_color),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if val_resp.clicked() {
                                clicked = true;
                            }

                            if let Some(frac) = format::bucket_bar_fraction(bucket) {
                                let (bar_fg, _) = palette.status_colors(bucket.status);
                                widgets::micro_progress_bar(ui, palette, frac, bar_fg, 44.0);
                            }
                        } else {
                            ui.label(
                                RichText::new(snapshot.status.short_label())
                                    .size(11.0)
                                    .color(palette.fg_soft),
                            );
                        }
                    });
                    clicked
                },
            );
            toggle_clicked = left_toggle || right_toggle;
        });
    // Allow clicking anywhere on the HUD row (outside the Manual Fetch button)
    // to expand/collapse cleanly without stealing tooltips from child widgets.
    let pointer_over_fetch = fetch_btn_rect.is_some_and(|r| ui.rect_contains_pointer(r));
    let is_hovered_now = !pointer_over_fetch && ui.rect_contains_pointer(row_resp.response.rect);
    ui.ctx()
        .data_mut(|d| d.insert_temp(row_hover_id, is_hovered_now));
    if is_hovered_now {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if !toggle_clicked && action.is_none() && ui.input(|i| i.pointer.primary_clicked()) {
            toggle_clicked = true;
        }
    }
    if toggle_clicked {
        toggle_expanded(expanded_id, &snapshot.account_id);
    }

    // Inline expandable detail drawer (all buckets, sparkline, full raw error + Copy, actions)
    if is_expanded {
        Frame::NONE
            .fill(palette.bg_elevated)
            .inner_margin(Margin {
                left: 12,
                right: 12,
                top: 4,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;

                    if let Some(email) = &snapshot.email {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{} · {email}",
                                    snapshot.provider.display_name()
                                ))
                                .size(11.0)
                                .color(palette.fg_soft),
                            )
                            .truncate(),
                        );
                    }

                    if !buckets.is_empty() {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            for bucket in &buckets {
                                widgets::quota_bucket_row(ui, palette, bucket, true);
                            }
                        });
                    }

                    if let Some(usage) = local {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let accent =
                                provider_accent_for_theme(snapshot.provider, palette.is_dark);
                            widgets::sparkline(
                                ui,
                                palette,
                                &usage.daily,
                                Vec2::new(48.0, 14.0),
                                accent,
                            );
                            ui.label(RichText::new("Today").size(10.0).color(palette.fg_faint));
                            ui.label(
                                RichText::new(format::format_usd(usage.today_cost_usd))
                                    .size(10.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                            ui.label(RichText::new("Month").size(10.0).color(palette.fg_faint));
                            ui.label(
                                RichText::new(format::format_usd(usage.month_cost_usd))
                                    .size(10.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                            if let Some(proj) = usage.projected_month_cost_usd {
                                ui.label(RichText::new("Pace").size(10.0).color(palette.fg_faint));
                                ui.label(
                                    RichText::new(format!("~{}/mo", format::format_usd(proj)))
                                        .size(10.5)
                                        .color(palette.fg_soft),
                                );
                            }
                        });
                        if multi_account {
                            ui.label(
                                RichText::new("Local sessions span all accounts on this machine")
                                    .size(10.0)
                                    .color(palette.fg_faint),
                            );
                        }
                    }

                    if let Some(msg) = &snapshot.message {
                        Frame::NONE
                            .fill(if snapshot.status == SnapshotStatus::Error {
                                palette.crit_bg
                            } else {
                                palette.bg_card
                            })
                            .stroke(Stroke::new(
                                1.0,
                                if snapshot.status == SnapshotStatus::Error {
                                    palette.crit
                                } else {
                                    palette.border_subtle
                                },
                            ))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(msg).size(10.5).monospace().color(
                                                if snapshot.status == SnapshotStatus::Error {
                                                    palette.crit
                                                } else {
                                                    palette.fg_soft
                                                },
                                            ),
                                        )
                                        .selectable(true)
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

                    // Expanded action footer (visual left-to-right: Updated Xm ago ... [Re-auth] [Fetch] [Edit])
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            let freshness = if snapshot.status == SnapshotStatus::ManualPending {
                                "Not fetched yet".to_string()
                            } else {
                                format!("Updated {}", format::format_ago(snapshot.fetched_at))
                            };
                            ui.label(RichText::new(freshness).size(10.5).color(palette.fg_faint));
                        },
                        |ui| {
                            // RTL right slot: add rightmost button first ->
                            // visually left-to-right: [Re-auth] [Fetch] [Edit] [Details]
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                if compact_header_btn(ui, palette, "Details", true).clicked() {
                                    action =
                                        Some(HudAction::OpenDetail(snapshot.account_id.clone()));
                                }
                                if compact_header_btn(ui, palette, "Edit", true).clicked() {
                                    action =
                                        Some(HudAction::EditAccount(snapshot.account_id.clone()));
                                }
                                let fetch_lbl = if is_fetching {
                                    "…"
                                } else if snapshot.provider.is_billable() {
                                    "Fetch ($0.01+)"
                                } else {
                                    "Fetch"
                                };
                                if compact_header_btn_colored(
                                    ui,
                                    palette,
                                    fetch_lbl,
                                    if snapshot.provider.is_billable() {
                                        palette.warn
                                    } else {
                                        palette.fg
                                    },
                                    !is_fetching,
                                )
                                .clicked()
                                {
                                    action = Some(HudAction::RefreshSingleAccount(
                                        snapshot.account_id.clone(),
                                    ));
                                }
                                if snapshot.status == SnapshotStatus::Error
                                    && account.is_some_and(AccountView::can_reauth)
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Re-auth")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(palette.accent_fg),
                                            )
                                            .fill(palette.accent_btn)
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                {
                                    action =
                                        Some(HudAction::ReauthAccount(snapshot.account_id.clone()));
                                }
                            });
                        },
                    );
                });
            });
    }

    action
}

fn toggle_expanded(expanded_id: &mut Option<String>, id: &str) {
    if expanded_id.as_deref() == Some(id) {
        *expanded_id = None;
    } else {
        *expanded_id = Some(id.to_string());
    }
}

fn micro_provider_badge(ui: &mut Ui, provider: ProviderKind) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
    super::provider_icons::paint_provider_badge(ui, provider, rect, CornerRadius::same(6));
}

/// Crisp, macOS-style vector disclosure chevron (`>` / `v`) with a comfortable
/// `22×22px` hit target and hover highlight so users never squint at tiny glyphs.
fn paint_disclosure_chevron(ui: &mut Ui, palette: Palette, is_expanded: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if is_expanded {
            "Collapse details"
        } else {
            "Expand details"
        });
    let painter = ui.painter();
    if resp.hovered() {
        let hover_fill = if is_expanded {
            palette.bg_segment_active
        } else {
            palette.bg_elevated
        };
        painter.rect_filled(rect, CornerRadius::same(6), hover_fill);
    }
    let color = if resp.hovered() || is_expanded {
        palette.fg
    } else {
        palette.fg_soft
    };
    let stroke = Stroke::new(1.85, color);
    let c = rect.center();
    if is_expanded {
        // Downward chevron `v` (9px wide × 5px tall)
        let left = Pos2::new(c.x - 4.5, c.y - 2.2);
        let tip = Pos2::new(c.x, c.y + 2.6);
        let right = Pos2::new(c.x + 4.5, c.y - 2.2);
        painter.line_segment([left, tip], stroke);
        painter.line_segment([tip, right], stroke);
    } else {
        // Rightward chevron `>` (5px wide × 9px tall)
        let top = Pos2::new(c.x - 2.2, c.y - 4.5);
        let tip = Pos2::new(c.x + 2.6, c.y);
        let bottom = Pos2::new(c.x - 2.2, c.y + 4.5);
        painter.line_segment([top, tip], stroke);
        painter.line_segment([tip, bottom], stroke);
    }
    resp.clicked()
}

fn status_dot(ui: &mut Ui, palette: Palette, status: SnapshotStatus) {
    let (fg, _) = palette.status_colors(status);
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, fg);
    resp.on_hover_text(status.long_label());
}

fn hud_health_chip(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    busy: bool,
) {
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
    let enabled_count = accounts.iter().filter(|a| a.enabled).count();

    let (text, fg, bg) = if errors > 0 {
        (format!("{errors} Err"), palette.crit, palette.crit_bg)
    } else if exhausted > 0 {
        (format!("{exhausted} Crit"), palette.crit, palette.crit_bg)
    } else if warnings > 0 {
        (format!("{warnings} Low"), palette.warn, palette.warn_bg)
    } else if stale > 0 {
        (format!("{stale} Stale"), palette.warn, palette.warn_bg)
    } else if snapshots.is_empty() && enabled_count > 0 {
        let lbl = if busy { "Checking…" } else { "Pending" };
        (lbl.to_string(), palette.info, palette.info_bg)
    } else if snapshots.is_empty() {
        ("Empty".to_string(), palette.fg_soft, palette.bg_elevated)
    } else if pending == snapshots.len() {
        ("Pending".to_string(), palette.info, palette.info_bg)
    } else {
        ("All OK".to_string(), palette.ok, palette.ok_bg)
    };

    let font = FontId::proportional(10.0);
    let galley = ui.painter().layout_no_wrap(text, font, fg);
    let pad_x = 7.0;
    let width = galley.size().x + pad_x * 2.0;
    let height = 18.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let radius = CornerRadius::same(9);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.galley(
        Pos2::new(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
}

fn compact_header_btn(ui: &mut Ui, palette: Palette, text: &str, enabled: bool) -> egui::Response {
    compact_header_btn_colored(ui, palette, text, palette.fg, enabled)
}

fn compact_header_btn_colored(
    ui: &mut Ui,
    palette: Palette,
    text: &str,
    fg: Color32,
    enabled: bool,
) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(7.0, 2.5);
        ui.add_enabled(
            enabled,
            egui::Button::new(RichText::new(text).size(11.0).color(fg))
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(6)),
        )
    })
    .inner
}

fn hud_burn_metric(ui: &mut Ui, palette: Palette, label: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(RichText::new(label).size(10.0).color(palette.fg_faint));
        ui.label(RichText::new(value).size(13.5).strong().color(color));
    });
}

fn newest_fetched_at(snapshots: &[UsageSnapshot]) -> Option<chrono::DateTime<chrono::Utc>> {
    // Ignore `ManualPending` placeholder timestamps so never-fetched AWS accounts
    // don't falsely stamp the HUD header as "just now".
    snapshots
        .iter()
        .filter(|s| s.status != SnapshotStatus::ManualPending)
        .map(|s| s.fetched_at)
        .max()
}
