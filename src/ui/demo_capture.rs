//! Debug-only showcase screenshot generator (`burnrate debug capture-demo <out_dir>`).
//!
//! Renders real Burnrate egui views with synthetic demo data (zero personal credentials
//! or spend) using `eframe` + `wgpu` + native OS fonts and saves Retina PNGs for the
//! README and VitePress documentation site.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, mpsc},
};

use chrono::{Duration, Utc};
use egui::{
    CornerRadius, Frame, Margin, Pos2, RichText, Stroke, Vec2, ViewportBuilder, ViewportCommand,
};

use crate::models::{
    AccountView, AppSettings, AwsApiUsageStats, LocalDailyUsage, LocalModelUsage, LocalProjectCost,
    LocalToolUsage, LocalUsageReport, ProviderKind, ProviderLocalUsage, RefreshPolicy,
    SecretStorageMode, SnapshotStatus, SubscriptionPlan, SubscriptionSnapshot, UsageBucketSnapshot,
    UsageSnapshot,
};

use super::{
    NavTab,
    dashboard::{self, DashboardFilter},
    hud, insights_view, load_logo_texture, render_sidebar_nav_item,
    settings_view::{self, UpdateUiState},
    theme::{self, Palette},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureScene {
    Dashboard,
    Insights,
    Settings,
    Hud,
}

impl CaptureScene {
    const ALL: [Self; 4] = [Self::Dashboard, Self::Insights, Self::Settings, Self::Hud];

    fn filename(self) -> &'static str {
        match self {
            Self::Dashboard => "preferences.png",
            Self::Insights => "insights.png",
            Self::Settings => "settings.png",
            Self::Hud => "tray.png",
        }
    }

    fn size(self, hud_h: f32) -> Vec2 {
        match self {
            Self::Dashboard | Self::Insights | Self::Settings => Vec2::new(1080.0, 720.0),
            Self::Hud => Vec2::new(hud::HUD_WIDTH, hud_h),
        }
    }
}

pub(crate) fn run(out_dir: PathBuf) -> i32 {
    if let Err(err) = std::fs::create_dir_all(&out_dir) {
        eprintln!(
            "capture-demo: failed to create {}: {err}",
            out_dir.display()
        );
        return 1;
    }

    let (accounts, snapshots, local_usage, aws_usage) = demo_data();
    let hud_h = hud::ideal_hud_height(&accounts, &snapshots, Some(&local_usage), None, 740.0);

    let viewport = ViewportBuilder::default()
        .with_title("Burnrate Demo Capture")
        .with_inner_size([1080.0, 720.0])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_active(true);

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let res = eframe::run_native(
        "Burnrate Demo Capture",
        options,
        Box::new(move |cc| {
            theme::install_system_fonts(&cc.egui_ctx);
            let palette = Palette::dark();
            theme::apply_theme(&cc.egui_ctx, palette);
            let logo = load_logo_texture(&cc.egui_ctx);
            let (shot_tx, shot_rx) = mpsc::channel();
            Ok(Box::new(DemoCaptureApp {
                out_dir,
                palette,
                logo,
                accounts,
                snapshots,
                local_usage,
                aws_usage,
                settings: AppSettings::default(),
                update_state: UpdateUiState::default(),
                scene_idx: 0,
                settle_frames: 0,
                screenshot_sent: false,
                shot_tx,
                shot_rx,
                hud_height: hud_h,
                filter: DashboardFilter::All,
                search: String::new(),
                expanded_id: None,
            }))
        }),
    );

    match res {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("capture-demo: eframe error: {err}");
            1
        }
    }
}

struct DemoCaptureApp {
    out_dir: PathBuf,
    palette: Palette,
    logo: Option<egui::TextureHandle>,
    accounts: Vec<AccountView>,
    snapshots: Vec<UsageSnapshot>,
    local_usage: LocalUsageReport,
    aws_usage: AwsApiUsageStats,
    settings: AppSettings,
    update_state: UpdateUiState,
    scene_idx: usize,
    settle_frames: u8,
    screenshot_sent: bool,
    shot_tx: mpsc::Sender<Arc<egui::ColorImage>>,
    shot_rx: mpsc::Receiver<Arc<egui::ColorImage>>,
    hud_height: f32,
    filter: DashboardFilter,
    search: String,
    expanded_id: Option<String>,
}

impl eframe::App for DemoCaptureApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::TRANSPARENT.to_array()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.send_viewport_cmd(ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let Some(&scene) = CaptureScene::ALL.get(self.scene_idx) else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };

        // Check if screenshot arrived from previous frame
        if let Ok(img) = self.shot_rx.try_recv() {
            let path = self.out_dir.join(scene.filename());
            let [w, h] = img.resolution();
            let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
            if let Err(err) =
                image::save_buffer(&path, &raw, w as u32, h as u32, image::ColorType::Rgba8)
            {
                eprintln!("capture-demo: failed saving {}: {err}", path.display());
            } else {
                eprintln!("capture-demo: saved {} ({w}x{h})", path.display());
            }

            self.scene_idx += 1;
            self.settle_frames = 0;
            self.screenshot_sent = false;
            if let Some(&next) = CaptureScene::ALL.get(self.scene_idx) {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(next.size(self.hud_height)));
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            ctx.request_repaint();
            return;
        }

        let palette = self.palette;
        let fetching = HashSet::new();

        match scene {
            CaptureScene::Hud => {
                let (_, frame_h) = hud::render_hud_with_height(
                    ui,
                    palette,
                    self.logo.as_ref(),
                    &self.accounts,
                    &self.snapshots,
                    Some(&self.local_usage),
                    None,
                    false,
                    &fetching,
                    &mut self.expanded_id,
                    740.0,
                );
                let snapped = frame_h.ceil().clamp(240.0, 740.0);
                if (snapped - self.hud_height).abs() > 1.5 && self.settle_frames < 4 {
                    self.hud_height = snapped;
                    ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                        hud::HUD_WIDTH,
                        self.hud_height,
                    )));
                    self.settle_frames = 0;
                    ctx.request_repaint();
                    return;
                }
            }
            CaptureScene::Dashboard | CaptureScene::Insights | CaptureScene::Settings => {
                let active_tab = match scene {
                    CaptureScene::Dashboard => NavTab::Dashboard,
                    CaptureScene::Insights => NavTab::Insights,
                    CaptureScene::Settings => NavTab::Settings,
                    CaptureScene::Hud => unreachable!(),
                };
                self.render_sidebar(ui, active_tab);
                egui::CentralPanel::default()
                    .frame(
                        Frame::NONE
                            .fill(palette.bg_root)
                            .inner_margin(Margin::same(18)),
                    )
                    .show(ui, |ui| match scene {
                        CaptureScene::Dashboard => {
                            let _ = dashboard::render_dashboard(
                                ui,
                                palette,
                                &self.accounts,
                                &self.snapshots,
                                &self.settings,
                                Some(&self.local_usage),
                                &self.aws_usage,
                                false,
                                &fetching,
                                &mut self.filter,
                                &mut self.search,
                                false,
                            );
                        }
                        CaptureScene::Insights => {
                            let _ = insights_view::render_insights(
                                ui,
                                palette,
                                true,
                                Some(&self.local_usage),
                                false,
                            );
                        }
                        CaptureScene::Settings => {
                            let _ = settings_view::render_settings(
                                ui,
                                palette,
                                &self.accounts,
                                &self.settings,
                                &self.aws_usage,
                                &self.update_state,
                                true,
                                false,
                                None,
                            );
                        }
                        CaptureScene::Hud => {}
                    });
            }
        }

        if self.settle_frames == 0 {
            crate::tray::activate_app();
        }
        if self.settle_frames < 6 {
            self.settle_frames += 1;
            ctx.request_repaint();
        } else if !self.screenshot_sent {
            self.screenshot_sent = true;
            let tx = self.shot_tx.clone();
            let wake_ctx = ctx.clone();
            ctx.request_screenshot(move |img| {
                let _ = tx.send(img);
                wake_ctx.request_repaint();
            });
            ctx.request_repaint();
        }
    }
}

impl DemoCaptureApp {
    fn render_sidebar(&self, ui: &mut egui::Ui, active_tab: NavTab) {
        let palette = self.palette;
        let sidebar_resp = egui::Panel::left("demo_sidebar")
            .resizable(false)
            .exact_size(214.0)
            .frame(
                Frame::NONE
                    .fill(palette.bg_sidebar)
                    .inner_margin(Margin::symmetric(14, 16)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if let Some(tex) = &self.logo {
                        ui.add(
                            egui::Image::new((tex.id(), Vec2::splat(32.0)))
                                .corner_radius(CornerRadius::same(7)),
                        );
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(
                            RichText::new("Burnrate")
                                .size(15.5)
                                .strong()
                                .color(palette.fg),
                        );
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(10.5)
                                .color(palette.fg_faint),
                        );
                    });
                });

                ui.add_space(18.0);

                for tab in [
                    NavTab::Dashboard,
                    NavTab::Insights,
                    NavTab::Accounts,
                    NavTab::Settings,
                ] {
                    let _ = render_sidebar_nav_item(ui, palette, tab, active_tab == tab, None);
                    ui.add_space(3.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!("{} enabled accounts", self.accounts.len()))
                            .size(11.0)
                            .color(palette.fg_faint),
                    );
                });
            });

        let srect = sidebar_resp.response.rect;
        ui.painter().line_segment(
            [
                Pos2::new(srect.right() - 0.5, srect.top()),
                Pos2::new(srect.right() - 0.5, srect.bottom()),
            ],
            Stroke::new(1.0, palette.border),
        );
    }
}

fn demo_data() -> (
    Vec<AccountView>,
    Vec<UsageSnapshot>,
    LocalUsageReport,
    AwsApiUsageStats,
) {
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
            aws_monthly_budget_usd: (provider == ProviderKind::Aws).then_some(250.0),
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
            "claude-1",
            ProviderKind::ClaudeCode,
            "Claude Code",
            Some("alex@acme.dev"),
        ),
        make_acc(
            "codex-1",
            ProviderKind::Codex,
            "Codex",
            Some("alex@acme.dev"),
        ),
        make_acc(
            "agy-1",
            ProviderKind::Antigravity,
            "Antigravity",
            Some("alex@acme.dev"),
        ),
        make_acc("or-1", ProviderKind::OpenRouter, "OpenRouter", None),
        make_acc("rp-1", ProviderKind::Runpod, "Runpod", None),
        make_acc("gh-1", ProviderKind::Copilot, "GitHub Copilot", None),
        make_acc("aws-1", ProviderKind::Aws, "AWS Prod", None),
        make_acc("pi-1", ProviderKind::Pi, "Pi", None),
    ];

    let snapshots = vec![
        UsageSnapshot {
            account_id: "claude-1".to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude Code".to_string(),
            status: SnapshotStatus::Healthy,
            email: Some("alex@acme.dev".to_string()),
            subscription: Some(SubscriptionSnapshot {
                plan: SubscriptionPlan::Max,
                plan_label: "Max 20x".to_string(),
                rate_limit_tier: None,
                extra_usage_enabled: Some(true),
                source: "claude".to_string(),
            }),
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "5h".to_string(),
                    label: "5-hour window".to_string(),
                    window: Some("5h".to_string()),
                    used: 24.0,
                    limit: Some(100.0),
                    remaining: Some(76.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::hours(3) + Duration::minutes(42)),
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "weekly".to_string(),
                    label: "Weekly".to_string(),
                    window: Some("weekly".to_string()),
                    used: 41.0,
                    limit: Some(100.0),
                    remaining: Some(59.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::days(4) + Duration::hours(11)),
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "codex-1".to_string(),
            provider: ProviderKind::Codex,
            label: "Codex".to_string(),
            status: SnapshotStatus::Healthy,
            email: Some("alex@acme.dev".to_string()),
            subscription: Some(SubscriptionSnapshot {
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
                used: 31.0,
                limit: Some(100.0),
                remaining: Some(69.0),
                unit: "%".to_string(),
                reset_at: Some(now + Duration::days(5) + Duration::hours(9)),
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "agy-1".to_string(),
            provider: ProviderKind::Antigravity,
            label: "Antigravity".to_string(),
            status: SnapshotStatus::Healthy,
            email: Some("alex@acme.dev".to_string()),
            subscription: Some(SubscriptionSnapshot {
                plan: SubscriptionPlan::Max,
                plan_label: "Ultra".to_string(),
                rate_limit_tier: None,
                extra_usage_enabled: None,
                source: "agy".to_string(),
            }),
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "gemini-pro".to_string(),
                    label: "Gemini 3.1 Pro".to_string(),
                    window: Some("weekly".to_string()),
                    used: 38.0,
                    limit: Some(100.0),
                    remaining: Some(62.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::days(5) + Duration::hours(21)),
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "flash".to_string(),
                    label: "Gemini 3 Flash".to_string(),
                    window: Some("5h".to_string()),
                    used: 12.0,
                    limit: Some(100.0),
                    remaining: Some(88.0),
                    unit: "%".to_string(),
                    reset_at: Some(now + Duration::hours(4)),
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "or-1".to_string(),
            provider: ProviderKind::OpenRouter,
            label: "OpenRouter".to_string(),
            status: SnapshotStatus::Warning,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "credits".to_string(),
                label: "Credits".to_string(),
                window: None,
                used: 121.40,
                limit: Some(150.0),
                remaining: Some(28.60),
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Warning,
            }],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "rp-1".to_string(),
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
                    remaining: Some(89.50),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "burn".to_string(),
                    label: "Current burn".to_string(),
                    window: None,
                    used: 0.44,
                    limit: None,
                    remaining: None,
                    unit: "USD/hr".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "gh-1".to_string(),
            provider: ProviderKind::Copilot,
            label: "GitHub Copilot".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: Some(SubscriptionSnapshot {
                plan: SubscriptionPlan::Pro,
                plan_label: "Pro".to_string(),
                rate_limit_tier: None,
                extra_usage_enabled: None,
                source: "copilot".to_string(),
            }),
            usage_buckets: vec![UsageBucketSnapshot {
                id: "premium".to_string(),
                label: "Premium requests".to_string(),
                window: Some("month".to_string()),
                used: 84.0,
                limit: Some(300.0),
                remaining: Some(216.0),
                unit: "requests".to_string(),
                reset_at: Some(now + Duration::days(19) + Duration::hours(14)),
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: None,
            fetched_at: now - Duration::seconds(20),
        },
        UsageSnapshot {
            account_id: "aws-1".to_string(),
            provider: ProviderKind::Aws,
            label: "AWS Prod".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![
                UsageBucketSnapshot {
                    id: "aws-mtd".to_string(),
                    label: "Month-to-date".to_string(),
                    window: Some("month".to_string()),
                    used: 86.20,
                    limit: Some(250.0),
                    remaining: Some(163.80),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
                UsageBucketSnapshot {
                    id: "bedrock".to_string(),
                    label: "Bedrock".to_string(),
                    window: Some("month".to_string()),
                    used: 52.40,
                    limit: None,
                    remaining: None,
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Healthy,
                },
            ],
            quota: None,
            message: Some("Cached · 1 CE request ($0.01) · Manual-only".to_string()),
            fetched_at: now - Duration::hours(3),
        },
        UsageSnapshot {
            account_id: "pi-1".to_string(),
            provider: ProviderKind::Pi,
            label: "Pi".to_string(),
            status: SnapshotStatus::Healthy,
            email: None,
            subscription: None,
            usage_buckets: vec![UsageBucketSnapshot {
                id: "local-mtd".to_string(),
                label: "Month-to-date".to_string(),
                window: Some("month".to_string()),
                used: 34.80,
                limit: Some(150.0),
                remaining: Some(115.20),
                unit: "USD".to_string(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            }],
            quota: None,
            message: Some("18 local sessions this month".to_string()),
            fetched_at: now - Duration::seconds(20),
        },
    ];

    let daily_costs = [
        14.2, 22.8, 19.5, 31.4, 28.0, 12.6, 16.9, 38.5, 42.1, 29.4, 46.8, 35.2, 51.0, 27.4,
    ];
    let combined_daily: Vec<LocalDailyUsage> = daily_costs
        .iter()
        .enumerate()
        .map(|(i, &cost)| LocalDailyUsage {
            date: format!("2026-12-{:02}", i + 1),
            cost_usd: cost,
            sessions: 3 + (i % 5) as i64,
        })
        .collect();

    let local_usage = LocalUsageReport {
        available: true,
        message: None,
        providers: vec![
            ProviderLocalUsage {
                provider: Some(ProviderKind::ClaudeCode),
                source_id: "claude-code".to_string(),
                display_name: "Claude Code".to_string(),
                today_cost_usd: 16.40,
                today_sessions: 4,
                week_cost_usd: 158.20,
                month_cost_usd: 412.60,
                projected_month_cost_usd: Some(980.0),
                month_input_tokens: 48_200_000,
                month_output_tokens: 11_400_000,
                month_cache_read_tokens: 1_280_000_000,
                month_cache_creation_tokens: 96_000_000,
                median_turn_duration_ms: Some(24_000.0),
                files_modified_count: 186,
                pr_count: 24,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "shell".to_string(),
                        count: 1_420,
                    },
                    LocalToolUsage {
                        tool: "read".to_string(),
                        count: 1_190,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 740,
                    },
                ],
                top_model: Some("claude-opus-4-6".to_string()),
                model_distribution: vec![
                    LocalModelUsage {
                        model: "claude-opus-4-6".to_string(),
                        sessions: 34,
                        cost_usd: 298.40,
                    },
                    LocalModelUsage {
                        model: "claude-sonnet-4-6".to_string(),
                        sessions: 21,
                        cost_usd: 114.20,
                    },
                ],
                top_projects: vec![
                    LocalProjectCost {
                        project: "jamesbrink/burnrate".to_string(),
                        sessions: 24,
                        cost_usd: 248.10,
                        worktree_count: 2,
                        providers: vec!["claude".to_string()],
                    },
                    LocalProjectCost {
                        project: "utensils/scriber".to_string(),
                        sessions: 14,
                        cost_usd: 164.50,
                        worktree_count: 1,
                        providers: vec!["claude".to_string()],
                    },
                ],
                daily: combined_daily.clone(),
            },
            ProviderLocalUsage {
                provider: Some(ProviderKind::Codex),
                source_id: "codex".to_string(),
                display_name: "Codex".to_string(),
                today_cost_usd: 11.00,
                today_sessions: 3,
                week_cost_usd: 94.60,
                month_cost_usd: 228.90,
                projected_month_cost_usd: Some(540.0),
                month_input_tokens: 31_000_000,
                month_output_tokens: 7_800_000,
                month_cache_read_tokens: 610_000_000,
                month_cache_creation_tokens: 0,
                median_turn_duration_ms: Some(19_000.0),
                files_modified_count: 112,
                pr_count: 14,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "shell".to_string(),
                        count: 880,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 510,
                    },
                ],
                top_model: Some("gpt-5.4-codex".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "gpt-5.4-codex".to_string(),
                    sessions: 29,
                    cost_usd: 228.90,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "jamesbrink/burnrate".to_string(),
                    sessions: 19,
                    cost_usd: 156.40,
                    worktree_count: 1,
                    providers: vec!["codex".to_string()],
                }],
                daily: combined_daily.clone(),
            },
            ProviderLocalUsage {
                provider: Some(ProviderKind::Antigravity),
                source_id: "antigravity".to_string(),
                display_name: "Antigravity".to_string(),
                today_cost_usd: 6.80,
                today_sessions: 2,
                week_cost_usd: 46.20,
                month_cost_usd: 124.50,
                projected_month_cost_usd: Some(295.0),
                month_input_tokens: 14_200_000,
                month_output_tokens: 2_600_000,
                month_cache_read_tokens: 380_000_000,
                month_cache_creation_tokens: 0,
                median_turn_duration_ms: Some(28_000.0),
                files_modified_count: 64,
                pr_count: 8,
                top_tools: vec![
                    LocalToolUsage {
                        tool: "read".to_string(),
                        count: 520,
                    },
                    LocalToolUsage {
                        tool: "edit".to_string(),
                        count: 340,
                    },
                ],
                top_model: Some("gemini-4-neon-high".to_string()),
                model_distribution: vec![LocalModelUsage {
                    model: "gemini-4-neon-high".to_string(),
                    sessions: 18,
                    cost_usd: 124.50,
                }],
                top_projects: vec![LocalProjectCost {
                    project: "jamesbrink/burnrate".to_string(),
                    sessions: 12,
                    cost_usd: 94.20,
                    worktree_count: 0,
                    providers: vec!["antigravity".to_string()],
                }],
                daily: combined_daily.clone(),
            },
        ],
        total_today_cost_usd: 34.20,
        total_week_cost_usd: 299.00,
        total_month_cost_usd: 766.00,
        total_projected_month_cost_usd: Some(1_815.0),
        total_today_sessions: 9,
        total_month_input_tokens: 93_400_000,
        total_month_output_tokens: 21_800_000,
        total_month_cache_read_tokens: 2_270_000_000,
        total_month_cache_creation_tokens: 96_000_000,
        median_turn_duration_ms: Some(24_000.0),
        total_files_modified: 362,
        total_prs: 46,
        top_tools: vec![
            LocalToolUsage {
                tool: "shell".to_string(),
                count: 2_300,
            },
            LocalToolUsage {
                tool: "read".to_string(),
                count: 1_710,
            },
            LocalToolUsage {
                tool: "edit".to_string(),
                count: 1_590,
            },
            LocalToolUsage {
                tool: "search".to_string(),
                count: 920,
            },
            LocalToolUsage {
                tool: "mcp".to_string(),
                count: 410,
            },
        ],
        top_projects: vec![
            LocalProjectCost {
                project: "jamesbrink/burnrate".to_string(),
                sessions: 55,
                cost_usd: 498.70,
                worktree_count: 3,
                providers: vec![
                    "antigravity".to_string(),
                    "claude".to_string(),
                    "codex".to_string(),
                ],
            },
            LocalProjectCost {
                project: "utensils/scriber".to_string(),
                sessions: 14,
                cost_usd: 164.50,
                worktree_count: 1,
                providers: vec!["claude".to_string()],
            },
        ],
        combined_daily,
        generated_at: now,
    };

    let aws_usage = AwsApiUsageStats {
        month_key: "2026-12".to_string(),
        requests_used: 4,
        monthly_cap: 60,
    };

    (accounts, snapshots, local_usage, aws_usage)
}
