//! Local Insights view powered by `scriber 0.22` across all 24 agent harnesses and multi-host remotes.

use egui::{
    Color32, CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui, Vec2, containers::Sides,
};

use crate::models::{
    LocalHostUsage, LocalProjectCost, LocalToolUsage, LocalUsageReport, ProviderLocalUsage,
};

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
                        "scriber analytics across 24 local coding-agent harnesses (~/.scriber/index.db)",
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
                    "Local insights are disabled. Enable them above to index local CLI session logs via ~/.scriber/index.db.",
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
                widgets::throttled_spinner(ui);
                ui.label("Indexing local session history via scriber…");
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
        let tokens_str = if let Some(hit) = report.cache_hit_rate_pct() {
            format!(
                "{} in · {} out · {:.0}% cache hit",
                format::format_tokens(report.total_month_input_tokens),
                format::format_tokens(report.total_month_output_tokens),
                hit
            )
        } else {
            format!(
                "{} in / {} out",
                format::format_tokens(report.total_month_input_tokens),
                format::format_tokens(report.total_month_output_tokens)
            )
        };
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

            let has_highlights = report.cache_hit_rate_pct().is_some()
                || report.median_turn_duration_ms.is_some()
                || report.total_files_modified > 0
                || report.total_prs > 0
                || !report.top_tools.is_empty();
            if has_highlights {
                ui.add_space(10.0);
                render_efficiency_strip(
                    ui,
                    palette,
                    report.month_cache_summary().as_deref(),
                    report.median_turn_duration_ms,
                    report.total_files_modified,
                    report.total_prs,
                    &report.top_tools,
                );
            }
        });

        ui.add_space(12.0);

        if let Some(ref msg) = report.message
            && !report.providers.is_empty()
        {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(msg).size(12.0).color(palette.warn)).wrap());
            });
            ui.add_space(10.0);
        }

        if report.hosts.len() > 1
            || report
                .hosts
                .iter()
                .any(|h| !h.is_local || h.sync_error.is_some() || !h.warnings.is_empty())
        {
            render_hosts_card(ui, palette, &report.hosts);
            ui.add_space(12.0);
        }

        if report.providers.len() > 1 && !report.top_projects.is_empty() {
            render_combined_projects_card(ui, palette, &report.top_projects);
            ui.add_space(12.0);
        }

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
                "Note: Session transcripts are provider-level and span all accounts used on each host. Custom pricing in ~/.scriber/config.json and SSH remotes in ~/.scriber/remotes.json apply automatically.",
            )
            .size(11.0)
            .color(palette.fg_faint),
        );
    });

    action
}

trait CacheSummaryExt {
    fn month_cache_summary(&self) -> Option<String>;
}

impl CacheSummaryExt for LocalUsageReport {
    fn month_cache_summary(&self) -> Option<String> {
        let hit = self.cache_hit_rate_pct()?;
        Some(format!(
            "{:.0}% hit ({} read)",
            hit,
            format::format_tokens(self.total_month_cache_read_tokens)
        ))
    }
}

pub(crate) fn render_efficiency_strip(
    ui: &mut Ui,
    palette: Palette,
    cache_summary: Option<&str>,
    median_turn_ms: Option<f64>,
    files_modified: i64,
    pr_count: i64,
    top_tools: &[LocalToolUsage],
) {
    Frame::NONE
        .fill(palette.bg_elevated)
        .stroke(Stroke::new(1.0, palette.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    if let Some(cache) = cache_summary {
                        stat_inline(ui, palette, "Prompt Cache", cache);
                    }
                    if let Some(p50) = median_turn_ms {
                        stat_inline(
                            ui,
                            palette,
                            "Median Turn (p50)",
                            &format::format_duration_ms(p50),
                        );
                    }
                    if files_modified > 0 {
                        stat_inline(
                            ui,
                            palette,
                            "Files Edited",
                            &format::format_tokens(files_modified),
                        );
                    }
                    if pr_count > 0 {
                        stat_inline(ui, palette, "PRs Linked", &pr_count.to_string());
                    }
                });

                if !top_tools.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new("Capabilities:")
                                .size(11.0)
                                .color(palette.fg_faint),
                        );
                        for tool in top_tools.iter().take(5) {
                            Frame::NONE
                                .fill(palette.bg_card)
                                .stroke(Stroke::new(1.0, palette.border_subtle))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {}",
                                            tool.tool,
                                            format::format_tokens(tool.count)
                                        ))
                                        .size(10.5)
                                        .color(palette.fg_soft),
                                    );
                                });
                        }
                    });
                }
            });
        });
}

fn render_hosts_card(ui: &mut Ui, palette: Palette, hosts: &[LocalHostUsage]) {
    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new("Spend by Host")
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                },
                |ui| {
                    ui.label(
                        RichText::new("Multi-host Scriber index (~/.scriber/remotes.json)")
                            .size(11.0)
                            .color(palette.fg_faint),
                    );
                },
            );
            for h in hosts {
                let title = if h.is_local {
                    format!("{} (this device)", h.host)
                } else {
                    h.host.clone()
                };
                let synced = h
                    .last_sync_at
                    .map(|ts| format!(" · synced {}", format::format_ago(ts)))
                    .unwrap_or_default();
                let right = format!(
                    "Today {} · 7d {} · MTD {} ({} sess){synced}",
                    format::format_usd(h.today_cost_usd),
                    format::format_usd(h.week_cost_usd),
                    format::format_usd(h.month_cost_usd),
                    h.month_sessions
                );
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(title).size(12.0).strong().color(palette.fg),
                            )
                            .truncate(),
                        );
                    },
                    |ui| {
                        ui.label(RichText::new(right).size(11.5).color(palette.fg_soft));
                    },
                );
                if let Some(ref err) = h.sync_error {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Sync warning: {err}"))
                                .size(11.0)
                                .color(palette.warn),
                        )
                        .wrap(),
                    );
                } else if !h.warnings.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("Note: {}", h.warnings.join("; ")))
                                .size(11.0)
                                .color(palette.fg_faint),
                        )
                        .wrap(),
                    );
                }
            }
        });
    });
}

fn render_combined_projects_card(ui: &mut Ui, palette: Palette, projects: &[LocalProjectCost]) {
    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new("Top Projects Across Harnesses")
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                },
                |ui| {
                    ui.label(
                        RichText::new("Canonical git repos · worktrees rolled up")
                            .size(11.0)
                            .color(palette.fg_faint),
                    );
                },
            );
            for p in projects {
                let label = format_project_label(p);
                let right = if p.providers.len() > 1 {
                    format!(
                        "{} · {} sess · {} harnesses",
                        format::format_usd(p.cost_usd),
                        p.sessions,
                        p.providers.len()
                    )
                } else {
                    format!("{} · {} sess", format::format_usd(p.cost_usd), p.sessions)
                };
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(label).size(12.0).color(palette.fg))
                                .truncate(),
                        );
                    },
                    |ui| {
                        ui.label(RichText::new(right).size(11.5).color(palette.fg_soft));
                    },
                );
            }
        });
    });
}

pub(crate) fn format_project_label(p: &LocalProjectCost) -> String {
    if p.worktree_count > 0 {
        format!("{} (+{} wt)", p.project, p.worktree_count)
    } else {
        p.project.clone()
    }
}

fn extra_harness_accent(source_id: &str, is_dark: bool) -> (Color32, &'static str) {
    match source_id {
        "cursor" => (
            if is_dark {
                Color32::from_rgb(138, 180, 248)
            } else {
                Color32::from_rgb(37, 99, 235)
            },
            "CR",
        ),
        "goose" => (
            if is_dark {
                Color32::from_rgb(245, 169, 127)
            } else {
                Color32::from_rgb(194, 65, 12)
            },
            "GS",
        ),
        "zed" => (
            if is_dark {
                Color32::from_rgb(96, 165, 250)
            } else {
                Color32::from_rgb(29, 78, 216)
            },
            "ZD",
        ),
        "kilo" => (
            if is_dark {
                Color32::from_rgb(250, 204, 21)
            } else {
                Color32::from_rgb(161, 98, 7)
            },
            "KL",
        ),
        "droid" => (
            if is_dark {
                Color32::from_rgb(167, 139, 250)
            } else {
                Color32::from_rgb(109, 40, 217)
            },
            "DR",
        ),
        "kiro" => (
            if is_dark {
                Color32::from_rgb(192, 132, 252)
            } else {
                Color32::from_rgb(126, 34, 206)
            },
            "KR",
        ),
        "vibe" => (
            if is_dark {
                Color32::from_rgb(251, 146, 60)
            } else {
                Color32::from_rgb(234, 88, 12)
            },
            "VB",
        ),
        "crush" => (
            if is_dark {
                Color32::from_rgb(244, 114, 182)
            } else {
                Color32::from_rgb(190, 24, 93)
            },
            "CH",
        ),
        "openhands" => (
            if is_dark {
                Color32::from_rgb(52, 211, 153)
            } else {
                Color32::from_rgb(4, 120, 87)
            },
            "OH",
        ),
        "qwen" => (
            if is_dark {
                Color32::from_rgb(167, 139, 250)
            } else {
                Color32::from_rgb(109, 40, 217)
            },
            "QW",
        ),
        "continue" => (
            if is_dark {
                Color32::from_rgb(56, 189, 248)
            } else {
                Color32::from_rgb(3, 105, 161)
            },
            "CN",
        ),
        "aider" => (
            if is_dark {
                Color32::from_rgb(74, 222, 128)
            } else {
                Color32::from_rgb(21, 128, 61)
            },
            "AD",
        ),
        _ => (
            if is_dark {
                Color32::from_rgb(148, 163, 184)
            } else {
                Color32::from_rgb(71, 85, 105)
            },
            "AI",
        ),
    }
}

fn render_provider_insights_card(ui: &mut Ui, palette: Palette, usage: &ProviderLocalUsage) {
    let accent = match usage.provider {
        Some(kind) => provider_accent_for_theme(kind, palette.is_dark),
        None => extra_harness_accent(&usage.source_id, palette.is_dark).0,
    };
    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;

            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        match usage.provider {
                            Some(kind) => widgets::provider_badge(ui, kind, false),
                            None => {
                                let (_, code) =
                                    extra_harness_accent(&usage.source_id, palette.is_dark);
                                widgets::monogram_badge(ui, code, accent, false);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.label(
                                RichText::new(&usage.display_name)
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
                if let Some(hit) = usage.cache_hit_rate_pct() {
                    stat_inline(
                        ui,
                        palette,
                        "Cache",
                        &format!(
                            "{:.0}% hit ({} read)",
                            hit,
                            format::format_tokens(usage.month_cache_read_tokens)
                        ),
                    );
                }
                if let Some(p50) = usage.median_turn_duration_ms {
                    stat_inline(ui, palette, "p50 Turn", &format::format_duration_ms(p50));
                }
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
                        let label = format_project_label(p);
                        Sides::new().shrink_left().show(
                            &mut cols[1],
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(label).size(11.5).color(palette.fg),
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
