//! Headless egui geometry & layout regression tests.
//!
//! Renders real Burnrate views and widgets across narrow, desktop, dark, and
//! light viewports using `egui::Context::run_ui` (settled over multiple frames)
//! and inspects the emitted `epaint::Shape` bounding boxes to guarantee:
//! - Zero overlapping text elements anywhere on screen
//! - Zero horizontal overflow past the viewport edge
//! - Compact, non-stretching `status_pill` widgets inside `Sides`
//! - Disjoint 2-column / 1-column Dashboard card geometry
//! - Concise user-facing errors on cards, with full technical details inside
//!   the expanded HUD card and Account Edit modal.

use std::collections::HashSet;

use chrono::{Duration, Utc};
use egui::{
    CornerRadius, Frame, FullOutput, Margin, Pos2, RawInput, Rect, RichText, Shape, Stroke, Vec2,
    containers::Sides,
};

use crate::models::{
    AccountView, AppSettings, AwsApiUsageStats, LocalDailyUsage, LocalModelUsage, LocalProjectCost,
    LocalToolUsage, LocalUsageReport, ProviderKind, ProviderLocalUsage, RefreshPolicy,
    SecretStorageMode, SnapshotStatus, SubscriptionPlan, SubscriptionSnapshot, UsageBucketSnapshot,
    UsageSnapshot,
};

use super::{
    account_detail_view,
    accounts_view::{self, AccountEditorState, ActiveLoginUi},
    dashboard::{self, DashboardFilter},
    hud, insights_view,
    settings_view::{self, AgentIntegrationUiState, UpdateUiState},
    theme::{self, Palette},
    widgets,
};

const RAW_CLAUDE_OAUTH_ERROR: &str = r#"Claude Code OAuth token refresh failed: Claude OAuth token refresh error (400 Bad Request): {"error": "invalid_grant", "error_description": "Refresh token expired"}. Run `claude auth login` to refresh Claude Code authentication."#;

#[derive(Debug, Clone)]
struct PaintedText {
    text: String,
    rect: Rect,
    visible_rect: Rect,
}

/// Runs `draw` across 3 frames in a headless egui context so `Sides`,
/// `ScrollArea`, and widget sizing caches fully settle, then returns the final
/// `FullOutput`.
fn render_settled(
    width: f32,
    height: f32,
    dark: bool,
    mut draw: impl FnMut(&mut egui::Ui, Palette),
) -> FullOutput {
    let ctx = egui::Context::default();
    theme::install_system_fonts(&ctx);
    let palette = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    theme::apply_theme(&ctx, palette);

    let mut output = FullOutput::default();
    for frame_idx in 0..3 {
        output.textures_delta.clear();
        let raw_input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
            time: Some(frame_idx as f64 * 0.016),
            ..Default::default()
        };
        output = ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default()
                .frame(
                    Frame::NONE
                        .fill(palette.bg_root)
                        .inner_margin(Margin::same(16)),
                )
                .show(ui, |ui| {
                    draw(ui, palette);
                });
        });
    }
    output.textures_delta.clear();
    output
}

/// Variant without outer CentralPanel padding, for exact-sized widgets or the
/// 380px HUD viewport which draws its own root frame.
fn render_settled_raw(
    width: f32,
    height: f32,
    dark: bool,
    mut draw: impl FnMut(&mut egui::Ui, Palette),
) -> FullOutput {
    let ctx = egui::Context::default();
    let palette = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    theme::apply_theme(&ctx, palette);

    let mut output = FullOutput::default();
    for frame_idx in 0..3 {
        output.textures_delta.clear();
        let raw_input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height))),
            time: Some(frame_idx as f64 * 0.016),
            ..Default::default()
        };
        output = ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default()
                .frame(Frame::NONE)
                .show(ui, |ui| {
                    draw(ui, palette);
                });
        });
    }
    output.textures_delta.clear();
    output
}

fn collect_shapes_recursive(shape: &Shape, clip_rect: Rect, out: &mut Vec<PaintedText>) {
    match shape {
        Shape::Text(text_shape) => {
            let text = text_shape.galley.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let rect = text_shape.visual_bounding_rect();
            let visible_rect = rect.intersect(clip_rect);
            if visible_rect.width() > 1.0 && visible_rect.height() > 1.0 {
                out.push(PaintedText {
                    text,
                    rect,
                    visible_rect,
                });
            }
        }
        Shape::Vec(children) => {
            for child in children {
                collect_shapes_recursive(child, clip_rect, out);
            }
        }
        _ => {}
    }
}

fn collect_visible_text(output: &FullOutput) -> Vec<PaintedText> {
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        collect_shapes_recursive(&clipped.shape, clipped.clip_rect, &mut texts);
    }
    texts
}

/// Asserts that no two visible text elements intersect by more than 2px in both
/// dimensions (catches `status_pill` header collisions, bucket label/value
/// overlaps, and broken horizontal layouts).
fn assert_no_overlapping_text(output: &FullOutput, label: &str) {
    let texts = collect_visible_text(output);
    assert!(
        !texts.is_empty(),
        "[{label}] expected painted text shapes, found none"
    );

    let mut violations = Vec::new();
    for i in 0..texts.len() {
        for j in (i + 1)..texts.len() {
            let a = &texts[i];
            let b = &texts[j];
            let inter = a.visible_rect.intersect(b.visible_rect);
            if inter.width() > 2.0 && inter.height() > 2.0 {
                violations.push(format!(
                    "  - {:?} ({:?}) overlaps {:?} ({:?}) by {:.1}x{:.1}px",
                    a.text,
                    a.visible_rect,
                    b.text,
                    b.visible_rect,
                    inter.width(),
                    inter.height()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "[{label}] detected {} overlapping text pair(s):\n{}",
        violations.len(),
        violations.join("\n")
    );
}

/// Asserts that no visible text overflows past the left or right edge of the
/// viewport (catches cards or buttons spilling off-screen horizontally).
fn assert_no_horizontal_overflow(output: &FullOutput, viewport_width: f32, label: &str) {
    let texts = collect_visible_text(output);
    let mut overflows = Vec::new();
    for item in &texts {
        if item.rect.left() < -2.0 || item.rect.right() > viewport_width + 2.0 {
            overflows.push(format!(
                "  - {:?} has x=[{:.1}, {:.1}] outside viewport [0, {:.1}]",
                item.text,
                item.rect.left(),
                item.rect.right(),
                viewport_width
            ));
        }
    }

    assert!(
        overflows.is_empty(),
        "[{label}] detected {} horizontal text overflow(s):\n{}",
        overflows.len(),
        overflows.join("\n")
    );
}

fn all_visible_text_joined(output: &FullOutput) -> String {
    collect_visible_text(output)
        .into_iter()
        .map(|t| t.text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn sample_accounts_and_snapshots() -> (Vec<AccountView>, Vec<UsageSnapshot>) {
    let now = Utc::now();

    let make_acc =
        |id: &str, provider: ProviderKind, label: &str, email: Option<&str>| AccountView {
            id: id.to_string(),
            provider,
            label: label.to_string(),
            enabled: true,
            auto_detected: true,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Keyring,
            has_secret: true,
            email: email.map(str::to_string),
            config_dir: None,
            aws_profile: (provider == ProviderKind::Aws).then(|| "prod".to_string()),
            aws_region: (provider == ProviderKind::Aws).then(|| "us-east-1".to_string()),
            aws_monthly_budget_usd: (provider == ProviderKind::Aws).then_some(500.0),
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: if provider == ProviderKind::Aws {
                RefreshPolicy::ManualOnly
            } else {
                RefreshPolicy::Inherit
            },
            monthly_budget_usd: None,
            notifications: Default::default(),
            created_at: now,
            updated_at: now,
        };

    let accounts = vec![
        make_acc(
            "codex-1",
            ProviderKind::Codex,
            "Codex",
            Some("brink.james@gmail.com"),
        ),
        make_acc(
            "claude-1",
            ProviderKind::ClaudeCode,
            "Claude",
            Some("brink.james@gmail.com"),
        ),
        make_acc(
            "claude-2",
            ProviderKind::ClaudeCode,
            "Claude Secondary",
            Some("dev.urandom.io@gmail.com"),
        ),
        make_acc("openrouter-1", ProviderKind::OpenRouter, "OpenRouter", None),
        make_acc(
            "antigravity-1",
            ProviderKind::Antigravity,
            "Antigravity",
            Some("dev.urandom.io@gmail.com"),
        ),
        make_acc("runpod-1", ProviderKind::Runpod, "Runpod", None),
        make_acc("aws-1", ProviderKind::Aws, "AWS Prod", None),
        make_acc("pi-1", ProviderKind::Pi, "Pi", None),
    ];

    let snapshots = vec![
        UsageSnapshot {
            account_id: "codex-1".to_string(),
            provider: ProviderKind::Codex,
            label: "Codex".to_string(),
            status: SnapshotStatus::Healthy,
            email: Some("brink.james@gmail.com".to_string()),
            subscription: Some(SubscriptionSnapshot {
                banked_resets: None,
                plan: SubscriptionPlan::Pro,
                plan_label: "Pro".to_string(),
                rate_limit_tier: None,
                extra_usage_enabled: None,
                source: "codex".to_string(),
            }),
            usage_buckets: vec![UsageBucketSnapshot {
                id: "weekly".to_string(),
                label: "Weekly".to_string(),
                window: Some("weekly".to_string()),
                used: 29.0,
                limit: Some(100.0),
                remaining: Some(71.0),
                unit: "%".to_string(),
                reset_at: Some(now + Duration::days(5) + Duration::hours(13)),
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: None,
            fetched_at: now - Duration::minutes(2),
        },
        UsageSnapshot {
            account_id: "claude-1".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude".to_string(),
            status: SnapshotStatus::Error,
            email: Some("brink.james@gmail.com".to_string()),
            subscription: None,
            usage_buckets: vec![],
            quota: None,
            message: Some(RAW_CLAUDE_OAUTH_ERROR.to_string()),
            fetched_at: now,
        },
        UsageSnapshot {
            account_id: "claude-2".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude Secondary".to_string(),
            status: SnapshotStatus::Error,
            email: Some("dev.urandom.io@gmail.com".to_string()),
            subscription: None,
            usage_buckets: vec![],
            quota: None,
            message: Some(RAW_CLAUDE_OAUTH_ERROR.to_string()),
            fetched_at: now,
        },
        UsageSnapshot {
            account_id: "openrouter-1".to_string(),
            provider: ProviderKind::OpenRouter,
            label: "OpenRouter".to_string(),
            status: SnapshotStatus::Exhausted,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "credits".to_string(),
                label: "Credits".to_string(),
                window: None,
                used: 145.20,
                limit: Some(145.0),
                remaining: Some(0.0),
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Exhausted,
            }],
            quota: None,
            message: None,
            fetched_at: now - Duration::minutes(2),
        },
        UsageSnapshot {
            account_id: "antigravity-1".to_string(),
            provider: ProviderKind::Antigravity,
            label: "Antigravity".to_string(),
            status: SnapshotStatus::Healthy,
            email: Some("dev.urandom.io@gmail.com".to_string()),
            subscription: Some(SubscriptionSnapshot {
                banked_resets: None,
                plan: SubscriptionPlan::Max,
                plan_label: "Ultra".to_string(),
                rate_limit_tier: None,
                extra_usage_enabled: None,
                source: "agy".to_string(),
            }),
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "flash".to_string(),
                    label: "Gemini 3 Flash".to_string(),
                    window: None,
                    used: 20.0,
                    limit: Some(100.0),
                    remaining: Some(80.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::hours(3)),
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "pro".to_string(),
                    label: "Gemini 3.1 Pro (High)".to_string(),
                    window: None,
                    used: 60.0,
                    limit: Some(100.0),
                    remaining: Some(40.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::hours(3)),
                    status: SnapshotStatus::Warning,
                },
            ],
            quota: None,
            message: None,
            fetched_at: now - Duration::minutes(1),
        },
        UsageSnapshot {
            account_id: "runpod-1".to_string(),
            provider: ProviderKind::Runpod,
            label: "Runpod".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "balance".to_string(),
                    label: "Balance".to_string(),
                    window: None,
                    used: 0.0,
                    limit: None,
                    remaining: Some(89.88),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "burn".to_string(),
                    label: "Current burn".to_string(),
                    window: None,
                    used: 0.0,
                    limit: None,
                    remaining: None,
                    unit: "USD/hr".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: None,
            fetched_at: now - Duration::minutes(1),
        },
        UsageSnapshot {
            account_id: "aws-1".to_string(),
            provider: ProviderKind::Aws,
            label: "AWS Prod".to_string(),
            status: SnapshotStatus::ManualPending,
            email: None,
            subscription: None,
            usage_buckets: vec![],
            quota: None,
            message: Some(
                "AWS Cost Explorer stays manual by default to protect billing.".to_string(),
            ),
            fetched_at: now,
        },
        UsageSnapshot {
            account_id: "pi-1".to_string(),
            provider: ProviderKind::Pi,
            label: "Pi".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "mtd".to_string(),
                label: "Month-to-date".to_string(),
                window: Some("month".to_string()),
                used: 12.40,
                limit: Some(100.0),
                remaining: Some(87.60),
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: Some("12 local sessions this month".to_string()),
            fetched_at: now,
        },
    ];

    (accounts, snapshots)
}

fn sample_local_usage() -> LocalUsageReport {
    let daily: Vec<LocalDailyUsage> = (0..14)
        .map(|i| LocalDailyUsage {
            date: format!("2026-12-{:02}", i + 1),
            cost_usd: 15.0 + (i as f64) * 4.5,
            sessions: 2 + (i % 5) as i64,
        })
        .collect();

    LocalUsageReport {
        available: true,
        message: None,
        providers: vec![
            ProviderLocalUsage {
                provider: Some(ProviderKind::ClaudeCode),
                source_id: "claude-code".to_string(),
                display_name: "Claude Code".to_string(),
                today_cost_usd: 25.10,
                today_sessions: 2,
                week_cost_usd: 180.0,
                month_cost_usd: 820.0,
                projected_month_cost_usd: Some(1_900.0),
                month_input_tokens: 75_000_000,
                month_output_tokens: 20_000_000,
                month_cache_read_tokens: 1_450_000_000,
                month_cache_creation_tokens: 120_000_000,
                median_turn_duration_ms: Some(26_000.0),
                files_modified_count: 142,
                pr_count: 19,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "shell".to_string(),
                        count: 1_240,
                    },
                    LocalToolUsage {
                        tool: "read".to_string(),
                        count: 980,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 610,
                    },
                ],
                top_model: Some("claude-opus-4-6".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "claude-opus-4-6".to_string(),
                    sessions: 25,
                    cost_usd: 680.0,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "jamesbrink/burnrate".to_string(),
                    sessions: 19,
                    cost_usd: 540.20,
                    worktree_count: 2,
                    providers: vec!["claude".to_string()],
                    hosts: vec!["halcyon".to_string()],
                }],
                daily: daily.clone(),
            },
            ProviderLocalUsage {
                provider: Some(ProviderKind::Codex),
                source_id: "codex".to_string(),
                display_name: "Codex".to_string(),
                today_cost_usd: 17.05,
                today_sessions: 2,
                week_cost_usd: 132.40,
                month_cost_usd: 420.80,
                projected_month_cost_usd: Some(950.0),
                month_input_tokens: 40_000_000,
                month_output_tokens: 10_000_000,
                month_cache_read_tokens: 680_000_000,
                month_cache_creation_tokens: 0,
                median_turn_duration_ms: Some(19_000.0),
                files_modified_count: 84,
                pr_count: 9,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "shell".to_string(),
                        count: 740,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 420,
                    },
                ],
                top_model: Some("gpt-5.4-codex".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "gpt-5.4-codex".to_string(),
                    sessions: 28,
                    cost_usd: 420.80,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "jamesbrink/burnrate".to_string(),
                    sessions: 14,
                    cost_usd: 290.0,
                    worktree_count: 1,
                    providers: vec!["codex".to_string()],
                    hosts: vec!["halcyon".to_string(), "hal9000".to_string()],
                }],
                daily: daily.clone(),
            },
            ProviderLocalUsage {
                provider: Some(ProviderKind::Antigravity),
                source_id: "antigravity".to_string(),
                display_name: "Antigravity".to_string(),
                today_cost_usd: 9.40,
                today_sessions: 3,
                week_cost_usd: 64.20,
                month_cost_usd: 167.10,
                projected_month_cost_usd: Some(390.0),
                month_input_tokens: 17_600_000,
                month_output_tokens: 2_700_000,
                month_cache_read_tokens: 481_500_000,
                month_cache_creation_tokens: 0,
                median_turn_duration_ms: Some(31_000.0),
                files_modified_count: 68,
                pr_count: 6,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "read".to_string(),
                        count: 490,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 310,
                    },
                ],
                top_model: Some("gemini-4-neon-high".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "gemini-4-neon-high".to_string(),
                    sessions: 24,
                    cost_usd: 167.10,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "jamesbrink/burnrate".to_string(),
                    sessions: 11,
                    cost_usd: 112.40,
                    worktree_count: 0,
                    providers: vec!["antigravity".to_string()],
                    hosts: vec!["halcyon".to_string()],
                }],
                daily: daily.clone(),
            },
            ProviderLocalUsage {
                provider: None,
                source_id: "cursor".to_string(),
                display_name: "Cursor".to_string(),
                today_cost_usd: 3.15,
                today_sessions: 1,
                week_cost_usd: 18.40,
                month_cost_usd: 44.20,
                projected_month_cost_usd: Some(110.0),
                month_input_tokens: 4_100_000,
                month_output_tokens: 900_000,
                month_cache_read_tokens: 64_000_000,
                month_cache_creation_tokens: 2_000_000,
                median_turn_duration_ms: Some(14_000.0),
                files_modified_count: 22,
                pr_count: 2,
                top_tools: vec![LocalToolUsage {
                    tool: "edit".to_string(),
                    count: 140,
                }],
                top_model: Some("claude-sonnet-4-6".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "claude-sonnet-4-6".to_string(),
                    sessions: 9,
                    cost_usd: 44.20,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "utensils/scriber".to_string(),
                    sessions: 9,
                    cost_usd: 44.20,
                    worktree_count: 0,
                    providers: vec!["cursor".to_string()],
                    hosts: vec!["halcyon".to_string()],
                }],
                daily: daily.clone(),
            },
        ],
        total_today_cost_usd: 54.70,
        total_week_cost_usd: 395.00,
        total_month_cost_usd: 1_452.10,
        total_projected_month_cost_usd: Some(3_350.0),
        total_today_sessions: 8,
        total_month_input_tokens: 136_700_000,
        total_month_output_tokens: 33_600_000,
        total_month_cache_read_tokens: 2_675_500_000,
        total_month_cache_creation_tokens: 122_000_000,
        median_turn_duration_ms: Some(25_000.0),
        total_files_modified: 316,
        total_prs: 36,
        top_tools: vec![
            LocalToolUsage {
                tool: "shell".to_string(),
                count: 1_980,
            },
            LocalToolUsage {
                tool: "read".to_string(),
                count: 1_470,
            },
            LocalToolUsage {
                tool: "edit".to_string(),
                count: 1_480,
            },
        ],
        top_projects: vec![
            LocalProjectCost {
                project: "jamesbrink/burnrate".to_string(),
                sessions: 44,
                cost_usd: 942.60,
                worktree_count: 3,
                providers: vec![
                    "antigravity".to_string(),
                    "claude".to_string(),
                    "codex".to_string(),
                ],
                hosts: vec!["halcyon".to_string(), "hal9000".to_string()],
            },
            LocalProjectCost {
                project: "utensils/scriber".to_string(),
                sessions: 9,
                cost_usd: 44.20,
                worktree_count: 0,
                providers: vec!["cursor".to_string()],
                hosts: vec!["halcyon".to_string()],
            },
        ],
        combined_daily: daily,
        local_host: Some("halcyon".to_string()),
        hosts: vec![
            crate::models::LocalHostUsage {
                host: "halcyon".to_string(),
                is_local: true,
                today_cost_usd: 38.20,
                today_sessions: 5,
                week_cost_usd: 265.00,
                month_cost_usd: 1_012.10,
                month_sessions: 64,
                month_input_tokens: 96_700_000,
                month_output_tokens: 24_600_000,
                month_cache_read_tokens: 2_000_000_000,
                month_cache_creation_tokens: 100_000_000,
                providers: vec![
                    "claude".to_string(),
                    "codex".to_string(),
                    "antigravity".to_string(),
                ],
                last_sync_at: Some(Utc::now()),
                ssh_target: None,
                sync_error: None,
                warnings: Vec::new(),
            },
            crate::models::LocalHostUsage {
                host: "hal9000".to_string(),
                is_local: false,
                today_cost_usd: 16.50,
                today_sessions: 3,
                week_cost_usd: 130.00,
                month_cost_usd: 440.00,
                month_sessions: 28,
                month_input_tokens: 40_000_000,
                month_output_tokens: 9_000_000,
                month_cache_read_tokens: 675_500_000,
                month_cache_creation_tokens: 22_000_000,
                providers: vec!["codex".to_string(), "claude".to_string()],
                last_sync_at: Some(Utc::now()),
                ssh_target: Some("hal9000".to_string()),
                sync_error: None,
                warnings: Vec::new(),
            },
        ],
        generated_at: Utc::now(),
    }
}

#[test]
fn status_pill_stays_compact_and_never_overlaps_left_header_in_sides() {
    let statuses = [
        SnapshotStatus::Healthy,
        SnapshotStatus::Warning,
        SnapshotStatus::Exhausted,
        SnapshotStatus::Error,
        SnapshotStatus::ManualPending,
        SnapshotStatus::Stale,
    ];

    for width in [320.0, 460.0] {
        for status in statuses {
            let mut left_rect = Rect::NOTHING;
            let mut pill_rect = Rect::NOTHING;
            let mut container_rect = Rect::NOTHING;

            let output = render_settled_raw(width, 120.0, true, |ui, palette| {
                widgets::card_frame(palette).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    container_rect = ui.available_rect_before_wrap();
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            let resp = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                widgets::provider_badge(ui, ProviderKind::ClaudeCode, false);
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new("Claude Secondary Enterprise Account")
                                                .size(14.5)
                                                .strong()
                                                .color(palette.fg),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Claude Code · very.long.address@example.com",
                                            )
                                            .size(11.5)
                                            .color(palette.fg_soft),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                            left_rect = resp.response.rect;
                        },
                        |ui| {
                            let resp = ui.scope(|ui| {
                                widgets::status_pill(ui, palette, status, false);
                            });
                            pill_rect = resp.response.rect;
                        },
                    );
                });
            });

            let tag = format!("status_pill width={width} status={status:?}");
            assert!(
                pill_rect.width() < 120.0,
                "[{tag}] status_pill unexpectedly stretched to {:.1}px",
                pill_rect.width()
            );
            assert!(
                left_rect.right() <= pill_rect.left() + 1.0,
                "[{tag}] left header ({:.1}) overlapped status_pill ({:.1})",
                left_rect.right(),
                pill_rect.left()
            );
            assert!(
                pill_rect.right() <= container_rect.right() + 2.0,
                "[{tag}] status_pill ({:.1}) overflowed container ({:.1})",
                pill_rect.right(),
                container_rect.right()
            );
            assert_no_overlapping_text(&output, &tag);
            assert_no_horizontal_overflow(&output, width, &tag);
        }
    }
}

#[test]
fn quota_bucket_row_never_overlaps_across_all_units() {
    let now = Utc::now();
    let buckets = vec![
        UsageBucketSnapshot {
            id: "pct".to_string(),
            label: "Gemini 3.1 Pro (High Reasoning)".to_string(),
            window: None,
            used: 29.0,
            limit: Some(100.0),
            remaining: Some(71.0),
            unit: "%".to_string(),
            reset_at: Some(now + Duration::hours(5)),
            status: SnapshotStatus::Healthy,
        },
        UsageBucketSnapshot {
            id: "usd".to_string(),
            label: "Monthly Credits Allowance".to_string(),
            window: None,
            used: 145.20,
            limit: Some(145.0),
            remaining: Some(0.0),
            unit: "USD".to_string(),
            reset_at: None,
            status: SnapshotStatus::Exhausted,
        },
        UsageBucketSnapshot {
            id: "req".to_string(),
            label: "Premium Requests".to_string(),
            window: Some("month".to_string()),
            used: 240.0,
            limit: Some(300.0),
            remaining: Some(60.0),
            unit: "requests".to_string(),
            reset_at: Some(now + Duration::days(19)),
            status: SnapshotStatus::Warning,
        },
    ];

    for (width, compact) in [(260.0, true), (420.0, false)] {
        let output = render_settled_raw(width, 320.0, true, |ui, palette| {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for bucket in &buckets {
                        widgets::quota_bucket_row(ui, palette, bucket, compact);
                    }
                });
            });
        });

        let tag = format!("quota_bucket_row width={width} compact={compact}");
        assert_no_overlapping_text(&output, &tag);
        assert_no_horizontal_overflow(&output, width, &tag);
    }
}

#[test]
fn dashboard_two_column_and_one_column_have_no_overlaps_or_overflow() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let local_usage = sample_local_usage();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 4,
        monthly_cap: 60,
    };
    let fetching = HashSet::new();

    let settings = AppSettings::default();
    for (width, dark, tag) in [
        (1040.0, true, "dashboard-1040-dark"),
        (1040.0, false, "dashboard-1040-light"),
        (820.0, true, "dashboard-820-dark"),
        (640.0, true, "dashboard-640-narrow-dark"),
        (460.0, true, "dashboard-460-min-width-dark"),
    ] {
        let mut filter = DashboardFilter::All;
        let mut search = String::new();
        let output = render_settled(width, 1600.0, dark, |ui, palette| {
            let _ = dashboard::render_dashboard(
                ui,
                palette,
                &accounts,
                &snapshots,
                &settings,
                Some(&local_usage),
                &aws_usage,
                false,
                &fetching,
                &mut filter,
                &mut search,
                false,
            );
        });

        assert_no_overlapping_text(&output, tag);
        assert_no_horizontal_overflow(&output, width, tag);

        let all_text = all_visible_text_joined(&output);
        assert!(
            all_text.contains("Session expired"),
            "[{tag}] expected concise error text on dashboard card, got:\n{all_text}"
        );
        assert!(
            !all_text.contains("invalid_grant"),
            "[{tag}] raw OAuth JSON leaked onto dashboard card:\n{all_text}"
        );
    }
}

#[test]
fn dashboard_card_frames_are_disjoint_in_two_column_layout() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let local_usage = sample_local_usage();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 0,
        monthly_cap: 60,
    };
    let fetching = HashSet::new();
    let mut filter = DashboardFilter::All;
    let mut search = String::new();

    let settings = AppSettings::default();
    let output = render_settled(1040.0, 1600.0, true, |ui, palette| {
        let _ = dashboard::render_dashboard(
            ui,
            palette,
            &accounts,
            &snapshots,
            &settings,
            Some(&local_usage),
            &aws_usage,
            false,
            &fetching,
            &mut filter,
            &mut search,
            false,
        );
    });

    // Collect large rounded card rectangles (width > 350, height > 95) from painted shapes.
    let mut card_rects = Vec::new();
    fn collect_cards(shape: &Shape, out: &mut Vec<Rect>) {
        match shape {
            Shape::Rect(r)
                if r.rect.width() > 350.0
                    && r.rect.width() < 600.0
                    && r.rect.height() > 95.0
                    && r.corner_radius == CornerRadius::same(12)
                    && r.stroke != Stroke::NONE =>
            {
                out.push(r.rect);
            }
            Shape::Vec(children) => {
                for c in children {
                    collect_cards(c, out);
                }
            }
            _ => {}
        }
    }
    for clipped in &output.shapes {
        collect_cards(&clipped.shape, &mut card_rects);
    }

    assert!(
        card_rects.len() >= 6,
        "expected >= 6 account card frames in 2-column dashboard, found {}",
        card_rects.len()
    );

    // Every pair of cards must be strictly disjoint!
    for i in 0..card_rects.len() {
        for j in (i + 1)..card_rects.len() {
            let inter = card_rects[i].intersect(card_rects[j]);
            assert!(
                inter.width() <= 1.0 || inter.height() <= 1.0,
                "dashboard card {i} ({:?}) overlaps card {j} ({:?})",
                card_rects[i],
                card_rects[j]
            );
        }
    }

    // Verify we genuinely rendered 2 distinct columns (left x < right x).
    let left_x = card_rects
        .iter()
        .map(|r| r.left())
        .fold(f32::INFINITY, f32::min);
    let right_x = card_rects
        .iter()
        .map(|r| r.left())
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        right_x - left_x > 350.0,
        "expected 2 distinct columns, found card left edges spanning [{left_x:.1}, {right_x:.1}]"
    );
}

#[test]
fn hud_collapsed_and_expanded_have_no_overlaps_or_overflow() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let local_usage = sample_local_usage();
    let fetching = HashSet::new();

    for dark in [true, false] {
        // 1. Collapsed HUD: ALL 8 accounts fit without scrolling at ideal_hud_height,
        //    buttons are ordered [Refresh] [Open] [×], concise errors, zero overlaps.
        let mut expanded: Option<String> = None;
        let ideal_h = hud::ideal_hud_height(&accounts, &snapshots, Some(&local_usage), None, 740.0);
        assert!(
            ideal_h <= 460.0,
            "compact HUD with 8 accounts should stay super compact (<=460px), got {ideal_h:.1}px"
        );
        let collapsed_out = render_settled_raw(hud::HUD_WIDTH, ideal_h, dark, |ui, palette| {
            let _ = hud::render_hud(
                ui,
                palette,
                None,
                &accounts,
                &snapshots,
                Some(&local_usage),
                None,
                false,
                &fetching,
                &mut expanded,
            );
        });
        let tag = format!("hud-collapsed-dark={dark}");
        assert_no_overlapping_text(&collapsed_out, &tag);
        assert_no_horizontal_overflow(&collapsed_out, hud::HUD_WIDTH, &tag);

        let collapsed_text = all_visible_text_joined(&collapsed_out);
        for expected_label in [
            "Codex",
            "Claude",
            "Claude Secondary",
            "OpenRouter",
            "Antigravity",
            "Runpod",
            "AWS Prod",
            "Pi",
        ] {
            assert!(
                collapsed_text.contains(expected_label),
                "[{tag}] expected all accounts visible without scrolling; missing {expected_label:?}"
            );
        }
        assert!(
            collapsed_text.contains("Session expired"),
            "[{tag}] expected concise error on collapsed HUD"
        );
        assert!(
            !collapsed_text.contains("invalid_grant"),
            "[{tag}] raw OAuth JSON leaked on collapsed HUD"
        );

        // Verify header button visual order left-to-right: Refresh < Dashboard < ⚙
        let texts = collect_visible_text(&collapsed_out);
        let x_of = |label: &str| {
            texts
                .iter()
                .find(|t| t.text == label)
                .unwrap_or_else(|| panic!("[{tag}] missing button {label:?}"))
                .rect
                .center()
                .x
        };
        assert!(
            x_of("Full") < x_of("Refresh"),
            "[{tag}] compact HUD must offer a Full layout switch left of Refresh"
        );
        assert!(
            x_of("Refresh") < x_of("Dashboard") && x_of("Dashboard") < x_of("⚙"),
            "[{tag}] header buttons must read left-to-right: Refresh ({:.1}) < Dashboard ({:.1}) < ⚙ ({:.1})",
            x_of("Refresh"),
            x_of("Dashboard"),
            x_of("⚙")
        );
        assert!(
            collapsed_text.contains("71% left"),
            "[{tag}] expected explicit '71% left' label on collapsed HUD row, got:\n{collapsed_text}"
        );

        // 2. Expanded HUD on errored Claude card: shows full raw error + Copy error.
        let mut expanded_err: Option<String> = Some("claude-1".to_string());
        let exp_h = hud::ideal_hud_height(
            &accounts,
            &snapshots,
            Some(&local_usage),
            Some("claude-1"),
            740.0,
        );
        let expanded_out = render_settled_raw(hud::HUD_WIDTH, exp_h, dark, |ui, palette| {
            let _ = hud::render_hud(
                ui,
                palette,
                None,
                &accounts,
                &snapshots,
                Some(&local_usage),
                None,
                false,
                &fetching,
                &mut expanded_err,
            );
        });
        let tag_exp = format!("hud-expanded-dark={dark}");
        assert_no_overlapping_text(&expanded_out, &tag_exp);
        assert_no_horizontal_overflow(&expanded_out, hud::HUD_WIDTH, &tag_exp);

        let expanded_text = all_visible_text_joined(&expanded_out);
        assert!(
            expanded_text.contains("invalid_grant") && expanded_text.contains("Copy error"),
            "[{tag_exp}] expected full raw error & Copy error button when HUD card is expanded"
        );
    }
}

#[test]
fn accounts_view_and_editor_modal_have_no_overlaps_and_show_full_error() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let settings = AppSettings::default();
    let mut confirm_delete = None;

    let list_out = render_settled(1040.0, 900.0, true, |ui, palette| {
        let _ = accounts_view::render_accounts(
            ui,
            palette,
            &accounts,
            &snapshots,
            &settings,
            &mut confirm_delete,
            false,
        );
    });
    assert_no_overlapping_text(&list_out, "accounts-list");
    assert_no_horizontal_overflow(&list_out, 1040.0, "accounts-list");

    // Verify inline usage values and concise error badges appear cleanly in Accounts!
    let list_text = all_visible_text_joined(&list_out);
    assert!(
        list_text.contains("71% left") && list_text.contains("Session expired"),
        "expected inline usage value and concise error badge on Accounts rows, got:\n{list_text}"
    );

    // Verify Accounts row buttons read naturally left-to-right: Re-auth < Edit < Remove
    // (and the old ↑ / ↓ arrow buttons are gone in favor of drag-and-drop handles).
    let atexts = collect_visible_text(&list_out);
    assert!(
        !atexts.iter().any(|t| t.text == "↑" || t.text == "↓"),
        "arrow reorder buttons should be replaced by drag handles"
    );
    let ax = |label: &str| {
        atexts
            .iter()
            .find(|t| t.text == label)
            .unwrap_or_else(|| panic!("missing accounts control {label:?}"))
            .rect
            .center()
            .x
    };
    assert!(
        ax("Re-auth") < ax("Edit") && ax("Edit") < ax("Remove"),
        "Accounts row actions must read left-to-right: Re-auth ({:.1}) < Edit ({:.1}) < Remove ({:.1})",
        ax("Re-auth"),
        ax("Edit"),
        ax("Remove")
    );

    // Native Edit Account dialog window for errored Claude account displays full error cleanly.
    let mut state = AccountEditorState::from_account(&accounts[1], Some(&snapshots[1]), 80.0);
    let editor_out = render_settled_raw(540.0, 760.0, true, |ui, palette| {
        let _ = accounts_view::render_account_editor_window(ui, palette, &mut state, &settings);
    });
    assert_no_overlapping_text(&editor_out, "account-editor-with-error");
    assert_no_horizontal_overflow(&editor_out, 540.0, "account-editor-with-error");

    let editor_text = all_visible_text_joined(&editor_out);
    assert!(
        editor_text.contains("Last Error Details")
            && editor_text.contains("invalid_grant")
            && editor_text.contains("Threshold Notifications")
            && editor_text.contains("5-hour")
            && editor_text.contains("Weekly"),
        "expected full error details & per-quota notification sliders inside Account Edit dialog, got:\n{editor_text}"
    );

    // Verify Apple HIG footer button order: Remove Account (left) < Cancel < Save Account (right)
    let etexts = collect_visible_text(&editor_out);
    let ex = |label: &str| {
        etexts
            .iter()
            .find(|t| t.text == label)
            .unwrap_or_else(|| panic!("missing editor footer button {label:?}"))
            .rect
            .center()
            .x
    };
    assert!(
        ex("Remove Account") < ex("Cancel") && ex("Cancel") < ex("Save Account"),
        "Edit Account footer must follow Apple HIG: Remove Account ({:.1}) < Cancel ({:.1}) < Save Account ({:.1})",
        ex("Remove Account"),
        ex("Cancel"),
        ex("Save Account")
    );
}

#[test]
fn aws_editor_shows_live_monthly_cost_across_default_manual_and_custom_intervals() {
    let (accounts, _) = sample_accounts_and_snapshots();
    let aws_acc = accounts
        .iter()
        .find(|a| a.provider == ProviderKind::Aws)
        .unwrap();
    let settings = AppSettings::default(); // aws_default_policy = Daily (24h), cap = 60

    // 1. Inherit (Default -> Daily 24h) with a $500 budget (MTD + GetCostForecast = 2 req/fetch -> ~$0.60/mo)
    let mut state_default = AccountEditorState::from_account(aws_acc, None, 80.0);
    state_default.refresh_policy = RefreshPolicy::Inherit;
    let default_out = render_settled_raw(540.0, 760.0, true, |ui, palette| {
        let _ =
            accounts_view::render_account_editor_window(ui, palette, &mut state_default, &settings);
    });
    assert_no_overlapping_text(&default_out, "aws-editor-default");
    assert_no_horizontal_overflow(&default_out, 540.0, "aws-editor-default");
    let default_txt = all_visible_text_joined(&default_out);
    assert!(
        default_txt.contains("$0.60/mo")
            && default_txt.contains("Daily (24h)")
            && default_txt.contains("Remove Account"),
        "AWS Default policy with budget must reveal resolved Daily cost ($0.60/mo) and Remove Account button, got:\n{default_txt}"
    );

    // 1a. Clearing the monthly budget drops the forecast request back to 1 req/fetch (~$0.30/mo)
    let mut state_no_budget = AccountEditorState::from_account(aws_acc, None, 80.0);
    state_no_budget.refresh_policy = RefreshPolicy::Inherit;
    state_no_budget.monthly_budget_str.clear();
    let no_budget_out = render_settled_raw(540.0, 760.0, true, |ui, palette| {
        let _ = accounts_view::render_account_editor_window(
            ui,
            palette,
            &mut state_no_budget,
            &settings,
        );
    });
    assert_no_overlapping_text(&no_budget_out, "aws-editor-no-budget");
    assert_no_horizontal_overflow(&no_budget_out, 540.0, "aws-editor-no-budget");
    let no_budget_txt = all_visible_text_joined(&no_budget_out);
    assert!(
        no_budget_txt.contains("$0.30/mo"),
        "AWS Default policy without budget must show $0.30/mo, got:\n{no_budget_txt}"
    );

    // 1b. Explicit Manual only shows $0.00/mo automatically
    let mut state_manual = AccountEditorState::from_account(aws_acc, None, 80.0);
    state_manual.refresh_policy = RefreshPolicy::ManualOnly;
    let manual_out = render_settled_raw(540.0, 760.0, true, |ui, palette| {
        let _ =
            accounts_view::render_account_editor_window(ui, palette, &mut state_manual, &settings);
    });
    assert_no_overlapping_text(&manual_out, "aws-editor-manual");
    assert_no_horizontal_overflow(&manual_out, 540.0, "aws-editor-manual");
    let manual_txt = all_visible_text_joined(&manual_out);
    assert!(
        manual_txt.contains("$0.00/mo automatically"),
        "AWS Manual policy must reveal $0.00/mo automatically, got:\n{manual_txt}"
    );

    // 2. Custom 30-minute schedule with budget shows ~$28.80/mo and cap warning
    let mut state_30m = AccountEditorState::from_account(aws_acc, None, 80.0);
    state_30m.refresh_policy = RefreshPolicy::Interval { seconds: 1_800 };
    for dark in [true, false] {
        let out = render_settled_raw(540.0, 760.0, dark, |ui, palette| {
            let _ =
                accounts_view::render_account_editor_window(ui, palette, &mut state_30m, &settings);
        });
        let tag = format!("aws-editor-30m-dark={dark}");
        assert_no_overlapping_text(&out, &tag);
        assert_no_horizontal_overflow(&out, 540.0, &tag);
        let txt = all_visible_text_joined(&out);
        assert!(
            txt.contains("$28.80/mo") && txt.contains("Exceeds your 60 req/mo"),
            "[{tag}] expected live $28.80/mo cost & cap warning, got:\n{txt}"
        );
    }

    // 3. Native Login window has no overlaps or overflow
    let mut login = ActiveLoginUi {
        account_id: "codex-1".to_string(),
        provider: ProviderKind::Codex,
        method: crate::models::LoginMethod::DeviceAuth,
        url: Some("https://auth.openai.com/device".to_string()),
        device_code: Some("ABCD-EFGH".to_string()),
        needs_code: false,
        code_input: String::new(),
        log_lines: vec!["Waiting for browser authorization…".to_string()],
        error: None,
    };
    let login_out = render_settled_raw(460.0, 380.0, true, |ui, palette| {
        let _ = accounts_view::render_login_window(ui, palette, &mut login);
    });
    assert_no_overlapping_text(&login_out, "native-login-window");
    assert_no_horizontal_overflow(&login_out, 460.0, "native-login-window");
}

#[test]
fn account_detail_view_has_no_overlaps_or_overflow() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let local_usage = sample_local_usage();
    let settings = AppSettings::default();

    for (width, dark) in [(1040.0, true), (1040.0, false), (680.0, true)] {
        // Errored Claude account with full raw error + scriber local insights
        let claude_acc = &accounts[1];
        let claude_snap = &snapshots[1];
        let tag = format!("detail-claude-{width}-dark={dark}");
        let out = render_settled(width, 1600.0, dark, |ui, palette| {
            let _ = account_detail_view::render_account_detail(
                ui,
                palette,
                claude_acc,
                Some(claude_snap),
                Some(&local_usage),
                &settings,
                "Dashboard",
                true,
                false,
            );
        });
        assert_no_overlapping_text(&out, &tag);
        assert_no_horizontal_overflow(&out, width, &tag);
        let txt = all_visible_text_joined(&out);
        assert!(
            txt.contains("Error Diagnostics")
                && txt.contains("invalid_grant")
                && txt.contains("Local Usage Insights")
                && txt.contains("Prompt Cache")
                && txt.contains("Median Turn (p50)")
                && txt.contains("Top Models")
                && txt.contains("Top Projects"),
            "[{tag}] expected full error diagnostics & scriber insights on detail page, got:\n{txt}"
        );

        // Healthy multi-bucket Antigravity account (now backed by scriber 0.19 local insights!)
        let agy_acc = &accounts[4];
        let agy_snap = &snapshots[4];
        let agy_tag = format!("detail-antigravity-{width}-dark={dark}");
        let agy_out = render_settled(width, 1600.0, dark, |ui, palette| {
            let _ = account_detail_view::render_account_detail(
                ui,
                palette,
                agy_acc,
                Some(agy_snap),
                Some(&local_usage),
                &settings,
                "Dashboard",
                false,
                false,
            );
        });
        assert_no_overlapping_text(&agy_out, &agy_tag);
        assert_no_horizontal_overflow(&agy_out, width, &agy_tag);
        let agy_txt = all_visible_text_joined(&agy_out);
        assert!(
            agy_txt.contains("Local Usage Insights") && agy_txt.contains("gemini-4-neon-high"),
            "[{agy_tag}] expected scriber Antigravity local insights on detail page, got:\n{agy_txt}"
        );
    }
}

#[test]
fn insights_and_settings_views_have_no_overlaps_or_overflow() {
    let local_usage = sample_local_usage();
    let insights_out = render_settled(1040.0, 1600.0, true, |ui, palette| {
        let _ = insights_view::render_insights(ui, palette, true, Some(&local_usage), false);
    });
    assert_no_overlapping_text(&insights_out, "insights-view");
    assert_no_horizontal_overflow(&insights_out, 1040.0, "insights-view");
    let insights_txt = all_visible_text_joined(&insights_out);
    assert!(
        insights_txt.contains("Prompt Cache")
            && insights_txt.contains("Median Turn (p50)")
            && insights_txt.contains("Top Projects Across Harnesses")
            && insights_txt.contains("Antigravity")
            && insights_txt.contains("Cursor"),
        "expected scriber 0.22 highlights & 24-harness cards in insights view, got:\n{insights_txt}"
    );

    let (accounts, _) = sample_accounts_and_snapshots();
    let settings = AppSettings::default();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 3,
        monthly_cap: 60,
    };
    let update_state = UpdateUiState::default();
    let mut agent_state = AgentIntegrationUiState::default();
    for dark in [true, false] {
        let tag = format!("settings-view-dark={dark}");
        let settings_out = render_settled(1040.0, 2200.0, dark, |ui, palette| {
            let _ = settings_view::render_settings(
                ui,
                palette,
                &accounts,
                &settings,
                &aws_usage,
                &update_state,
                &mut agent_state,
                false,
                false,
                None,
                &settings_view::WebServerUiState::default(),
                &mut settings_view::Section::Alerts,
            );
        });
        assert_no_overlapping_text(&settings_out, &tag);
        assert_no_horizontal_overflow(&settings_out, 1040.0, &tag);
        let settings_txt = all_visible_text_joined(&settings_out);
        assert!(
            settings_txt.contains("Alerts & Desktop Notifications")
                && settings_txt.contains("Send Test")
                && !settings_txt.contains(".0% used"),
            "[{tag}] Settings must render unified Alerts card and clean integer slider labels, got:\n{settings_txt}"
        );

        // Verify all three threshold slider pills align to the exact same right column.
        let texts = collect_visible_text(&settings_out);
        let pct_pills: Vec<_> = texts
            .iter()
            .filter(|t| t.text == "80% used" || t.text == "95% used")
            .collect();
        assert_eq!(
            pct_pills.len(),
            3,
            "[{tag}] expected 3 integer '% used' slider readout pills, found: {pct_pills:?}"
        );
        let first_cx = pct_pills[0].rect.center().x;
        for pill in &pct_pills[1..] {
            assert!(
                (pill.rect.center().x - first_cx).abs() <= 1.0,
                "[{tag}] threshold slider pills must align flush vertically: {:.1} vs {:.1}",
                first_cx,
                pill.rect.center().x
            );
        }
    }

    let settings_out = render_settled(1040.0, 2200.0, true, |ui, palette| {
        let _ = settings_view::render_settings(
            ui,
            palette,
            &accounts,
            &settings,
            &aws_usage,
            &update_state,
            &mut agent_state,
            false,
            false,
            None,
            &settings_view::WebServerUiState::default(),
            &mut settings_view::Section::General,
        );
    });

    // Verify visual left-to-right order of segmented controls inside Sides (never reversed by RTL)
    let stexts = collect_visible_text(&settings_out);
    let sx = |label: &str| {
        stexts
            .iter()
            .find(|t| t.text == label)
            .unwrap_or_else(|| panic!("missing settings label {label:?}"))
            .rect
            .center()
            .x
    };
    assert!(
        sx("System") < sx("Light") && sx("Light") < sx("Dark"),
        "Settings Appearance options must read left-to-right: System ({:.1}) < Light ({:.1}) < Dark ({:.1})",
        sx("System"),
        sx("Light"),
        sx("Dark")
    );
    assert!(all_visible_text_joined(&settings_out).contains("Menu bar indicator"));
    for section in [
        settings_view::Section::General,
        settings_view::Section::Refresh,
        settings_view::Section::Alerts,
        settings_view::Section::Agents,
        #[cfg(feature = "updater")]
        settings_view::Section::Updates,
    ] {
        for dark in [true, false] {
            let tag = format!("{section:?} dark={dark}");
            let mut active = section;
            let out = render_settled(980., 650., dark, |ui, palette| {
                ui.add_space(70.);
                let _ = settings_view::render_settings(
                    ui,
                    palette,
                    &accounts,
                    &settings,
                    &aws_usage,
                    &update_state,
                    &mut agent_state,
                    false,
                    false,
                    None,
                    &settings_view::WebServerUiState::default(),
                    &mut active,
                );
            });
            assert_no_overlapping_text(&out, &tag);
            assert_no_horizontal_overflow(&out, 980., &tag);
        }
    }
}

#[test]
fn long_account_labels_and_emails_never_overlap_or_overflow() {
    let now = Utc::now();
    let long_label = "My Very Long Production Enterprise Account Name That Could Overflow";
    let long_email = "very.long.corporate.username+burnrate@engineering.example.com";
    let accounts = vec![AccountView {
        id: "long-1".to_string(),
        provider: ProviderKind::ClaudeCode,
        label: long_label.to_string(),
        enabled: true,
        auto_detected: true,
        credential_path: None,
        endpoint_override: None,
        secret_storage: SecretStorageMode::Keyring,
        has_secret: true,
        email: Some(long_email.to_string()),
        config_dir: None,
        aws_profile: None,
        aws_region: None,
        aws_monthly_budget_usd: None,
        aws_categories: Vec::new(),
        copilot_plan: None,
        copilot_custom_limit: None,
        refresh_policy: RefreshPolicy::Inherit,
        monthly_budget_usd: None,
        notifications: Default::default(),
        created_at: now,
        updated_at: now,
    }];
    let snapshots = vec![UsageSnapshot {
        account_id: "long-1".to_string(),
        provider: ProviderKind::ClaudeCode,
        label: long_label.to_string(),
        status: SnapshotStatus::Error,
        email: Some(long_email.to_string()),
        subscription: Some(SubscriptionSnapshot {
            banked_resets: None,
            plan: SubscriptionPlan::Enterprise,
            plan_label: "Enterprise Max 20x".to_string(),
            rate_limit_tier: None,
            extra_usage_enabled: None,
            source: "claude".to_string(),
        }),
        usage_buckets: vec![],
        quota: None,
        message: Some(RAW_CLAUDE_OAUTH_ERROR.to_string()),
        fetched_at: now,
    }];
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 0,
        monthly_cap: 60,
    };
    let fetching = HashSet::new();

    // Dashboard at narrow 2-column width (820px)
    let settings = AppSettings::default();
    let mut filter = DashboardFilter::All;
    let mut search = String::new();
    let dash_out = render_settled(820.0, 600.0, true, |ui, palette| {
        let _ = dashboard::render_dashboard(
            ui,
            palette,
            &accounts,
            &snapshots,
            &settings,
            None,
            &aws_usage,
            false,
            &fetching,
            &mut filter,
            &mut search,
            false,
        );
    });
    assert_no_overlapping_text(&dash_out, "long-label-dashboard");
    assert_no_horizontal_overflow(&dash_out, 820.0, "long-label-dashboard");

    // HUD at compact HUD_WIDTH
    let mut expanded = None;
    let hud_out = render_settled_raw(hud::HUD_WIDTH, 260.0, true, |ui, palette| {
        let _ = hud::render_hud(
            ui,
            palette,
            None,
            &accounts,
            &snapshots,
            None,
            None,
            false,
            &fetching,
            &mut expanded,
        );
    });
    assert_no_overlapping_text(&hud_out, "long-label-hud");
    assert_no_horizontal_overflow(&hud_out, hud::HUD_WIDTH, "long-label-hud");

    // Accounts list view with long label
    let mut confirm_delete = None;
    let acc_out = render_settled(820.0, 600.0, true, |ui, palette| {
        let _ = accounts_view::render_accounts(
            ui,
            palette,
            &accounts,
            &snapshots,
            &settings,
            &mut confirm_delete,
            false,
        );
    });
    assert_no_overlapping_text(&acc_out, "long-label-accounts");
    assert_no_horizontal_overflow(&acc_out, 820.0, "long-label-accounts");
}

#[test]
fn overlap_detector_catches_intentional_text_collision() {
    let output = render_settled_raw(300.0, 100.0, true, |ui, palette| {
        let pos = Pos2::new(20.0, 20.0);
        let font = egui::FontId::proportional(14.0);
        ui.painter().text(
            pos,
            egui::Align2::LEFT_TOP,
            "Codex",
            font.clone(),
            palette.fg,
        );
        ui.painter()
            .text(pos, egui::Align2::LEFT_TOP, "Healthy", font, palette.ok);
    });

    let texts = collect_visible_text(&output);
    assert_eq!(texts.len(), 2);
    let inter = texts[0].visible_rect.intersect(texts[1].visible_rect);
    assert!(
        inter.width() > 2.0 && inter.height() > 2.0,
        "detector must detect overlapping painted text rects"
    );
}

#[test]
fn stale_and_loading_states_never_falsely_report_healthy() {
    let (accounts, mut snapshots) = sample_accounts_and_snapshots();
    let settings = AppSettings::default();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 0,
        monthly_cap: 60,
    };
    let fetching = HashSet::new();

    // 1. Single stale snapshot must surface "1 Stale" (never "All OK" or "All Healthy")
    snapshots.truncate(1);
    snapshots[0].status = SnapshotStatus::Stale;
    let one_acc = vec![accounts[0].clone()];
    let mut expanded = None;
    let hud_stale = render_settled_raw(hud::HUD_WIDTH, 260.0, true, |ui, palette| {
        let _ = hud::render_hud(
            ui,
            palette,
            None,
            &one_acc,
            &snapshots,
            None,
            None,
            false,
            &fetching,
            &mut expanded,
        );
    });
    let hud_stale_txt = all_visible_text_joined(&hud_stale);
    assert!(
        hud_stale_txt.contains("1 Stale") && !hud_stale_txt.contains("All OK"),
        "HUD must show '1 Stale' instead of 'All OK' for stale snapshot, got:\n{hud_stale_txt}"
    );

    let mut filter = DashboardFilter::All;
    let mut search = String::new();
    let dash_stale = render_settled(1040.0, 600.0, true, |ui, palette| {
        let _ = dashboard::render_dashboard(
            ui,
            palette,
            &one_acc,
            &snapshots,
            &settings,
            None,
            &aws_usage,
            false,
            &fetching,
            &mut filter,
            &mut search,
            false,
        );
    });
    let dash_stale_txt = all_visible_text_joined(&dash_stale);
    assert!(
        dash_stale_txt.contains("1 Stale") && !dash_stale_txt.contains("All Healthy"),
        "Dashboard must show '1 Stale' instead of 'All Healthy', got:\n{dash_stale_txt}"
    );

    // 2. Accounts configured with empty snapshots while refreshing -> "Checking…"
    let hud_loading = render_settled_raw(hud::HUD_WIDTH, 260.0, true, |ui, palette| {
        let _ = hud::render_hud(
            ui,
            palette,
            None,
            &one_acc,
            &[],
            None,
            None,
            true,
            &fetching,
            &mut expanded,
        );
    });
    let hud_loading_txt = all_visible_text_joined(&hud_loading);
    assert!(
        hud_loading_txt.contains("Checking") && !hud_loading_txt.contains("All OK"),
        "HUD must show loading state when snapshots are not yet loaded, got:\n{hud_loading_txt}"
    );

    // 3. Single ManualPending (unfetched AWS) account must NOT report "All Healthy" / "All OK"
    let mut pending_snap = snapshots[0].clone();
    pending_snap.status = SnapshotStatus::ManualPending;
    pending_snap.usage_buckets.clear();
    let pending_snaps = vec![pending_snap];
    let hud_pending = render_settled_raw(hud::HUD_WIDTH, 260.0, true, |ui, palette| {
        let _ = hud::render_hud(
            ui,
            palette,
            None,
            &one_acc,
            &pending_snaps,
            None,
            None,
            false,
            &fetching,
            &mut expanded,
        );
    });
    let hud_pending_txt = all_visible_text_joined(&hud_pending);
    assert!(
        hud_pending_txt.contains("Pending") && !hud_pending_txt.contains("All OK"),
        "HUD must show 'Pending' instead of 'All OK' for unfetched ManualPending account, got:\n{hud_pending_txt}"
    );
    let dash_pending = render_settled(1040.0, 600.0, true, |ui, palette| {
        let _ = dashboard::render_dashboard(
            ui,
            palette,
            &one_acc,
            &pending_snaps,
            &settings,
            None,
            &aws_usage,
            false,
            &fetching,
            &mut filter,
            &mut search,
            false,
        );
    });
    let dash_pending_txt = all_visible_text_joined(&dash_pending);
    assert!(
        dash_pending_txt.contains("Not Fetched") && !dash_pending_txt.contains("All Healthy"),
        "Dashboard must show 'Not Fetched' instead of 'All Healthy' for unfetched account, got:\n{dash_pending_txt}"
    );
}

#[test]
fn hud_expand_and_collapse_converge_instantly_without_oscillation() {
    // Reproduces the exact failure mode where expanding a row with a disabled-accounts
    // footer caused a frame-to-frame grow/shrink feedback loop when ScrollArea's
    // max_height depended on ui.available_height().
    let (mut accounts, snapshots) = sample_accounts_and_snapshots();
    // Add 2 disabled accounts so the disabled footer is rendered.
    for i in 0..2 {
        let mut disabled = accounts[0].clone();
        disabled.id = format!("disabled-{i}");
        disabled.label = format!("Disabled {i}");
        disabled.enabled = false;
        accounts.push(disabled);
    }
    let local_usage = sample_local_usage();
    let fetching = HashSet::new();

    for max_hud_height in [740.0_f32, 520.0_f32] {
        let ctx = egui::Context::default();
        let palette = Palette::dark();
        theme::apply_theme(&ctx, palette);

        let run_frame = |viewport_h: f32, expanded: &mut Option<String>| -> f32 {
            let mut measured = 0.0_f32;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(hud::HUD_WIDTH, viewport_h),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ui, |ui| {
                        let (_, h) = hud::render_hud_with_height(
                            ui,
                            palette,
                            None,
                            &accounts,
                            &snapshots,
                            Some(&local_usage),
                            None,
                            false,
                            &fetching,
                            expanded,
                            max_hud_height,
                        );
                        measured = h;
                    });
            });
            output.textures_delta.clear();
            measured
        };

        // 1. Settle collapsed HUD
        let mut expanded: Option<String> = None;
        let mut vp_h = 400.0;
        for _ in 0..4 {
            vp_h = run_frame(vp_h, &mut expanded);
        }
        let collapsed_h = vp_h;

        // 2. Expand Claude Code while viewport is still at `collapsed_h` (simulating OS resize lag)
        expanded = Some(snapshots[0].account_id.clone());
        let mut expand_heights = Vec::new();
        for _ in 0..10 {
            let next_h = run_frame(vp_h, &mut expanded);
            expand_heights.push(next_h);
            vp_h = next_h;
        }
        let settled_expanded = *expand_heights.last().unwrap();
        assert!(
            settled_expanded >= collapsed_h,
            "expanded HUD ({settled_expanded}) should be >= collapsed ({collapsed_h}) for max={max_hud_height}"
        );
        assert!(
            settled_expanded <= max_hud_height + 0.5,
            "expanded HUD ({settled_expanded}) exceeded max_hud_height ({max_hud_height})"
        );
        // Must converge by frame 2 and NEVER oscillate or drift across frames 2..10.
        for (idx, &h) in expand_heights.iter().enumerate().skip(1) {
            assert!(
                (h - settled_expanded).abs() <= 0.5,
                "HUD height oscillated/drifted on expand frame {idx} (max={max_hud_height}): history={expand_heights:?}"
            );
        }

        // 3. Collapse back while viewport is still at `settled_expanded`
        expanded = None;
        let mut collapse_heights = Vec::new();
        for _ in 0..10 {
            let next_h = run_frame(vp_h, &mut expanded);
            collapse_heights.push(next_h);
            vp_h = next_h;
        }
        let settled_collapsed = *collapse_heights.last().unwrap();
        for (idx, &h) in collapse_heights.iter().enumerate().skip(1) {
            assert!(
                (h - settled_collapsed).abs() <= 0.5,
                "HUD height oscillated/drifted on collapse frame {idx} (max={max_hud_height}): history={collapse_heights:?}"
            );
        }
    }
}

#[cfg(feature = "updater")]
#[test]
fn settings_updater_card_renders_self_update_states_cleanly() {
    let (accounts, _) = sample_accounts_and_snapshots();
    let settings = AppSettings::default();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 0,
        monthly_cap: 60,
    };
    let sample_update = crate::models::UpdateInfo {
        version: "0.3.0".to_string(),
        release_id: "v0.3.0".to_string(),
        current_version: "0.2.2".to_string(),
        body: Some("Automatic in-app updates and seamless reload.".to_string()),
        date: Some("2026-12-13T00:00:00Z".to_string()),
        release_url: "https://github.com/jamesbrink/burnrate/releases/tag/v0.3.0".to_string(),
        download_url: Some(
            "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate_0.3.0_universal.app.tar.gz"
                .to_string(),
        ),
        asset_name: Some("Burnrate_0.3.0_universal.app.tar.gz".to_string()),
        asset_size: Some(28_000_000),
        sha256: Some("a".repeat(64)),
        sha256_url: None,
    };

    // 1. Update available & self-update supported -> shows "Update & Restart", never "Download"
    let state_ready = UpdateUiState {
        checking: false,
        available: Some(sample_update.clone()),
        installing: None,
        pending_relaunch: None,
        self_update_supported: true,
        self_update_unsupported_reason: None,
        up_to_date_note: None,
        error: None,
    };
    let mut agent_state = AgentIntegrationUiState::default();
    for dark in [true, false] {
        let tag = format!("settings-updater-ready-dark={dark}");
        let out = render_settled(1040.0, 2400.0, dark, |ui, palette| {
            let _ = settings_view::render_settings(
                ui,
                palette,
                &accounts,
                &settings,
                &aws_usage,
                &state_ready,
                &mut agent_state,
                false,
                false,
                None,
                &settings_view::WebServerUiState::default(),
                &mut settings_view::Section::Updates,
            );
        });
        assert_no_overlapping_text(&out, &tag);
        assert_no_horizontal_overflow(&out, 1040.0, &tag);
        let txt = all_visible_text_joined(&out);
        let controls = collect_visible_text(&out);
        let x = |name: &str| {
            controls
                .iter()
                .find(|t| t.text == name)
                .unwrap()
                .rect
                .left()
        };
        assert!(x("Stable") < x("Nightly"));
        assert!(
            txt.contains("Update & Restart")
                && txt.contains("Automatically download, install, and relaunch updates")
                && !txt.contains("Download\n"),
            "[{tag}] expected 'Update & Restart' primary CTA, got:\n{txt}"
        );
    }

    // 2. Actively downloading -> shows live progress bar & percentage
    let state_downloading = UpdateUiState {
        installing: Some(crate::updater::UpdatePhase::Downloading {
            downloaded_bytes: 14 * 1024 * 1024,
            total_bytes: Some(28 * 1024 * 1024),
        }),
        ..state_ready.clone()
    };
    let dl_out = render_settled(1040.0, 2400.0, true, |ui, palette| {
        let _ = settings_view::render_settings(
            ui,
            palette,
            &accounts,
            &settings,
            &aws_usage,
            &state_downloading,
            &mut agent_state,
            false,
            false,
            None,
            &settings_view::WebServerUiState::default(),
            &mut settings_view::Section::Updates,
        );
    });
    assert_no_overlapping_text(&dl_out, "settings-updater-downloading");
    assert_no_horizontal_overflow(&dl_out, 1040.0, "settings-updater-downloading");
    let dl_txt = all_visible_text_joined(&dl_out);
    assert!(
        dl_txt.contains("Downloading v0.3.0") && dl_txt.contains("50%"),
        "expected live download progress text, got:\n{dl_txt}"
    );

    // 3. Deferred restart ready (when user was in a dialog) -> shows "Restart Now"
    let state_relaunch = UpdateUiState {
        pending_relaunch: Some(crate::updater::PreparedRelaunch {
            target: crate::updater::InstallTarget::StandaloneBinary {
                executable: std::path::PathBuf::from("/tmp/burnrate"),
            },
            backup_path: std::path::PathBuf::from("/tmp/.burnrate.bak"),
            version_display: "v0.3.0".to_string(),
            release_id: "v0.3.0".to_string(),
        }),
        ..state_ready
    };
    let rel_out = render_settled(1040.0, 2400.0, true, |ui, palette| {
        let _ = settings_view::render_settings(
            ui,
            palette,
            &accounts,
            &settings,
            &aws_usage,
            &state_relaunch,
            &mut agent_state,
            false,
            false,
            None,
            &settings_view::WebServerUiState::default(),
            &mut settings_view::Section::Updates,
        );
    });
    assert_no_overlapping_text(&rel_out, "settings-updater-relaunch");
    assert_no_horizontal_overflow(&rel_out, 1040.0, "settings-updater-relaunch");
    let rel_txt = all_visible_text_joined(&rel_out);
    assert!(
        rel_txt.contains("Restart Now") && rel_txt.contains("ready to relaunch"),
        "expected Restart Now prompt, got:\n{rel_txt}"
    );
}

#[test]
fn settings_agent_integration_card_renders_cleanly_across_themes_and_widths() {
    use std::path::PathBuf;

    use crate::agent_skill::{
        AgentIntegrationStatus, CliLinkStatus, SkillTargetStatus, TargetInstallState,
    };

    let (accounts, _) = sample_accounts_and_snapshots();
    let settings = AppSettings::default();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 3,
        monthly_cap: 60,
    };
    let update_state = UpdateUiState::default();

    let status = AgentIntegrationStatus {
        current_version: "0.2.4".to_string(),
        canonical_path: PathBuf::from("/Users/test/.agents/skills/burnrate/SKILL.md"),
        canonical_installed: true,
        canonical_version: Some("0.2.3".to_string()),
        canonical_needs_update: true,
        targets: vec![
            SkillTargetStatus {
                id: "universal".to_string(),
                display_name: "Universal (~/.agents/skills)".to_string(),
                skills_dir: PathBuf::from("/Users/test/.agents/skills"),
                skill_path: PathBuf::from("/Users/test/.agents/skills/burnrate/SKILL.md"),
                detected: true,
                state: TargetInstallState::UpdateAvailable,
                installed_version: Some("0.2.3".to_string()),
            },
            SkillTargetStatus {
                id: "claude".to_string(),
                display_name: "Claude Code".to_string(),
                skills_dir: PathBuf::from("/Users/test/.claude/skills"),
                skill_path: PathBuf::from("/Users/test/.claude/skills/burnrate/SKILL.md"),
                detected: true,
                state: TargetInstallState::SharedWithUniversal,
                installed_version: Some("0.2.3".to_string()),
            },
            SkillTargetStatus {
                id: "gemini".to_string(),
                display_name: "Gemini CLI & Antigravity".to_string(),
                skills_dir: PathBuf::from("/Users/test/.gemini/skills"),
                skill_path: PathBuf::from("/Users/test/.gemini/skills/burnrate/SKILL.md"),
                detected: true,
                state: TargetInstallState::NotInstalled,
                installed_version: None,
            },
        ],
        cli_link: CliLinkStatus {
            link_path: PathBuf::from("/Users/test/.local/bin/burnrate"),
            current_exe: PathBuf::from("/Applications/Burnrate.app/Contents/MacOS/burnrate"),
            linked_to_current: false,
            symlink_target: None,
            regular_file_exists: false,
            on_path: false,
            local_bin_in_path: true,
        },
    };

    let mut agent_state = AgentIntegrationUiState::default();
    agent_state.sync_from_status(status);
    agent_state.feedback = Some(Ok(
        "Installed Burnrate Agent Skill v0.2.4 (universal, gemini).".to_string(),
    ));

    for (width, dark) in [
        (570.0, true),
        (820.0, true),
        (1040.0, true),
        (1040.0, false),
    ] {
        let tag = format!("settings-agent-card-w={width}-dark={dark}");
        let out = render_settled(width, 2600.0, dark, |ui, palette| {
            let _ = settings_view::render_settings(
                ui,
                palette,
                &accounts,
                &settings,
                &aws_usage,
                &update_state,
                &mut agent_state,
                false,
                false,
                None,
                &settings_view::WebServerUiState::default(),
                &mut settings_view::Section::Agents,
            );
        });
        assert_no_overlapping_text(&out, &tag);
        assert_no_horizontal_overflow(&out, width, &tag);
        let txt = all_visible_text_joined(&out);
        assert!(
            txt.contains("Agent Integration")
                && txt.contains("Install CLI Link")
                && txt.contains("Update Skill")
                && txt.contains("Copy MCP Config")
                && txt.contains("Claude Code")
                && txt.contains("Gemini CLI & Antigravity"),
            "[{tag}] expected full Agent Integration card controls, got:\n{txt}"
        );
    }

    // Tray shortcuts must open Updates without scrolling past other sections.
    #[cfg(feature = "updater")]
    {
        let scrolled_out = render_settled(840.0, 720.0, true, |ui, palette| {
            let _ = settings_view::render_settings(
                ui,
                palette,
                &accounts,
                &settings,
                &aws_usage,
                &update_state,
                &mut agent_state,
                false,
                false,
                None,
                &settings_view::WebServerUiState::default(),
                &mut settings_view::Section::Updates,
            );
        });
        assert_no_overlapping_text(&scrolled_out, "settings-scroll-to-updates");
        let scrolled_txt = all_visible_text_joined(&scrolled_out);
        assert!(
            scrolled_txt.contains("Updates") && scrolled_txt.contains("Check for Updates"),
            "expected Updates to fit a 720px viewport, got:\n{scrolled_txt}"
        );
    }
}

fn sample_update_info() -> crate::models::UpdateInfo {
    crate::models::UpdateInfo {
        version: "0.3.0".to_string(),
        release_id: "v0.3.0".to_string(),
        current_version: "0.2.2".to_string(),
        body: None,
        date: None,
        release_url: "https://github.com/jamesbrink/burnrate/releases/tag/v0.3.0".to_string(),
        download_url: None,
        asset_name: None,
        asset_size: None,
        sha256: None,
        sha256_url: None,
    }
}

#[test]
fn compact_hud_header_with_update_has_no_overlaps() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    let local_usage = sample_local_usage();
    let fetching = HashSet::new();
    let update = sample_update_info();
    for dark in [true, false] {
        let mut expanded: Option<String> = None;
        let out = render_settled_raw(hud::HUD_WIDTH, 460.0, dark, |ui, palette| {
            let _ = hud::render_hud(
                ui,
                palette,
                None,
                &accounts,
                &snapshots,
                Some(&local_usage),
                Some(&update),
                false,
                &fetching,
                &mut expanded,
            );
        });
        let tag = format!("compact-hud-update-dark={dark}");
        assert_no_overlapping_text(&out, &tag);
        assert_no_horizontal_overflow(&out, hud::HUD_WIDTH, &tag);
    }
}

#[test]
fn full_dropdown_header_exposes_dashboard_icon_without_overlaps() {
    let (accounts, snapshots) = sample_accounts_and_snapshots();
    for dark in [true, false] {
        for update in [false, true] {
            let mut workspace = super::workspace::Workspace::default();
            workspace.update_available = update;
            workspace.set_theme(dark);
            let out = render_settled_raw(hud::HUD_WIDTH, 703.0, dark, |ui, _| {
                let _ = workspace.dropdown(ui, &accounts, &snapshots);
            });
            let tag = format!("full-dropdown-dark={dark}-update={update}");
            assert_no_overlapping_text(&out, &tag);
            assert_no_horizontal_overflow(&out, hud::HUD_WIDTH, &tag);
            let text = all_visible_text_joined(&out);
            assert!(text.contains("Compact"), "[{tag}] missing Compact button");
            assert!(text.contains("Open dashboard"), "[{tag}] missing footer");
            assert_eq!(text.contains("Update"), update, "[{tag}] Update button");
        }
    }
}

#[test]
fn settings_web_server_card_has_no_overlaps() {
    let (accounts, _) = sample_accounts_and_snapshots();
    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 0,
        monthly_cap: 60,
    };
    let update_state = UpdateUiState::default();
    let mut agent_state = AgentIntegrationUiState::default();
    let running = settings_view::WebServerUiState {
        listening_addr: Some("0.0.0.0:8765".parse().unwrap()),
        display_url: Some("http://100.80.133.72:8765".to_string()),
        error: None,
        copied_url: true,
    };
    let failed = settings_view::WebServerUiState {
        error: Some("Could not start on 0.0.0.0:8765: Address already in use".to_string()),
        ..Default::default()
    };
    for dark in [true, false] {
        for (width, bind, web) in [
            (980.0, "0.0.0.0", &running),
            (1040.0, "127.0.0.1", &running),
            (980.0, "100.80.133.72", &running),
            (980.0, "0.0.0.0", &failed),
        ] {
            let settings = AppSettings {
                web_server_enabled: true,
                web_server_bind: bind.to_string(),
                ..AppSettings::default()
            };
            let tag = format!("settings-web-{width}-{bind}-dark={dark}");
            let out = render_settled(width, 1700.0, dark, |ui, palette| {
                let _ = settings_view::render_settings(
                    ui,
                    palette,
                    &accounts,
                    &settings,
                    &aws_usage,
                    &update_state,
                    &mut agent_state,
                    false,
                    false,
                    None,
                    web,
                    &mut settings_view::Section::General,
                );
            });
            assert_no_overlapping_text(&out, &tag);
            assert_no_horizontal_overflow(&out, width, &tag);
            let text = all_visible_text_joined(&out);
            for expected in [
                "Mobile web view",
                "Who can connect",
                "Port",
                "Allow refresh from the phone",
            ] {
                assert!(text.contains(expected), "[{tag}] missing {expected:?}");
            }
            if web.error.is_none() {
                assert!(text.contains("http://100.80.133.72:8765"), "[{tag}] URL");
                assert!(
                    text.contains("Open") && text.contains("Copied"),
                    "[{tag}] buttons"
                );
            } else {
                assert!(text.contains("Address already in use"), "[{tag}] error");
            }
        }
    }
    let disabled = AppSettings::default();
    let out = render_settled(980.0, 1700.0, true, |ui, palette| {
        let _ = settings_view::render_settings(
            ui,
            palette,
            &accounts,
            &disabled,
            &aws_usage,
            &update_state,
            &mut agent_state,
            false,
            false,
            None,
            &settings_view::WebServerUiState::default(),
            &mut settings_view::Section::General,
        );
    });
    let text = all_visible_text_joined(&out);
    assert!(text.contains("Mobile web view") && !text.contains("Who can connect"));
}
