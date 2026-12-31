//! Dedicated Account Detail & Insights page.
//!
//! Reached by clicking any account card on the Dashboard or any account row in
//! Accounts (outside drag handles and action buttons). Displays full live
//! quotas, error diagnostics (with copyable raw error), `scriber` local usage
//! insights (KPIs, 14-day daily chart, top models & projects), and configuration.

use egui::{
    CornerRadius, Frame, Margin, RichText, ScrollArea, Sense, Stroke, Ui, Vec2, containers::Sides,
};

use crate::models::{
    AWS_COST_PER_REQUEST_USD, AccountView, AppSettings, AwsCostFilter, LocalUsageReport,
    ProviderCategory, ProviderKind, ProviderLocalUsage, RefreshPolicy, SecretStorageMode,
    SnapshotStatus, UsageSnapshot, estimate_aws_monthly_cost,
};

use super::{
    format, provider_icons,
    theme::{Palette, provider_accent_for_theme},
    widgets,
};

pub(crate) enum DetailAction {
    Back,
    RefreshAccount(String),
    EditAccount(String),
    ReauthAccount(String),
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_account_detail(
    ui: &mut Ui,
    palette: Palette,
    account: &AccountView,
    snapshot: Option<&UsageSnapshot>,
    local_usage: Option<&LocalUsageReport>,
    settings: &AppSettings,
    back_label: &str,
    multi_account_provider: bool,
    is_fetching: bool,
) -> Option<DetailAction> {
    let mut action = None;

    // 1. Top action bar (← Back breadcrumb on left, [Re-auth] [Fetch] [Edit] on right)
    let mut back_clicked = false;
    let is_errored = snapshot.is_some_and(|s| s.status == SnapshotStatus::Error);
    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if widgets::subtle_button(ui, palette, &format!("← {back_label}"), true)
                    .on_hover_text("Return to previous view (Esc)")
                    .clicked()
                {
                    back_clicked = true;
                }
                ui.label(
                    RichText::new(format!("›  {}", account.label))
                        .size(12.5)
                        .color(palette.fg_soft),
                );
            });
        },
        |ui| {
            // Sides right slot is RTL, so add rightmost button first to render
            // visually left-to-right as: [Re-auth] [Fetch] [Edit].
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                if widgets::subtle_button(ui, palette, "Edit", true).clicked() {
                    action = Some(DetailAction::EditAccount(account.id.clone()));
                }
                let fetch_label = if is_fetching {
                    "Fetching…"
                } else if account.provider.is_billable() {
                    "Fetch AWS ($0.01+)"
                } else {
                    "Fetch Now"
                };
                let fetch_btn = egui::Button::new(RichText::new(fetch_label).size(12.0).color(
                    if account.provider.is_billable() {
                        palette.warn
                    } else {
                        palette.fg
                    },
                ))
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(7));
                let fetch_resp = ui
                    .add_enabled(!is_fetching && account.enabled, fetch_btn)
                    .on_disabled_hover_text(if !account.enabled {
                        "Enable this account in Accounts or Edit to fetch live usage"
                    } else {
                        "Fetch already in progress"
                    });
                if fetch_resp.clicked() {
                    action = Some(DetailAction::RefreshAccount(account.id.clone()));
                }
                if account.can_reauth() {
                    // Only emphasize Re-auth as a primary CTA when the account has an error;
                    // keep it subtle on healthy accounts so it doesn't signal a problem.
                    let reauth_resp = if is_errored {
                        widgets::primary_button(ui, palette, "Re-auth")
                    } else {
                        widgets::subtle_button(ui, palette, "Re-auth", true)
                    }
                    .on_hover_text("Re-authenticate in place via provider CLI");
                    if reauth_resp.clicked() {
                        action = Some(DetailAction::ReauthAccount(account.id.clone()));
                    }
                }
            });
        },
    );
    if back_clicked {
        action = Some(DetailAction::Back);
    }

    ui.add_space(12.0);

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;

            // 2. Hero identity card
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let (badge_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
                            provider_icons::paint_provider_badge(
                                ui,
                                account.provider,
                                badge_rect,
                                CornerRadius::same(11),
                            );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let badge_reserve = snapshot
                                        .and_then(|s| s.subscription.as_ref())
                                        .map_or(0.0, |sub| {
                                            ui.painter()
                                                .layout_no_wrap(
                                                    sub.plan_label.clone(),
                                                    egui::FontId::proportional(11.0),
                                                    palette.accent,
                                                )
                                                .size()
                                                .x
                                                + 20.0
                                        });
                                    let label_max_w =
                                        (ui.available_width() - badge_reserve).max(60.0);
                                    ui.scope(|ui| {
                                        ui.set_max_width(label_max_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&account.label)
                                                    .size(19.0)
                                                    .strong()
                                                    .color(palette.fg),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    if let Some(sub) =
                                        snapshot.and_then(|s| s.subscription.as_ref())
                                    {
                                        Frame::NONE
                                            .fill(palette.accent_soft)
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(6, 2))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(&sub.plan_label)
                                                        .size(11.0)
                                                        .strong()
                                                        .color(palette.accent),
                                                );
                                            });
                                    }
                                });

                                let mut parts = vec![account.provider.display_name().to_string()];
                                if let Some(email) = account
                                    .email
                                    .as_deref()
                                    .or_else(|| snapshot.and_then(|s| s.email.as_deref()))
                                {
                                    parts.push(email.to_string());
                                }
                                if let Some(snap) = snapshot {
                                    if snap.status == SnapshotStatus::ManualPending {
                                        parts.push("Not fetched yet".to_string());
                                    } else {
                                        parts.push(format!(
                                            "Updated {}",
                                            format::format_ago(snap.fetched_at)
                                        ));
                                    }
                                } else if !account.enabled {
                                    parts.push("Disabled".to_string());
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(parts.join(" · "))
                                            .size(12.0)
                                            .color(palette.fg_soft),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                    },
                    |ui| {
                        if let Some(snap) = snapshot {
                            widgets::status_pill(ui, palette, snap.status, false);
                        } else if !account.enabled {
                            Frame::NONE
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0, palette.border))
                                .corner_radius(CornerRadius::same(11))
                                .inner_margin(Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Disabled")
                                            .size(11.0)
                                            .color(palette.fg_faint),
                                    );
                                });
                        }
                    },
                );
            });

            // 3. Error / Status diagnostics callout (full technical detail + Copy Error)
            if let Some(snap) = snapshot
                && let Some(raw_msg) = snap.message.as_deref().filter(|m| !m.trim().is_empty())
            {
                let is_err = snap.status == SnapshotStatus::Error;
                let is_stale = snap.status == SnapshotStatus::Stale;
                let (fg, bg, title) = if is_err {
                    (palette.crit, palette.crit_bg, "Error Diagnostics")
                } else if is_stale {
                    (palette.warn, palette.warn_bg, "Stale Snapshot Notice")
                } else if snap.status == SnapshotStatus::ManualPending {
                    (palette.info, palette.info_bg, "Manual Fetch Policy")
                } else {
                    (palette.fg_soft, palette.bg_elevated, "Status Note")
                };

                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(
                        1.0,
                        egui::Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 100),
                    ))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            Sides::new().shrink_left().show(
                                ui,
                                |ui| {
                                    ui.label(RichText::new(title).size(13.0).strong().color(fg));
                                },
                                |ui| {
                                    if (is_err || is_stale)
                                        && widgets::subtle_button(ui, palette, "Copy Error", true)
                                            .clicked()
                                    {
                                        ui.ctx().copy_text(raw_msg.to_string());
                                    }
                                },
                            );

                            if is_err || is_stale {
                                let concise = format::concise_error_message(raw_msg);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&concise).size(12.5).strong().color(fg),
                                    )
                                    .wrap(),
                                );
                                if concise != raw_msg {
                                    Frame::NONE
                                        .fill(palette.bg_root)
                                        .stroke(Stroke::new(1.0, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(7))
                                        .inner_margin(Margin::same(9))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(raw_msg)
                                                        .size(11.0)
                                                        .monospace()
                                                        .color(palette.fg),
                                                )
                                                .selectable(true)
                                                .wrap(),
                                            );
                                        });
                                }
                            } else {
                                ui.add(
                                    egui::Label::new(RichText::new(raw_msg).size(12.5).color(fg))
                                        .wrap(),
                                );
                            }
                        });
                    });
            }

            // 4. Live Quotas & Spend buckets
            let buckets = snapshot.map(format::display_buckets).unwrap_or_default();
            if !buckets.is_empty() {
                widgets::card_frame(palette).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 11.0;
                        ui.label(
                            RichText::new("Live Quotas & Spend")
                                .size(14.5)
                                .strong()
                                .color(palette.fg),
                        );
                        for bucket in &buckets {
                            widgets::quota_bucket_row(ui, palette, bucket, false);
                        }
                    });
                });
            }

            // 5. Local Usage Insights for this provider (strictly gated on `settings.local_insights`)
            let provider_usage = if settings.local_insights {
                local_usage
                    .filter(|r| r.available)
                    .and_then(|r| r.providers.iter().find(|p| p.provider == Some(account.provider)))
            } else {
                None
            };

            if let Some(usage) = provider_usage {
                render_provider_insights_section(ui, palette, usage, multi_account_provider);
            } else if supports_scriber_insights(account.provider) {
                widgets::card_frame(palette).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(
                            RichText::new("Local Usage Insights")
                                .size(14.5)
                                .strong()
                                .color(palette.fg),
                        );
                        let msg = if !settings.local_insights {
                            "Local insights are turned off. Enable them in Settings → Appearance or the Local Insights tab.".to_string()
                        } else if local_usage.is_none() {
                            "Indexing local session logs…".to_string()
                        } else {
                            format!(
                                "No local {} session activity recorded this month.",
                                account.provider.display_name()
                            )
                        };
                        ui.label(RichText::new(msg).size(12.0).color(palette.fg_soft));
                    });
                });
            }

            // 6. Account Configuration Summary
            render_config_summary_card(ui, palette, account, settings);
        });

    action
}

fn supports_scriber_insights(provider: ProviderKind) -> bool {
    provider.is_local_harness()
        || matches!(
            provider,
            ProviderKind::ClaudeCode
                | ProviderKind::Codex
                | ProviderKind::Antigravity
                | ProviderKind::Copilot
        )
}

fn render_provider_insights_section(
    ui: &mut Ui,
    palette: Palette,
    usage: &ProviderLocalUsage,
    multi_account_provider: bool,
) {
    let accent = usage
        .provider
        .map(|p| provider_accent_for_theme(p, palette.is_dark))
        .unwrap_or(palette.accent);

    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.label(
                RichText::new("Local Usage Insights")
                    .size(16.0)
                    .strong()
                    .color(palette.fg),
            );
        },
        |ui| {
            let note = if multi_account_provider {
                format!(
                    "API-equivalent · all {} accounts on this machine",
                    usage.display_name
                )
            } else {
                "API-equivalent · local session logs on this machine".to_string()
            };
            ui.label(RichText::new(note).size(11.5).color(palette.fg_faint));
        },
    );

    let today_str = format::format_usd(usage.today_cost_usd);
    let today_sub = format!(
        "{} session{} today",
        usage.today_sessions,
        if usage.today_sessions == 1 { "" } else { "s" }
    );
    let week_str = format::format_usd(usage.week_cost_usd);
    let mtd_str = format::format_usd(usage.month_cost_usd);
    let tokens_sub = if let Some(hit) = usage.cache_hit_rate_pct() {
        format!(
            "{} in · {} out · {:.0}% cache hit",
            format::format_tokens(usage.month_input_tokens),
            format::format_tokens(usage.month_output_tokens),
            hit
        )
    } else {
        format!(
            "{} in / {} out",
            format::format_tokens(usage.month_input_tokens),
            format::format_tokens(usage.month_output_tokens)
        )
    };
    let proj_str = usage
        .projected_month_cost_usd
        .map(format::format_usd)
        .unwrap_or_else(|| "—".to_string());

    if ui.available_width() >= 680.0 {
        ui.columns(4, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Today",
                &today_str,
                &today_sub,
                palette.ember,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                "Last 7 Days",
                &week_str,
                "Rolling 7d spend",
                palette.accent,
            );
            widgets::kpi_card(
                &mut cols[2],
                palette,
                "Month-to-Date",
                &mtd_str,
                &tokens_sub,
                palette.ok,
            );
            widgets::kpi_card(
                &mut cols[3],
                palette,
                "Projected Month",
                &proj_str,
                "Linear pace estimate",
                palette.info,
            );
        });
    } else {
        ui.columns(2, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Today",
                &today_str,
                &today_sub,
                palette.ember,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                "Last 7 Days",
                &week_str,
                "Rolling 7d spend",
                palette.accent,
            );
        });
        ui.columns(2, |cols| {
            widgets::kpi_card(
                &mut cols[0],
                palette,
                "Month-to-Date",
                &mtd_str,
                &tokens_sub,
                palette.ok,
            );
            widgets::kpi_card(
                &mut cols[1],
                palette,
                "Projected Month",
                &proj_str,
                "Linear pace estimate",
                palette.info,
            );
        });
    }

    let cache_summary = usage.cache_hit_rate_pct().map(|hit| {
        format!(
            "{:.0}% hit ({} read)",
            hit,
            format::format_tokens(usage.month_cache_read_tokens)
        )
    });
    let has_efficiency = cache_summary.is_some()
        || usage.median_turn_duration_ms.is_some()
        || usage.files_modified_count > 0
        || usage.pr_count > 0
        || !usage.top_tools.is_empty();

    // 14-day daily spend bar chart + efficiency highlights
    if !usage.daily.is_empty() || has_efficiency {
        widgets::card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !usage.daily.is_empty() {
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.label(
                            RichText::new("14-Day Daily Spend")
                                .size(14.0)
                                .strong()
                                .color(palette.fg),
                        );
                    },
                    |ui| {
                        if let Some(top) = &usage.top_model {
                            ui.label(
                                RichText::new(format!("Top model: {top}"))
                                    .size(11.5)
                                    .color(palette.fg_soft),
                            );
                        }
                    },
                );
                ui.add_space(8.0);
                widgets::daily_bar_chart(ui, palette, &usage.daily, 138.0, accent);
            }
            if has_efficiency {
                if !usage.daily.is_empty() {
                    ui.add_space(10.0);
                }
                super::insights_view::render_efficiency_strip(
                    ui,
                    palette,
                    cache_summary.as_deref(),
                    usage.median_turn_duration_ms,
                    usage.files_modified_count,
                    usage.pr_count,
                    &usage.top_tools,
                );
            }
        });
    }

    // Top Models & Top Projects breakdown
    if !usage.model_distribution.is_empty() || !usage.top_projects.is_empty() {
        let render_models = |ui: &mut Ui| {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.label(
                        RichText::new("Top Models")
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                    if usage.model_distribution.is_empty() {
                        ui.label(
                            RichText::new("No model data yet.")
                                .size(12.0)
                                .color(palette.fg_faint),
                        );
                    } else {
                        let max_cost = usage
                            .model_distribution
                            .iter()
                            .map(|m| m.cost_usd)
                            .fold(0.01_f64, f64::max);
                        for m in &usage.model_distribution {
                            render_ranked_bar_row(
                                ui,
                                palette,
                                &m.model,
                                &format!(
                                    "{} · {} sess",
                                    format::format_usd(m.cost_usd),
                                    m.sessions
                                ),
                                (m.cost_usd / max_cost) as f32,
                                accent,
                            );
                        }
                    }
                });
            });
        };

        let render_projects = |ui: &mut Ui| {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.label(
                        RichText::new("Top Projects")
                            .size(14.0)
                            .strong()
                            .color(palette.fg),
                    );
                    if usage.top_projects.is_empty() {
                        ui.label(
                            RichText::new("No project data yet.")
                                .size(12.0)
                                .color(palette.fg_faint),
                        );
                    } else {
                        let max_cost = usage
                            .top_projects
                            .iter()
                            .map(|p| p.cost_usd)
                            .fold(0.01_f64, f64::max);
                        for p in &usage.top_projects {
                            let label = super::insights_view::format_project_label(p);
                            render_ranked_bar_row(
                                ui,
                                palette,
                                &label,
                                &format!(
                                    "{} · {} sess",
                                    format::format_usd(p.cost_usd),
                                    p.sessions
                                ),
                                (p.cost_usd / max_cost) as f32,
                                palette.accent,
                            );
                        }
                    }
                });
            });
        };

        if ui.available_width() >= 640.0 {
            ui.columns(2, |cols| {
                render_models(&mut cols[0]);
                render_projects(&mut cols[1]);
            });
        } else {
            render_models(ui);
            render_projects(ui);
        }
    }
}

fn render_ranked_bar_row(
    ui: &mut Ui,
    palette: Palette,
    label: &str,
    meta: &str,
    fraction: f32,
    color: egui::Color32,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(label).size(12.0).color(palette.fg)).truncate(),
                );
            },
            |ui| {
                ui.label(RichText::new(meta).size(11.5).color(palette.fg_soft));
            },
        );
        let w = ui.available_width().max(40.0);
        widgets::micro_progress_bar(ui, palette, fraction.clamp(0.0, 1.0), color, w);
    });
}

fn render_config_summary_card(
    ui: &mut Ui,
    palette: Palette,
    account: &AccountView,
    settings: &AppSettings,
) {
    widgets::card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            ui.label(
                RichText::new("Configuration")
                    .size(14.5)
                    .strong()
                    .color(palette.fg),
            );

            let category_str = match account.provider.category() {
                ProviderCategory::QuotaHarness => "Quota Harness",
                ProviderCategory::CloudAndApi => "Cloud & API",
                ProviderCategory::LocalHarness => "Local Harness",
            };
            kv_row(
                ui,
                palette,
                "Provider",
                &format!("{} ({category_str})", account.provider.display_name()),
            );

            let refresh_val = if account.provider.is_billable() {
                let eff = account
                    .provider
                    .effective_refresh_policy(account.refresh_policy, settings);
                let extra = account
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
                let per_fetch = 1 + extra;
                let cost_note = match eff {
                    RefreshPolicy::ManualOnly | RefreshPolicy::Inherit => {
                        format!(
                            "$0.00/mo auto (${:.2}/fetch)",
                            f64::from(per_fetch) * AWS_COST_PER_REQUEST_USD
                        )
                    }
                    RefreshPolicy::Interval { .. } => {
                        let (reqs, usd) = estimate_aws_monthly_cost(eff, per_fetch);
                        format!("~${usd:.2}/mo (~{reqs} req/mo)")
                    }
                };
                if account.refresh_policy == RefreshPolicy::Inherit {
                    format!(
                        "Default ({}) · {cost_note}",
                        settings.aws_default_policy.label()
                    )
                } else {
                    format!("{} · {cost_note}", account.refresh_policy.label())
                }
            } else {
                account.refresh_policy.label()
            };
            kv_row(ui, palette, "Refresh Schedule", &refresh_val);

            let notif_val = if !settings.notifications_enabled {
                "Off globally (Settings)".to_string()
            } else if !account.notifications.enabled {
                "Disabled for this account".to_string()
            } else {
                let default_thr = account
                    .notifications
                    .default_threshold_used_pct
                    .unwrap_or(settings.default_notification_threshold_pct)
                    .round() as u32;
                let reset_note =
                    if settings.notify_on_resets && account.notifications.notify_on_reset {
                        "resets on"
                    } else {
                        "resets off"
                    };
                if account.notifications.bucket_rules.is_empty() {
                    format!("On · inherits ≥{default_thr}% used · {reset_note}")
                } else {
                    let parts: Vec<String> = account
                        .notifications
                        .bucket_rules
                        .iter()
                        .map(|r| {
                            if r.enabled {
                                format!("{} ≥{:.0}%", r.label, r.threshold_used_pct)
                            } else {
                                format!("{}: muted", r.label)
                            }
                        })
                        .collect();
                    format!(
                        "On · {} (others ≥{default_thr}%) · {reset_note}",
                        parts.join(", ")
                    )
                }
            };
            kv_row(ui, palette, "Notifications", &notif_val);

            if let Some(profile) = &account.aws_profile {
                kv_row(ui, palette, "AWS Profile", profile);
            }
            if let Some(region) = &account.aws_region {
                kv_row(ui, palette, "AWS Region", region);
            }
            if let Some(budget) = account
                .aws_monthly_budget_usd
                .or(account.monthly_budget_usd)
            {
                kv_row(ui, palette, "Monthly Budget", &format::format_usd(budget));
            }
            if account.has_secret {
                let storage = match account.secret_storage {
                    SecretStorageMode::Keyring => "OS Keyring Vault",
                    SecretStorageMode::Plaintext => "Plaintext (SQLite)",
                };
                kv_row(ui, palette, "Credential Storage", storage);
            }
            if let Some(dir) = &account.config_dir {
                kv_row(ui, palette, "Isolated CLI Directory", dir);
            }
        });
    });
}

fn kv_row(ui: &mut Ui, palette: Palette, key: &str, value: &str) {
    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.label(RichText::new(key).size(12.0).color(palette.fg_soft));
        },
        |ui| {
            ui.add(egui::Label::new(RichText::new(value).size(12.0).color(palette.fg)).truncate());
        },
    );
}
