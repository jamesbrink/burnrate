//! Local Insights view powered by `claudex 0.16` across all 11+ local harnesses.

use egui::{RichText, ScrollArea, Ui, Vec2, containers::Sides};

use crate::models::{LocalUsageReport, ProviderLocalUsage};

use super::{
    format,
    theme::{Palette, provider_accent_for_theme},
    widgets,
};

pub(crate) enum InsightsAction {
    RefreshInsights,
    ToggleInsights(bool),
}

pub(crate) fn render_insights(
    ui: &mut Ui,
    palette: Palette,
    enabled: bool,
    report: Option<&LocalUsageReport>,
    loading: bool,
) -> Option<InsightsAction> {
    let mut action = None;

    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new("Local Insights")
                        .size(23.0)
                        .strong()
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(
                        "claudex analytics across Claude Code, Codex, Copilot, Gemini CLI, Pi, OMP, OpenCode, Cline, Roo Code & OpenClaw",
                    )
                    .size(12.0)
                    .color(palette.fg_soft),
                );
            });
        },
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if enabled {
                    let label = if loading { "Syncing…" } else { "Sync Now" };
                    if widgets::subtle_button(ui, palette, label, !loading).clicked() {
                        action = Some(InsightsAction::RefreshInsights);
                    }
                }
                let mut toggle = enabled;
                if ui.checkbox(&mut toggle, "Enabled").changed() {
                    action = Some(InsightsAction::ToggleInsights(toggle));
                }
            });
        },
    );

    ui.add_space(14.0);

    if !enabled {
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(
                    "Local insights are disabled. Enable them above to index local CLI session logs via ~/.claudex/index.db.",
                )
                .color(palette.fg_soft),
            );
        });
        return action;
    }

    let Some(report) = report else {
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Indexing local session history via claudex…");
            });
        });
        return action;
    };

    if !report.available {
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(
                    report
                        .message
                        .as_deref()
                        .unwrap_or("Local insights unavailable."),
                )
                .color(palette.warn),
            );
        });
        return action;
    }

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let proj = report
            .total_projected_month_cost_usd
            .map(format::format_usd)
            .unwrap_or_else(|| "—".to_string());
        let tokens_str = format!(
            "{} in / {} out",
            format::format_tokens(report.total_month_input_tokens),
            format::format_tokens(report.total_month_output_tokens)
        );
        let today_sub = format!(
            "{} session{}",
            report.total_today_sessions,
            if report.total_today_sessions == 1 { "" } else { "s" }
        );
        let today_str = format::format_usd(report.total_today_cost_usd);
        let week_str = format::format_usd(report.total_week_cost_usd);
        let mtd_str = format::format_usd(report.total_month_cost_usd);

        if ui.available_width() >= 680.0 {
            ui.columns(4, |cols| {
                widgets::kpi_card(&mut cols[0], palette, "Today", &today_str, &today_sub, palette.ember);
                widgets::kpi_card(&mut cols[1], palette, "Last 7 Days", &week_str, "Rolling 7d total", palette.accent);
                widgets::kpi_card(&mut cols[2], palette, "Month-to-Date", &mtd_str, &tokens_str, palette.ok);
                widgets::kpi_card(&mut cols[3], palette, "Projected Month", &proj, "Linear pace estimate", palette.info);
            });
        } else {
            ui.columns(2, |cols| {
                widgets::kpi_card(&mut cols[0], palette, "Today", &today_str, &today_sub, palette.ember);
                widgets::kpi_card(&mut cols[1], palette, "Last 7 Days", &week_str, "Rolling 7d total", palette.accent);
            });
            ui.add_space(8.0);
            ui.columns(2, |cols| {
                widgets::kpi_card(&mut cols[0], palette, "Month-to-Date", &mtd_str, &tokens_str, palette.ok);
                widgets::kpi_card(&mut cols[1], palette, "Projected Month", &proj, "Linear pace estimate", palette.info);
            });
        }

        ui.add_space(12.0);

        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new("14-Day Combined Daily Spend")
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                },
                |ui| {
                    ui.label(
                        RichText::new(format!("Synced {}", format::format_ago(report.generated_at)))
                            .size(11.0)
                            .color(palette.fg_faint),
                    );
                },
            );
            ui.add_space(8.0);
            widgets::daily_bar_chart(ui, palette, &report.combined_daily, 138.0, palette.accent);
        });

        ui.add_space(12.0);

        if report.providers.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        report
                            .message
                            .as_deref()
                            .unwrap_or("No local session activity found this month."),
                    )
                    .color(palette.fg_soft),
                );
            });
            return;
        }

        let mut sorted: Vec<&ProviderLocalUsage> = report.providers.iter().collect();
        sorted.sort_by(|a, b| b.month_cost_usd.total_cmp(&a.month_cost_usd));

        for usage in sorted {
            render_provider_insights_card(ui, palette, usage);
            ui.add_space(10.0);
        }

        ui.label(
            RichText::new(
                "Note: Local session transcripts are provider-level and span all accounts used on this machine.",
            )
            .size(11.0)
            .color(palette.fg_faint),
        );
    });

    action
}

fn render_provider_insights_card(ui: &mut Ui, palette: Palette, usage: &ProviderLocalUsage) {
    let accent = provider_accent_for_theme(usage.provider, palette.is_dark);
    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        widgets::provider_badge(ui, usage.provider, false);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new(usage.provider.display_name())
                                    .size(14.5)
                                    .strong()
                                    .color(palette.fg),
                            );
                            if let Some(top) = &usage.top_model {
                                ui.label(
                                    RichText::new(format!("Top model: {top}"))
                                        .size(11.5)
                                        .color(palette.fg_soft),
                                );
                            }
                        });
                    });
                },
                |ui| {
                    widgets::sparkline(ui, palette, &usage.daily, Vec2::new(110.0, 24.0), accent);
                },
            );

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                stat_inline(
                    ui,
                    palette,
                    "Today",
                    &format::format_usd(usage.today_cost_usd),
                );
                stat_inline(ui, palette, "7d", &format::format_usd(usage.week_cost_usd));
                stat_inline(
                    ui,
                    palette,
                    "MTD",
                    &format::format_usd(usage.month_cost_usd),
                );
                if let Some(proj) = usage.projected_month_cost_usd {
                    stat_inline(
                        ui,
                        palette,
                        "Proj",
                        &format!("~{}", format::format_usd(proj)),
                    );
                }
                stat_inline(
                    ui,
                    palette,
                    "Tokens (MTD)",
                    &format!(
                        "{} in / {} out",
                        format::format_tokens(usage.month_input_tokens),
                        format::format_tokens(usage.month_output_tokens)
                    ),
                );
            });

            if !usage.model_distribution.is_empty() || !usage.top_projects.is_empty() {
                ui.columns(2, |cols| {
                    cols[0].label(
                        RichText::new("Top Models")
                            .size(11.5)
                            .strong()
                            .color(palette.fg_soft),
                    );
                    for m in &usage.model_distribution {
                        Sides::new().shrink_left().show(
                            &mut cols[0],
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&m.model).size(11.5).color(palette.fg),
                                    )
                                    .truncate(),
                                );
                            },
                            |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} ({})",
                                        format::format_usd(m.cost_usd),
                                        m.sessions
                                    ))
                                    .size(11.5)
                                    .color(palette.fg_soft),
                                );
                            },
                        );
                    }

                    cols[1].label(
                        RichText::new("Top Projects")
                            .size(11.5)
                            .strong()
                            .color(palette.fg_soft),
                    );
                    for p in &usage.top_projects {
                        Sides::new().shrink_left().show(
                            &mut cols[1],
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&p.project).size(11.5).color(palette.fg),
                                    )
                                    .truncate(),
                                );
                            },
                            |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} ({})",
                                        format::format_usd(p.cost_usd),
                                        p.sessions
                                    ))
                                    .size(11.5)
                                    .color(palette.fg_soft),
                                );
                            },
                        );
                    }
                });
            }
        });
    });
}

fn stat_inline(ui: &mut Ui, palette: Palette, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(
            RichText::new(format!("{label}:"))
                .size(11.5)
                .color(palette.fg_faint),
        );
        ui.label(RichText::new(value).size(12.0).strong().color(palette.fg));
    });
}
