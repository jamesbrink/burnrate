//! Main Dashboard view: summary KPIs, category/status filters, and rich quota cards.

use std::collections::HashSet;

use egui::{Color32, RichText, ScrollArea, Ui};

use crate::models::{
    AccountView, AwsApiUsageStats, LocalUsageReport, ProviderCategory, SnapshotStatus,
    UsageSnapshot,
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

impl DashboardFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Attention => "Needs Attention",
            Self::QuotaHarnesses => "Coding Harnesses",
            Self::CloudAndApis => "Cloud & APIs",
            Self::LocalHarnesses => "Local Harnesses",
        }
    }
}

pub(crate) enum DashboardAction {
    RefreshAllFree,
    RefreshSingleAccount(String),
    DetectAccounts,
    OpenAddAccount,
    EditAccount(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_dashboard(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    local_usage: Option<&LocalUsageReport>,
    aws_usage: &AwsApiUsageStats,
    busy: bool,
    fetching_accounts: &HashSet<String>,
    filter: &mut DashboardFilter,
    search: &mut String,
) -> Option<DashboardAction> {
    let mut action = None;

    // Header bar
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(
                RichText::new("Dashboard")
                    .size(22.0)
                    .strong()
                    .color(palette.fg),
            );
            ui.label(
                RichText::new("Live quotas, credits, and local burn across your AI stack")
                    .size(12.5)
                    .color(palette.fg_soft),
            );
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("+ Add Account").clicked() {
                action = Some(DashboardAction::OpenAddAccount);
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Detect Local"))
                .on_hover_text("Scan macOS/Linux standard paths for installed coding harnesses")
                .clicked()
            {
                action = Some(DashboardAction::DetectAccounts);
            }
            let refresh_txt = if busy { "Refreshing…" } else { "Refresh" };
            if ui
                .add_enabled(!busy, egui::Button::new(refresh_txt))
                .on_hover_text("Refresh non-billable providers (AWS stays safe under its policy)")
                .clicked()
            {
                action = Some(DashboardAction::RefreshAllFree);
            }
        });
    });

    ui.add_space(10.0);

    // KPI Summary Strip
    let critical = snapshots
        .iter()
        .filter(|s| matches!(s.status, SnapshotStatus::Exhausted | SnapshotStatus::Error))
        .count();
    let warnings = snapshots
        .iter()
        .filter(|s| s.status == SnapshotStatus::Warning)
        .count();
    let (health_val, health_sub, health_col) = if critical > 0 {
        (
            format!("{critical} Critical"),
            format!("{warnings} warning · {} active", snapshots.len()),
            palette.crit,
        )
    } else if warnings > 0 {
        (
            format!("{warnings} Warning"),
            format!("{} active accounts", snapshots.len()),
            palette.warn,
        )
    } else if snapshots.is_empty() {
        (
            "No Accounts".to_string(),
            "Click Detect Local or Add Account".to_string(),
            palette.fg_soft,
        )
    } else {
        (
            "All Healthy".to_string(),
            format!("{} active accounts", snapshots.len()),
            palette.ok,
        )
    };

    let (today_val, today_sub) = match local_usage.filter(|r| r.available) {
        Some(r) => (
            format::format_usd(r.total_today_cost_usd),
            format!("{} local sessions today", r.total_today_sessions),
        ),
        None => ("—".to_string(), "Local insights loading".to_string()),
    };

    let (mtd_val, mtd_sub) = match local_usage.filter(|r| r.available) {
        Some(r) => (
            format::format_usd(r.total_month_cost_usd),
            r.total_projected_month_cost_usd
                .map(|p| format!("Projected ~{}/mo", format::format_usd(p)))
                .unwrap_or_else(|| "Across local harnesses".to_string()),
        ),
        None => ("—".to_string(), "claudex index".to_string()),
    };

    let aws_cap_str = if aws_usage.monthly_cap > 0 {
        format!("{}/{}", aws_usage.requests_used, aws_usage.monthly_cap)
    } else {
        format!("{} req", aws_usage.requests_used)
    };
    let aws_color = if aws_usage.cap_reached() {
        palette.crit
    } else if aws_usage.requests_used > 0 {
        palette.warn
    } else {
        palette.ok
    };

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 8.0);
        widgets::kpi_card(
            ui,
            palette,
            "Quota Health",
            &health_val,
            &health_sub,
            health_col,
        );
        widgets::kpi_card(
            ui,
            palette,
            "Local Spend Today",
            &today_val,
            &today_sub,
            palette.ember,
        );
        widgets::kpi_card(
            ui,
            palette,
            "Local Spend MTD",
            &mtd_val,
            &mtd_sub,
            palette.accent,
        );
        widgets::kpi_card(
            ui,
            palette,
            "AWS CE API Calls",
            &aws_cap_str,
            &format!(
                "{} est. in {}",
                format::format_usd(aws_usage.estimated_cost_usd()),
                aws_usage.month_key
            ),
            aws_color,
        );
    });

    ui.add_space(10.0);

    // Filter chips & search
    ui.horizontal_wrapped(|ui| {
        for candidate in [
            DashboardFilter::All,
            DashboardFilter::Attention,
            DashboardFilter::QuotaHarnesses,
            DashboardFilter::CloudAndApis,
            DashboardFilter::LocalHarnesses,
        ] {
            let selected = *filter == candidate;
            if ui.selectable_label(selected, candidate.label()).clicked() {
                *filter = candidate;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::TextEdit::singleline(search)
                    .hint_text("Filter accounts…")
                    .desired_width(170.0),
            );
        });
    });

    ui.add_space(8.0);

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

    ScrollArea::vertical().show(ui, |ui| {
        if accounts.is_empty() && snapshots.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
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
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Auto-Detect Local Harnesses").clicked() {
                            action = Some(DashboardAction::DetectAccounts);
                        }
                        if ui.button("+ Add Account Manually").clicked() {
                            action = Some(DashboardAction::OpenAddAccount);
                        }
                    });
                    ui.add_space(20.0);
                });
            });
            return;
        }

        if filtered.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.label(
                    RichText::new("No accounts match the active filter.")
                        .color(palette.fg_soft),
                );
            });
            return;
        }

        let avail = ui.available_width();
        let cols = if avail >= 760.0 { 2 } else { 1 };
        let col_gap = 10.0;
        let card_width = if cols == 2 {
            (avail - col_gap) * 0.5
        } else {
            avail
        };

        for chunk in filtered.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = col_gap;
                for snap in chunk {
                    let account_meta = accounts.iter().find(|a| a.id == snap.account_id);
                    let is_fetching = fetching_accounts.contains(&snap.account_id);
                    ui.allocate_ui(egui::vec2(card_width, 0.0), |ui| {
                        if let Some(a) = render_dashboard_card(
                            ui,
                            palette,
                            snap,
                            account_meta,
                            is_fetching,
                        ) {
                            action = Some(a);
                        }
                    });
                }
            });
            ui.add_space(10.0);
        }
    });

    action
}

fn render_dashboard_card(
    ui: &mut Ui,
    palette: Palette,
    snapshot: &UsageSnapshot,
    account: Option<&AccountView>,
    is_fetching: bool,
) -> Option<DashboardAction> {
    let mut action = None;

    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());

        // Header
        ui.horizontal(|ui| {
            widgets::provider_badge(ui, snapshot.provider, false);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&snapshot.label)
                            .size(14.5)
                            .strong()
                            .color(palette.fg),
                    );
                    if let Some(sub) = &snapshot.subscription {
                        ui.label(
                            RichText::new(format!("· {}", sub.plan_label))
                                .size(11.5)
                                .color(palette.accent),
                        );
                    }
                });
                let subtitle = match &snapshot.email {
                    Some(email) => format!("{} · {email}", snapshot.provider.display_name()),
                    None => snapshot.provider.display_name().to_string(),
                };
                ui.label(RichText::new(subtitle).size(11.5).color(palette.fg_soft));
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::status_pill(ui, palette, snapshot.status, false);
            });
        });

        ui.add_space(8.0);

        let buckets = format::display_buckets(snapshot);
        if buckets.is_empty() {
            let msg = snapshot
                .message
                .as_deref()
                .unwrap_or("No quota metrics available.");
            let color = match snapshot.status {
                SnapshotStatus::Error => palette.crit,
                SnapshotStatus::ManualPending => palette.info,
                _ => palette.fg_soft,
            };
            ui.label(RichText::new(msg).size(12.5).color(color));
        } else {
            for bucket in buckets {
                widgets::quota_bucket_row(ui, palette, bucket, false);
                ui.add_space(4.0);
            }
            if let Some(msg) = &snapshot.message {
                ui.add_space(2.0);
                ui.label(RichText::new(msg).size(11.5).color(palette.fg_soft));
            }
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        // Footer actions & metadata
        ui.horizontal(|ui| {
            let freshness = if snapshot.status == SnapshotStatus::ManualPending {
                "Not fetched yet".to_string()
            } else {
                format!("Updated {}", format::format_ago(snapshot.fetched_at))
            };
            ui.label(RichText::new(freshness).size(11.0).color(palette.fg_faint));

            if let Some(acc) = account {
                let policy_note = if snapshot.provider.is_billable() {
                    format!(" · Billable ({})", acc.refresh_policy.label())
                } else {
                    String::new()
                };
                if !policy_note.is_empty() {
                    ui.label(RichText::new(policy_note).size(11.0).color(palette.warn));
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Edit").clicked() {
                    action = Some(DashboardAction::EditAccount(snapshot.account_id.clone()));
                }
                let btn_label = if is_fetching {
                    "Fetching…"
                } else if snapshot.provider.is_billable() {
                    "Fetch AWS ($0.01+)"
                } else {
                    "Fetch"
                };
                let btn = egui::Button::new(RichText::new(btn_label).color(
                    if snapshot.provider.is_billable() {
                        palette.warn
                    } else {
                        Color32::PLACEHOLDER
                    },
                ))
                .small();
                if ui.add_enabled(!is_fetching, btn).clicked() {
                    action = Some(DashboardAction::RefreshSingleAccount(
                        snapshot.account_id.clone(),
                    ));
                }
            });
        });
    });

    action
}
