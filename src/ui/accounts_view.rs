//! Accounts management view, native Add/Edit account dialog, and interactive Login / Device-Auth dialog.

use egui::{
    Color32, ComboBox, CornerRadius, Frame, Margin, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
    containers::Sides,
};

use crate::{
    models::{
        AWS_COST_PER_REQUEST_USD, AWS_MIN_REFRESH_INTERVAL_SECS, AccountInput,
        AccountNotificationConfig, AccountView, AppSettings, AwsCategoryConfig, AwsCostFilter,
        BucketNotificationRule, CopilotPlan, LoginMethod, ProviderCategory, ProviderKind,
        RefreshPolicy, SecretStorageMode, SnapshotStatus, UsageSnapshot, estimate_aws_monthly_cost,
        format_duration_short,
    },
    providers::aws,
};

use super::{format, theme::Palette, widgets};

pub(crate) enum AccountsAction {
    DetectAccounts,
    SaveAccount(Box<AccountInput>),
    ToggleAccount {
        id: String,
        enabled: bool,
    },
    RemoveAccount(String),
    LogoutAccount(String),
    ReorderAccounts(Vec<String>),
    OpenDetail(String),
    OpenAddAccount,
    EditAccount(String),
    OpenSettings,
    StartLogin {
        provider: ProviderKind,
        method: LoginMethod,
        label: String,
        reauth_id: Option<String>,
        draft_refresh_policy: Option<RefreshPolicy>,
        draft_notifications: Option<AccountNotificationConfig>,
        draft_monthly_budget_usd: Option<f64>,
    },
    SubmitLoginCode {
        id: String,
        code: String,
    },
    CancelLogin(String),
}

#[derive(Debug, Clone)]
pub(crate) struct AccountEditorState {
    pub editing_id: Option<String>,
    pub provider: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub endpoint_override: String,
    pub secret_storage: SecretStorageMode,
    pub secret_input: String,
    pub reveal_secret: bool,
    pub aws_profile: String,
    pub aws_region: String,
    pub monthly_budget_str: String,
    pub aws_categories: Vec<AwsCategoryConfig>,
    pub new_cat_label: String,
    pub new_cat_service: String,
    pub copilot_plan: Option<CopilotPlan>,
    pub copilot_custom_str: String,
    pub refresh_policy: RefreshPolicy,
    pub notifications: AccountNotificationConfig,
    pub confirm_remove: bool,
    pub error: Option<String>,
    pub last_snapshot_error: Option<String>,
    pub has_managed_cli_dir: bool,
    pub aws_profiles_cache: Vec<String>,
}

impl AccountEditorState {
    pub(crate) fn new_blank(default_notification_pct: f64) -> Self {
        Self::new_for_provider(default_notification_pct, ProviderKind::ClaudeCode)
    }
    pub(crate) fn new_for_provider(default_notification_pct: f64, kind: ProviderKind) -> Self {
        let mut notifications = AccountNotificationConfig::default();
        seed_notification_buckets(&mut notifications, kind, None, default_notification_pct);
        Self {
            editing_id: None,
            provider: kind,
            label: kind.display_name().to_owned(),
            enabled: true,
            endpoint_override: String::new(),
            secret_storage: SecretStorageMode::Keyring,
            secret_input: String::new(),
            reveal_secret: false,
            aws_profile: String::new(),
            aws_region: "us-east-1".to_string(),
            monthly_budget_str: String::new(),
            aws_categories: Vec::new(),
            new_cat_label: String::new(),
            new_cat_service: String::new(),
            copilot_plan: Some(CopilotPlan::Pro),
            copilot_custom_str: String::new(),
            refresh_policy: RefreshPolicy::Inherit,
            notifications,
            confirm_remove: false,
            error: None,
            last_snapshot_error: None,
            has_managed_cli_dir: false,
            aws_profiles_cache: aws::discover_aws_profiles(),
        }
    }

    pub(crate) fn from_account(
        acc: &AccountView,
        snapshot: Option<&UsageSnapshot>,
        default_notification_pct: f64,
    ) -> Self {
        let budget = if acc.provider == ProviderKind::Aws {
            acc.aws_monthly_budget_usd.or(acc.monthly_budget_usd)
        } else {
            acc.monthly_budget_usd.or(acc.aws_monthly_budget_usd)
        };
        let last_snapshot_error = snapshot
            .filter(|s| matches!(s.status, SnapshotStatus::Error | SnapshotStatus::Stale))
            .and_then(|s| s.message.clone());
        let mut notifications = acc.notifications.clone();
        seed_notification_buckets(
            &mut notifications,
            acc.provider,
            snapshot,
            default_notification_pct,
        );
        Self {
            editing_id: Some(acc.id.clone()),
            provider: acc.provider,
            label: acc.label.clone(),
            enabled: acc.enabled,
            endpoint_override: acc.endpoint_override.clone().unwrap_or_default(),
            secret_storage: acc.secret_storage,
            secret_input: String::new(),
            reveal_secret: false,
            aws_profile: acc.aws_profile.clone().unwrap_or_default(),
            aws_region: acc
                .aws_region
                .clone()
                .unwrap_or_else(|| "us-east-1".to_string()),
            monthly_budget_str: budget.map(|v| format!("{v}")).unwrap_or_default(),
            aws_categories: acc.aws_categories.clone(),
            new_cat_label: String::new(),
            new_cat_service: String::new(),
            copilot_plan: acc.copilot_plan,
            copilot_custom_str: acc
                .copilot_custom_limit
                .map(|v| format!("{v}"))
                .unwrap_or_default(),
            refresh_policy: acc.refresh_policy,
            notifications,
            confirm_remove: false,
            error: None,
            last_snapshot_error,
            has_managed_cli_dir: acc.config_dir.is_some(),
            aws_profiles_cache: aws::discover_aws_profiles(),
        }
    }

    fn to_input(&self, global_default_notification_pct: f64) -> Result<AccountInput, String> {
        let label = self.label.trim();
        if label.is_empty() {
            return Err("Account label cannot be empty.".to_string());
        }
        let budget = parse_opt_f64(&self.monthly_budget_str, "Monthly budget")?;
        let copilot_custom = parse_opt_f64(&self.copilot_custom_str, "Custom Copilot limit")?;
        let endpoint = non_empty(&self.endpoint_override);
        let secret = non_empty(&self.secret_input);

        // Only persist per-bucket overrides that actually differ from each bucket's
        // default threshold so untouched accounts keep tracking Settings threshold changes!
        let mut notifications = self.notifications.clone();
        notifications.bucket_rules.retain(|r| {
            let bucket_default = crate::models::default_bucket_threshold_pct(
                &r.bucket_key,
                global_default_notification_pct,
            );
            !r.enabled || (r.threshold_used_pct - bucket_default).abs() > 0.01
        });

        Ok(AccountInput {
            id: self.editing_id.clone(),
            provider: self.provider,
            label: label.to_string(),
            enabled: self.enabled,
            endpoint_override: endpoint,
            secret_storage: self.secret_storage,
            secret,
            aws_profile: if self.provider == ProviderKind::Aws {
                non_empty(&self.aws_profile)
            } else {
                None
            },
            aws_region: if self.provider == ProviderKind::Aws {
                non_empty(&self.aws_region)
            } else {
                None
            },
            aws_monthly_budget_usd: if self.provider == ProviderKind::Aws {
                budget
            } else {
                None
            },
            aws_categories: if self.provider == ProviderKind::Aws {
                self.aws_categories.clone()
            } else {
                Vec::new()
            },
            copilot_plan: if self.provider == ProviderKind::Copilot {
                self.copilot_plan
            } else {
                None
            },
            copilot_custom_limit: if self.provider == ProviderKind::Copilot {
                copilot_custom
            } else {
                None
            },
            refresh_policy: self.refresh_policy,
            monthly_budget_usd: budget,
            notifications,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ActiveLoginUi {
    pub account_id: String,
    pub provider: ProviderKind,
    pub method: LoginMethod,
    pub url: Option<String>,
    pub device_code: Option<String>,
    pub needs_code: bool,
    pub code_input: String,
    pub log_lines: Vec<String>,
    pub error: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_accounts(
    ui: &mut Ui,
    palette: Palette,
    accounts: &[AccountView],
    snapshots: &[UsageSnapshot],
    settings: &AppSettings,
    confirm_delete_id: &mut Option<String>,
    busy: bool,
) -> Option<AccountsAction> {
    let mut action = None;

    Sides::new().shrink_left().show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new("Accounts")
                        .size(23.0)
                        .strong()
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(
                        "Manage multi-account sign-ins, API keys, device auth, local harnesses, and per-account refresh policies",
                    )
                    .size(12.0)
                    .color(palette.fg_soft),
                );
            });
        },
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                if widgets::primary_button(ui, palette, "+ Add Account").clicked() {
                    action = Some(AccountsAction::OpenAddAccount);
                }
                if widgets::subtle_button(ui, palette, "Detect Local", !busy).clicked() {
                    action = Some(AccountsAction::DetectAccounts);
                }
            });
        },
    );

    ui.add_space(14.0);

    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if accounts.is_empty() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "No accounts configured yet. Click Detect Local to discover installed harnesses, or + Add Account.",
                    )
                    .color(palette.fg_soft),
                );
            });
            return;
        }

        ui.spacing_mut().item_spacing.y = 8.0;

        let drag_state_id = egui::Id::unique("burnrate_accounts_drag_id");
        let mut dragging_id: Option<String> =
            ui.ctx().data(|d| d.get_temp::<String>(drag_state_id));
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            dragging_id = None;
        }
        let mut dragging_from_idx = dragging_id
            .as_deref()
            .and_then(|id| accounts.iter().position(|a| a.id == id));
        if dragging_from_idx.is_none() {
            dragging_id = None;
        }

        let mut row_rects: Vec<egui::Rect> = Vec::with_capacity(accounts.len());
        let mut started_drag_id: Option<String> = None;

        for (idx, account) in accounts.iter().enumerate() {
            let is_being_dragged = dragging_from_idx == Some(idx);
            let snap = snapshots.iter().find(|s| s.account_id == account.id);
            let row_hover_id = ui.make_persistent_id(("account_row_hover", account.id.as_str()));
            let was_hovered = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(row_hover_id).unwrap_or(false));
            let mut frame = widgets::card_frame(palette);
            if is_being_dragged {
                frame = frame
                    .fill(palette.bg_card_hover)
                    .stroke(Stroke::new(1.5, palette.accent));
            } else if was_hovered {
                frame = frame
                    .fill(palette.bg_card_hover)
                    .stroke(Stroke::new(1.0, palette.border_strong));
            } else if !account.enabled {
                frame = frame
                    .fill(palette.bg_sidebar)
                    .stroke(Stroke::new(1.0, palette.border_subtle));
            }

            let mut left_open_clicked = false;
            let mut grip_rect = egui::Rect::NOTHING;
            let mut right_controls_rect = egui::Rect::NOTHING;
            let card_resp = frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let grip_resp = widgets::drag_grip_handle(
                                ui,
                                palette,
                                is_being_dragged,
                                ("account_drag_grip", account.id.as_str()),
                            );
                            grip_rect = grip_resp.rect;
                            if grip_resp.drag_started() {
                                started_drag_id = Some(account.id.clone());
                            }

                            let ident_resp = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                widgets::provider_badge(ui, account.provider, false);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let mut badge_reserve = 0.0;
                                        if account.auto_detected {
                                            badge_reserve += 36.0;
                                        }
                                        if account.provider.is_billable() {
                                            badge_reserve += 52.0;
                                        }
                                        let label_max_w =
                                            (ui.available_width() - badge_reserve).max(48.0);
                                        ui.scope(|ui| {
                                            ui.set_max_width(label_max_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&account.label)
                                                        .size(14.0)
                                                        .strong()
                                                        .color(palette.fg),
                                                )
                                                .truncate(),
                                            );
                                        });
                                        if account.auto_detected {
                                            ui.label(
                                                RichText::new("Auto")
                                                    .size(10.5)
                                                    .strong()
                                                    .color(palette.accent),
                                            );
                                        }
                                        if account.provider.is_billable() {
                                            ui.label(
                                                RichText::new("Billable")
                                                    .size(10.5)
                                                    .strong()
                                                    .color(palette.warn),
                                            );
                                        }
                                    });
                                    let mut meta =
                                        vec![account.provider.display_name().to_string()];
                                    if let Some(email) = &account.email {
                                        meta.push(email.clone());
                                    }
                                    let refresh_label = if account.provider.is_billable()
                                        && account.refresh_policy == RefreshPolicy::Inherit
                                    {
                                        format!(
                                            "Default ({})",
                                            settings.aws_default_policy.label()
                                        )
                                    } else {
                                        account.refresh_policy.label()
                                    };
                                    meta.push(format!("Refresh: {refresh_label}"));
                                    if let Some(profile) = &account.aws_profile {
                                        meta.push(format!("Profile: {profile}"));
                                    }
                                    if account.has_secret {
                                        meta.push(match account.secret_storage {
                                            SecretStorageMode::Keyring => {
                                                "Keyring vault".to_string()
                                            }
                                            SecretStorageMode::Plaintext => "Plaintext".to_string(),
                                        });
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(meta.join(" · "))
                                                .size(11.5)
                                                .color(palette.fg_soft),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                            let click_resp = ui
                                .interact(
                                    ident_resp.response.rect,
                                    ui.make_persistent_id(("account_row_click", account.id.as_str())),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Click to view usage details & insights");
                            if click_resp.clicked() && dragging_from_idx.is_none() {
                                left_open_clicked = true;
                            }
                        });
                    },
                    |ui| {
                        // Sides lays out right slot right-to-left, so add rightmost control first
                        // to render visually left-to-right as:
                        // [usage bar / error pill] [✓] [Re-auth] [Edit] [Remove].
                        let right_resp = ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            if confirm_delete_id.as_deref() == Some(account.id.as_str()) {
                                // RTL right slot: add rightmost button first -> renders [Keep] [Confirm Remove]
                                let is_managed_logout = account.config_dir.is_some()
                                    && account.provider.supports_browser_login();
                                let confirm_lbl = if is_managed_logout {
                                    "Confirm Sign Out"
                                } else {
                                    "Confirm Remove"
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(confirm_lbl)
                                                .size(12.0)
                                                .strong()
                                                .color(palette.crit),
                                        )
                                        .fill(palette.crit_bg)
                                        .stroke(Stroke::new(1.0, palette.crit))
                                        .corner_radius(CornerRadius::same(7)),
                                    )
                                    .clicked()
                                {
                                    *confirm_delete_id = None;
                                    action = Some(if is_managed_logout {
                                        AccountsAction::LogoutAccount(account.id.clone())
                                    } else {
                                        AccountsAction::RemoveAccount(account.id.clone())
                                    });
                                }
                                if widgets::subtle_button(ui, palette, "Keep", true).clicked() {
                                    *confirm_delete_id = None;
                                }
                            } else {
                                let is_managed_logout = account.config_dir.is_some()
                                    && account.provider.supports_browser_login();
                                let remove_btn = ui.add(
                                    egui::Button::new(
                                        RichText::new("Remove").size(12.0).color(palette.crit),
                                    )
                                    .fill(palette.bg_elevated)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(7)),
                                );
                                let remove_btn = if is_managed_logout {
                                    remove_btn.on_hover_text(
                                        "Signs out and removes this isolated account",
                                    )
                                } else {
                                    remove_btn
                                };
                                if remove_btn.clicked() {
                                    *confirm_delete_id = Some(account.id.clone());
                                }
                                if widgets::subtle_button(ui, palette, "Edit", true).clicked() {
                                    action = Some(AccountsAction::EditAccount(account.id.clone()));
                                }
                                if account.can_reauth()
                                    && widgets::subtle_button(ui, palette, "Re-auth", true)
                                        .on_hover_text("Re-authenticate in place via provider CLI")
                                        .clicked()
                                {
                                    action = Some(AccountsAction::StartLogin {
                                        provider: account.provider,
                                        method: LoginMethod::Browser,
                                        label: account.label.clone(),
                                        reauth_id: Some(account.id.clone()),
                                        draft_refresh_policy: None,
                                        draft_notifications: None,
                                        draft_monthly_budget_usd: None,
                                    });
                                }
                                let mut enabled = account.enabled;
                                if widgets::toggle_switch(ui, palette, &mut enabled)
                                    .on_hover_text(if account.enabled {
                                        "Enabled — click to pause monitoring"
                                    } else {
                                        "Disabled — click to resume monitoring"
                                    })
                                    .changed()
                                {
                                    action = Some(AccountsAction::ToggleAccount {
                                        id: account.id.clone(),
                                        enabled,
                                    });
                                }
                                ui.add_space(6.0);
                                if render_account_row_status(ui, palette, account, snap)
                                    && dragging_from_idx.is_none()
                                {
                                    action = Some(AccountsAction::OpenDetail(account.id.clone()));
                                }
                            }
                        });
                        right_controls_rect = right_resp.response.rect;
                    },
                );
            });
            let hovered_now = ui.rect_contains_pointer(card_resp.response.rect);
            ui.ctx()
                .data_mut(|d| d.insert_temp(row_hover_id, hovered_now));
            if hovered_now
                && dragging_from_idx.is_none()
                && !ui.rect_contains_pointer(grip_rect)
                && !ui.rect_contains_pointer(right_controls_rect)
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if ui.input(|i| i.pointer.primary_clicked()) {
                    left_open_clicked = true;
                }
            }
            if left_open_clicked && action.is_none() {
                action = Some(AccountsAction::OpenDetail(account.id.clone()));
            }
            row_rects.push(card_resp.response.rect);
        }

        if let Some(new_drag) = started_drag_id {
            dragging_from_idx = accounts.iter().position(|a| a.id == new_drag);
            dragging_id = Some(new_drag);
        }

        if let Some(from_idx) = dragging_from_idx {
            let pointer_pos = ui.input(|i| i.pointer.interact_pos());
            let pointer_down = ui.input(|i| i.pointer.primary_down());

            let drop_slot = pointer_pos
                .map(|pos| compute_drop_slot(&row_rects, pos.y))
                .unwrap_or(from_idx);

            if pointer_down {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if drop_slot != from_idx && drop_slot != from_idx + 1 && !row_rects.is_empty() {
                    let y = if drop_slot == 0 {
                        row_rects[0].top() - 4.0
                    } else if drop_slot >= row_rects.len() {
                        row_rects[row_rects.len() - 1].bottom() + 4.0
                    } else {
                        (row_rects[drop_slot - 1].bottom() + row_rects[drop_slot].top()) * 0.5
                    };
                    let left = row_rects[0].left() + 8.0;
                    let right = row_rects[0].right() - 8.0;
                    let painter = ui.painter();
                    painter.line_segment(
                        [egui::Pos2::new(left, y), egui::Pos2::new(right, y)],
                        egui::Stroke::new(2.5, palette.accent),
                    );
                    painter.circle_filled(egui::Pos2::new(left, y), 4.0, palette.accent);
                    painter.circle_filled(egui::Pos2::new(right, y), 4.0, palette.accent);
                }
            } else {
                let ids: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
                if let Some(reordered) = compute_reordered_ids(&ids, from_idx, drop_slot) {
                    action = Some(AccountsAction::ReorderAccounts(reordered));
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

/// Renders an inline usage bar + compact value, or a crisp error/status badge on
/// an Accounts list row. Returns `true` when clicked to open Account Details.
fn render_account_row_status(
    ui: &mut Ui,
    palette: Palette,
    account: &AccountView,
    snapshot: Option<&UsageSnapshot>,
) -> bool {
    if !account.enabled {
        paint_compact_badge(ui, "Disabled", palette.fg_faint, palette.bg_elevated, None);
        return false;
    }

    let Some(snap) = snapshot else {
        paint_compact_badge(ui, "Pending", palette.fg_faint, palette.bg_elevated, None);
        return false;
    };

    match snap.status {
        SnapshotStatus::Error => {
            let raw = snap.message.as_deref().unwrap_or("Error");
            let badge = format::hud_error_badge(raw);
            let tip = format!(
                "{}\n\nClick to view full error & insights",
                format::concise_error_message(raw)
            );
            paint_compact_badge(ui, &badge, palette.crit, palette.crit_bg, Some(&tip))
        }
        SnapshotStatus::Stale => {
            let raw = snap.message.as_deref().unwrap_or("Showing cached data");
            let tip = format!(
                "{}\n\nClick to view details",
                format::concise_error_message(raw)
            );
            let buckets = format::display_buckets(snap);
            if let Some(primary) = format::pick_primary_bucket(&buckets) {
                let compact = format::format_compact_bucket_value(primary);
                let label = if primary.id.eq_ignore_ascii_case("aws-projected") {
                    format!("Stale · Proj {compact}")
                } else {
                    format!("Stale · {compact}")
                };
                paint_compact_badge(ui, &label, palette.warn, palette.warn_bg, Some(&tip))
            } else {
                paint_compact_badge(ui, "Stale", palette.warn, palette.warn_bg, Some(&tip))
            }
        }
        SnapshotStatus::ManualPending => paint_compact_badge(
            ui,
            "Manual",
            palette.info,
            palette.info_bg,
            Some("Manual fetch policy — click to view account"),
        ),
        SnapshotStatus::NotConfigured => paint_compact_badge(
            ui,
            "Not configured",
            palette.fg_faint,
            palette.bg_elevated,
            Some("Click to view account details"),
        ),
        SnapshotStatus::Healthy | SnapshotStatus::Warning | SnapshotStatus::Exhausted => {
            let buckets = format::display_buckets(snap);
            let Some(primary) = format::pick_primary_bucket(&buckets) else {
                let (fg, bg) = palette.status_colors(snap.status);
                return paint_compact_badge(
                    ui,
                    snap.status.short_label(),
                    fg,
                    bg,
                    Some("Click to view usage details & insights"),
                );
            };

            let (status_fg, _) = palette.status_colors(primary.status);
            let compact = format::format_compact_bucket_value(primary);
            let val_text = if primary.id.eq_ignore_ascii_case("aws-projected") {
                format!("Proj {compact}")
            } else {
                compact
            };
            let val_color = match primary.status {
                SnapshotStatus::Warning | SnapshotStatus::Exhausted | SnapshotStatus::Error => {
                    status_fg
                }
                _ => palette.fg,
            };
            let frac = format::bucket_bar_fraction(primary);

            // Paint exact-sized `[bar] [value] [dot]` directly so it NEVER expands
            // to fill parent width inside `Sides`'s right-to-left slot!
            let font = egui::FontId::proportional(12.0);
            let galley = ui.painter().layout_no_wrap(val_text, font, val_color);
            let bar_w = if frac.is_some() { 54.0 } else { 0.0 };
            let bar_gap = if frac.is_some() { 7.0 } else { 0.0 };
            let dot_gap = 6.0;
            let dot_d = 6.4;
            let total_w = bar_w + bar_gap + galley.size().x + dot_gap + dot_d;
            let total_h = 22.0;

            let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::click());
            let painter = ui.painter();
            let mut cursor_x = rect.left();

            if let Some(f) = frac {
                let bar_h = 5.0;
                let bar_rect = egui::Rect::from_min_size(
                    egui::Pos2::new(cursor_x, rect.center().y - bar_h * 0.5),
                    Vec2::new(bar_w, bar_h),
                );
                let radius = CornerRadius::same(3);
                painter.rect_filled(bar_rect, radius, palette.track);
                let clamped = f.clamp(0.0, 1.0);
                let fill_w = (bar_w * clamped).max(if clamped > 0.0 { 3.5 } else { 0.0 });
                if fill_w > 0.0 {
                    let fill_rect =
                        egui::Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_h));
                    painter.rect_filled(fill_rect, radius, status_fg);
                }
                cursor_x += bar_w + bar_gap;
            }

            let text_pos = egui::Pos2::new(cursor_x, rect.center().y - galley.size().y * 0.5);
            let text_w = galley.size().x;
            painter.galley(text_pos, galley, val_color);
            cursor_x += text_w + dot_gap;

            let dot_center = egui::Pos2::new(cursor_x + dot_d * 0.5, rect.center().y);
            painter.circle_filled(dot_center, dot_d * 0.5, status_fg);

            let summary_lines: Vec<String> = buckets
                .iter()
                .map(|b| format!("{}: {}", b.label, format::format_bucket_value(b)))
                .collect();
            let tip = format!(
                "{}\n\nClick to view usage details & insights",
                summary_lines.join("\n")
            );
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tip)
                .clicked()
        }
    }
}

/// Exact-sized clickable pill badge (`Error`, `Stale`, `Manual`, `Disabled`) that
/// stays compact inside `Sides` right-to-left slots.
fn paint_compact_badge(
    ui: &mut Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    tooltip: Option<&str>,
) -> bool {
    let font = egui::FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let pad_x = 8.0;
    let width = pad_x + galley.size().x + pad_x;
    let height = 21.0;

    let sense = if tooltip.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let radius = CornerRadius::same(10);
    let border = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 72);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let text_pos = egui::Pos2::new(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5);
    painter.galley(text_pos, galley, fg);

    if let Some(tip) = tooltip {
        resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        resp.clicked()
    } else {
        false
    }
}

/// Renders the Add / Edit Account form inside a real native OS dialog viewport.
/// Returns `(optional_action, should_close_window)`.
pub(crate) fn render_account_editor_window(
    ui: &mut Ui,
    palette: Palette,
    state: &mut AccountEditorState,
    settings: &AppSettings,
) -> (Option<AccountsAction>, bool) {
    let mut action = None;
    let mut close_window = false;
    let mut save_clicked = false;
    let mut cancel_clicked = false;
    let mut start_remove_clicked = false;
    let mut keep_clicked = false;
    let mut confirm_remove_clicked = false;
    let is_existing = state.editing_id.is_some();
    let is_managed_logout =
        is_existing && state.provider.supports_browser_login() && state.has_managed_cli_dir;
    let confirming = state.confirm_remove;

    // Apple HIG dialog footer: destructive [Remove] far left, [Cancel] [Save Account] far right.
    egui::Panel::bottom("account_editor_footer")
        .frame(
            Frame::NONE
                .fill(palette.bg_sidebar)
                .stroke(Stroke::new(1.0, palette.border))
                .inner_margin(Margin::symmetric(16, 12)),
        )
        .show(ui, |ui| {
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    if is_existing {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if confirming {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Confirm Remove")
                                                .size(12.0)
                                                .strong()
                                                .color(palette.crit),
                                        )
                                        .fill(palette.crit_bg)
                                        .stroke(Stroke::new(1.0, palette.crit))
                                        .corner_radius(CornerRadius::same(7)),
                                    )
                                    .clicked()
                                {
                                    confirm_remove_clicked = true;
                                }
                                if widgets::subtle_button(ui, palette, "Keep", true).clicked() {
                                    keep_clicked = true;
                                }
                            } else {
                                let label = if is_managed_logout {
                                    "Sign Out & Remove"
                                } else {
                                    "Remove Account"
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(label).size(12.0).color(palette.crit),
                                        )
                                        .fill(palette.bg_elevated)
                                        .stroke(Stroke::new(1.0, palette.border))
                                        .corner_radius(CornerRadius::same(7)),
                                    )
                                    .clicked()
                                {
                                    start_remove_clicked = true;
                                }
                            }
                        });
                    }
                },
                |ui| {
                    // Sides right slot is RTL, so add rightmost button first to render
                    // native macOS order left-to-right: [Cancel] [Save Account].
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if widgets::primary_button(ui, palette, "Save Account").clicked() {
                            save_clicked = true;
                        }
                        if widgets::subtle_button(ui, palette, "Cancel", true).clicked() {
                            cancel_clicked = true;
                        }
                    });
                },
            );
        });

    let mut body_consumed_enter = false;
    egui::CentralPanel::default()
        .frame(
            Frame::NONE
                .fill(palette.bg_root)
                .inner_margin(Margin::same(16)),
        )
        .show(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let (modal_action, enter_consumed) =
                        render_editor_body(ui, palette, state, settings);
                    body_consumed_enter = enter_consumed;
                    if let Some(modal_action) = modal_action {
                        // Opening Settings should preserve the unsaved editor draft!
                        if !matches!(modal_action, AccountsAction::OpenSettings) {
                            close_window = true;
                        }
                        action = Some(modal_action);
                    }
                });
        });

    // Support pressing Return to save (when no popup is open, not confirming delete,
    // and Enter wasn't consumed by an inline sub-control like adding an AWS category).
    if !save_clicked
        && !cancel_clicked
        && !confirming
        && !body_consumed_enter
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.input(|i| i.key_pressed(egui::Key::Enter))
    {
        save_clicked = true;
    }

    if save_clicked {
        match state.to_input(settings.default_notification_threshold_pct) {
            Ok(input) => {
                // Keep editor open until `handle_save_account` succeeds so any keyring/storage
                // error renders inline in `state.error` without losing the user's draft!
                action = Some(AccountsAction::SaveAccount(Box::new(input)));
            }
            Err(err) => state.error = Some(err),
        }
    } else if cancel_clicked {
        close_window = true;
    } else if start_remove_clicked {
        state.confirm_remove = true;
    } else if keep_clicked {
        state.confirm_remove = false;
    } else if confirm_remove_clicked && let Some(ref edit_id) = state.editing_id {
        action = Some(if is_managed_logout {
            AccountsAction::LogoutAccount(edit_id.clone())
        } else {
            AccountsAction::RemoveAccount(edit_id.clone())
        });
        close_window = true;
    }

    (action, close_window)
}

/// Renders the Interactive CLI Login / Device-Auth flow inside a real native OS dialog viewport.
/// Returns `(optional_action, should_close_window)`.
pub(crate) fn render_login_window(
    ui: &mut Ui,
    palette: Palette,
    login: &mut ActiveLoginUi,
) -> (Option<AccountsAction>, bool) {
    let mut action = None;
    let mut close_window = false;

    egui::CentralPanel::default()
        .frame(
            Frame::NONE
                .fill(palette.bg_root)
                .inner_margin(Margin::same(16)),
        )
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    widgets::provider_badge(ui, login.provider, false);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(
                            RichText::new(format!("Sign in — {}", login.provider.display_name()))
                                .size(15.0)
                                .strong()
                                .color(palette.fg),
                        );
                        let method_note = match login.method {
                            LoginMethod::Browser => "Authenticating via official provider CLI…",
                            LoginMethod::DeviceAuth => "Device token authorization in progress…",
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if login.error.is_none() {
                                widgets::throttled_spinner(ui);
                            }
                            ui.label(RichText::new(method_note).size(12.0).color(palette.fg_soft));
                        });
                    });
                });

                if let Some(code) = &login.device_code {
                    widgets::compact_card_frame(palette).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Device Code:").color(palette.fg_soft));
                            ui.label(
                                RichText::new(code)
                                    .size(18.0)
                                    .strong()
                                    .monospace()
                                    .color(palette.ember),
                            );
                            if widgets::subtle_button(ui, palette, "Copy", true).clicked() {
                                ui.ctx().copy_text(code.clone());
                            }
                        });
                    });
                }

                if let Some(url) = &login.url {
                    ui.horizontal(|ui| {
                        if widgets::primary_button(ui, palette, "Open Sign-In URL in Browser")
                            .clicked()
                        {
                            let _ = open::that(url);
                        }
                        if widgets::subtle_button(ui, palette, "Copy URL", true).clicked() {
                            ui.ctx().copy_text(url.clone());
                        }
                    });
                }

                if login.needs_code {
                    ui.label(
                        RichText::new("Paste authentication code from browser:")
                            .strong()
                            .color(palette.fg),
                    );
                    ui.horizontal(|ui| {
                        let edit_resp = ui.text_edit_singleline(&mut login.code_input);
                        let enter_submit =
                            edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (enter_submit
                            || widgets::primary_button(ui, palette, "Submit Code").clicked())
                            && !login.code_input.trim().is_empty()
                        {
                            action = Some(AccountsAction::SubmitLoginCode {
                                id: login.account_id.clone(),
                                code: login.code_input.clone(),
                            });
                        }
                    });
                }

                if !login.log_lines.is_empty() {
                    egui::CollapsingHeader::new(
                        RichText::new("CLI Output")
                            .size(12.0)
                            .color(palette.fg_soft),
                    )
                    .default_open(login.error.is_some())
                    .show(ui, |ui| {
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                                for line in &login.log_lines {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(line)
                                                .size(11.0)
                                                .monospace()
                                                .color(palette.fg_soft),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        });
                    });
                }

                if let Some(err) = &login.error {
                    ui.add(
                        egui::Label::new(RichText::new(err).size(12.0).color(palette.crit)).wrap(),
                    );
                }

                ui.add_space(4.0);
                if widgets::subtle_button(ui, palette, "Cancel Sign-In", true).clicked() {
                    close_window = true;
                    action = Some(AccountsAction::CancelLogin(login.account_id.clone()));
                }
            });
        });

    (action, close_window)
}

pub(super) fn render_editor_body(
    ui: &mut Ui,
    palette: Palette,
    state: &mut AccountEditorState,
    settings: &AppSettings,
) -> (Option<AccountsAction>, bool) {
    let mut quick_action = None;
    let mut enter_consumed = false;

    // Show full raw error diagnostics when drilling into an errored account.
    if let Some(raw_err) = &state.last_snapshot_error {
        egui::Frame::NONE
            .fill(palette.crit_bg)
            .stroke(egui::Stroke::new(1.0, palette.crit))
            .corner_radius(egui::CornerRadius::same(9))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(
                                RichText::new("Last Error Details")
                                    .size(12.0)
                                    .strong()
                                    .color(palette.crit),
                            );
                        },
                        |ui| {
                            if ui.small_button("Copy Error").clicked() {
                                ui.ctx().copy_text(raw_err.clone());
                            }
                        },
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(raw_err)
                                .size(11.0)
                                .monospace()
                                .color(palette.fg),
                        )
                        .selectable(true)
                        .wrap(),
                    );
                });
            });
        ui.add_space(8.0);
    }

    // Aligned 2-column identity section (categorized 18-provider picker + Label + Enabled)
    egui::Grid::new("account_editor_identity_grid")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .min_col_width(110.0)
        .show(ui, |ui| {
            ui.label(RichText::new("Provider").color(palette.fg_soft));
            if state.editing_id.is_some() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    widgets::provider_badge(ui, state.provider, true);
                    ui.label(RichText::new(state.provider.display_name()).strong());
                });
            } else {
                let prev = state.provider;
                ComboBox::from_id_salt("editor_provider_combo")
                    .selected_text(state.provider.display_name())
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for &(cat, heading) in &[
                            (
                                ProviderCategory::QuotaHarness,
                                "Subscriptions & Quota Harnesses",
                            ),
                            (ProviderCategory::CloudAndApi, "Cloud Billing & Direct APIs"),
                            (ProviderCategory::LocalHarness, "Local Coding Agents"),
                        ] {
                            ui.label(
                                RichText::new(heading)
                                    .size(11.0)
                                    .strong()
                                    .color(palette.fg_faint),
                            );
                            for &kind in ProviderKind::ALL.iter().filter(|k| k.category() == cat) {
                                ui.selectable_value(&mut state.provider, kind, kind.display_name());
                            }
                            ui.separator();
                        }
                    });
                if state.provider != prev {
                    if state.label.trim().is_empty() || state.label == prev.display_name() {
                        state.label = state.provider.display_name().to_string();
                    }
                    // Never carry over another provider's API key / endpoint into the new provider.
                    state.secret_input.clear();
                    state.endpoint_override.clear();
                    state.reveal_secret = false;
                    // Inherit resolves to Settings' AWS default (Daily 24h) while keeping
                    // new AWS accounts enrolled in the global AWS schedule.
                    state.refresh_policy = RefreshPolicy::Inherit;
                    state.notifications.bucket_rules.clear();
                    seed_notification_buckets(
                        &mut state.notifications,
                        state.provider,
                        None,
                        settings.default_notification_threshold_pct,
                    );
                }
            }
            ui.end_row();

            ui.label(RichText::new("Label").color(palette.fg_soft));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut state.label).desired_width(220.0));
                widgets::toggle_switch(ui, palette, &mut state.enabled);
                ui.label(
                    RichText::new(if state.enabled { "Enabled" } else { "Disabled" })
                        .size(12.0)
                        .color(palette.fg_soft),
                );
            });
            ui.end_row();
        });

    // Quick interactive sign-in options (preserves configured schedule/budget/notifications!)
    if state.editing_id.is_none()
        && (state.provider.supports_browser_login() || state.provider.supports_device_login())
    {
        ui.add_space(6.0);
        widgets::compact_card_frame(palette).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Interactive CLI Sign-In (Recommended for Multi-Account)")
                    .size(12.0)
                    .strong()
                    .color(palette.accent),
            );
            ui.add_space(4.0);
            let draft_budget = parse_opt_f64(&state.monthly_budget_str, "Monthly budget")
                .ok()
                .flatten();
            let draft_notifs = {
                let mut n = state.notifications.clone();
                n.bucket_rules.retain(|r| {
                    !r.enabled
                        || (r.threshold_used_pct - settings.default_notification_threshold_pct)
                            .abs()
                            > 0.01
                });
                n
            };
            ui.horizontal_wrapped(|ui| {
                if state.provider.supports_browser_login()
                    && widgets::primary_button(ui, palette, "Sign In via Browser").clicked()
                {
                    quick_action = Some(AccountsAction::StartLogin {
                        provider: state.provider,
                        method: LoginMethod::Browser,
                        label: state.label.clone(),
                        reauth_id: None,
                        draft_refresh_policy: Some(state.refresh_policy),
                        draft_notifications: Some(draft_notifs.clone()),
                        draft_monthly_budget_usd: draft_budget,
                    });
                }
                if state.provider.supports_device_login()
                    && widgets::subtle_button(ui, palette, "Sign In via Device Token", true)
                        .clicked()
                {
                    quick_action = Some(AccountsAction::StartLogin {
                        provider: state.provider,
                        method: LoginMethod::DeviceAuth,
                        label: state.label.clone(),
                        reauth_id: None,
                        draft_refresh_policy: Some(state.refresh_policy),
                        draft_notifications: Some(draft_notifs),
                        draft_monthly_budget_usd: draft_budget,
                    });
                }
            });
            if state.provider == ProviderKind::ClaudeCode {
                ui.label(
                    RichText::new(
                        "Or paste a long-lived `claude setup-token` (`sk-ant-oat01-...`) in the secret field below.",
                    )
                    .size(11.0)
                    .color(palette.fg_faint),
                );
            }
        });
    } else if let Some(ref edit_id) = state.editing_id
        && state.provider.supports_device_login()
    {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::subtle_button(ui, palette, "Re-auth via Device Token", true).clicked() {
                quick_action = Some(AccountsAction::StartLogin {
                    provider: state.provider,
                    method: LoginMethod::DeviceAuth,
                    label: state.label.clone(),
                    reauth_id: Some(edit_id.clone()),
                    draft_refresh_policy: None,
                    draft_notifications: None,
                    draft_monthly_budget_usd: None,
                });
            }
        });
    }

    // Per-account refresh policy (AWS gets custom interval dial + live monthly API cost readout)
    ui.add_space(6.0);
    if state.provider.is_billable() {
        let budget_opt = parse_opt_f64(&state.monthly_budget_str, "Monthly budget")
            .ok()
            .flatten();
        let aws_req_est = aws::estimate_requests_for(&state.aws_categories, budget_opt);
        ui.label(
            RichText::new("Refresh schedule (AWS Cost Explorer)")
                .size(12.5)
                .strong()
                .color(palette.fg),
        );
        ui.add_space(4.0);
        aws_refresh_policy_editor(
            ui,
            palette,
            "account_aws_refresh_policy",
            &mut state.refresh_policy,
            true,
            settings.aws_default_policy,
            aws_req_est,
            settings.aws_monthly_request_cap,
        );
    } else {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Refresh policy:").color(palette.fg_soft));
            refresh_policy_combo(
                ui,
                "account_refresh_policy",
                &mut state.refresh_policy,
                true,
            );
        });
    }

    // Secret / API Key / Long-lived Token section (with Show/Hide toggle)
    if state.provider.supports_manual_secret() {
        ui.add_space(6.0);
        ui.label(
            RichText::new(state.provider.secret_hint())
                .size(11.5)
                .color(palette.fg_soft),
        );
        ui.horizontal(|ui| {
            ui.label(RichText::new("Secret:").color(palette.fg_soft));
            ui.add(
                egui::TextEdit::singleline(&mut state.secret_input)
                    .password(!state.reveal_secret)
                    .hint_text(if state.editing_id.is_some() {
                        "Leave blank to keep existing secret"
                    } else {
                        "Paste token or API key"
                    })
                    .desired_width(250.0),
            );
            let toggle_txt = if state.reveal_secret { "Hide" } else { "Show" };
            if widgets::subtle_button(ui, palette, toggle_txt, true).clicked() {
                state.reveal_secret = !state.reveal_secret;
            }
        });
    }

    // AWS-specific fields
    if state.provider == ProviderKind::Aws {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("AWS Profile:");
            ui.add(
                egui::TextEdit::singleline(&mut state.aws_profile)
                    .hint_text("Default credential chain")
                    .desired_width(170.0),
            );
            if !state.aws_profiles_cache.is_empty() {
                ComboBox::from_id_salt("aws_discovered_profiles")
                    .selected_text("Pick discovered…")
                    .show_ui(ui, |ui| {
                        for prof in &state.aws_profiles_cache {
                            if ui
                                .selectable_label(state.aws_profile == *prof, prof)
                                .clicked()
                            {
                                state.aws_profile = prof.clone();
                            }
                        }
                    });
            }
        });
        ui.horizontal(|ui| {
            ui.label("AWS Region:");
            ui.add(egui::TextEdit::singleline(&mut state.aws_region).desired_width(140.0));
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Service Cost Categories (derived from the single SERVICE query at $0 extra)",
            )
            .size(11.5)
            .color(palette.fg_soft),
        );
        let mut remove_idx = None;
        for (i, cat) in state.aws_categories.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut cat.enabled, &cat.label);
                if let AwsCostFilter::Dimension { values, .. } = &cat.filter
                    && !values.is_empty()
                {
                    ui.label(
                        RichText::new(format!("({})", values.join(", ")))
                            .size(11.0)
                            .color(palette.fg_faint),
                    );
                }
                if ui.small_button("×").clicked() {
                    remove_idx = Some(i);
                }
            });
        }
        if let Some(i) = remove_idx {
            state.aws_categories.remove(i);
        }
        ui.horizontal(|ui| {
            let lbl_resp = ui.add(
                egui::TextEdit::singleline(&mut state.new_cat_label)
                    .hint_text("Label (e.g. Bedrock)")
                    .desired_width(130.0),
            );
            let svc_resp = ui.add(
                egui::TextEdit::singleline(&mut state.new_cat_service)
                    .hint_text("AWS Service (e.g. Amazon Bedrock)")
                    .desired_width(190.0),
            );
            let enter_in_cat = (lbl_resp.lost_focus() || svc_resp.lost_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter_in_cat {
                enter_consumed = true;
            }
            if (ui.small_button("+ Add").clicked() || enter_in_cat)
                && !state.new_cat_label.trim().is_empty()
                && !state.new_cat_service.trim().is_empty()
            {
                let label = state.new_cat_label.trim().to_string();
                let mut base_id = label
                    .to_ascii_lowercase()
                    .replace(|c: char| !c.is_ascii_alphanumeric(), "-")
                    .trim_matches('-')
                    .to_string();
                if base_id.is_empty() {
                    base_id = "category".to_string();
                }
                let mut id = base_id.clone();
                let mut suffix = 2usize;
                while state.aws_categories.iter().any(|c| c.id == id) {
                    id = format!("{base_id}-{suffix}");
                    suffix += 1;
                }
                state.aws_categories.push(AwsCategoryConfig {
                    id,
                    label,
                    enabled: true,
                    filter: AwsCostFilter::Dimension {
                        key: "SERVICE".to_string(),
                        values: vec![state.new_cat_service.trim().to_string()],
                    },
                    group_by: None,
                });
                state.new_cat_label.clear();
                state.new_cat_service.clear();
            }
        });
    }

    // Copilot plan fields
    if state.provider == ProviderKind::Copilot {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Copilot Plan:");
            let current_text = state
                .copilot_plan
                .map(|p| p.label())
                .unwrap_or("None (no limit)");
            ComboBox::from_id_salt("copilot_plan_combo")
                .selected_text(current_text)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.copilot_plan, None, "None (no limit)");
                    for &plan in CopilotPlan::ALL {
                        let txt = match plan.monthly_limit() {
                            Some(limit) => format!("{} ({limit:.0} req/mo)", plan.label()),
                            None => plan.label().to_string(),
                        };
                        ui.selectable_value(&mut state.copilot_plan, Some(plan), txt);
                    }
                });
        });
        if state.copilot_plan == Some(CopilotPlan::Custom) {
            ui.horizontal(|ui| {
                ui.label("Custom monthly limit:");
                ui.add(
                    egui::TextEdit::singleline(&mut state.copilot_custom_str)
                        .hint_text("e.g. 500")
                        .desired_width(100.0),
                );
            });
        }
    }

    // Monthly USD budget (AWS, Anthropic API, OpenAI API, Local Harnesses)
    if state.provider.supports_monthly_budget() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Monthly Budget (USD):");
            ui.add(
                egui::TextEdit::singleline(&mut state.monthly_budget_str)
                    .hint_text("Optional (e.g. 100)")
                    .desired_width(130.0),
            );
        });
        if state.provider == ProviderKind::Aws {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Setting a budget enables AWS Cost Explorer month-end forecast (+$0.01/fetch) and alerts when projected to exceed 100%.",
                    )
                    .size(11.0)
                    .color(palette.fg_faint),
                )
                .wrap(),
            );
        }
    }

    // Collapsible Advanced section (Endpoint Override + Secret Storage mode)
    let show_endpoint = !state.provider.is_local_harness()
        && state.provider != ProviderKind::Aws
        && state.provider != ProviderKind::Antigravity;
    let show_storage = state.provider.supports_manual_secret();
    if show_endpoint || show_storage {
        ui.add_space(6.0);
        let default_open = !state.endpoint_override.is_empty()
            || state.secret_storage == SecretStorageMode::Plaintext;
        egui::CollapsingHeader::new(
            RichText::new("Advanced (Endpoint & Secret Storage)")
                .size(12.0)
                .color(palette.fg_soft),
        )
        .default_open(default_open)
        .show(ui, |ui| {
            if show_storage {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Secret storage:").color(palette.fg_soft));
                    ui.radio_value(
                        &mut state.secret_storage,
                        SecretStorageMode::Keyring,
                        "OS Keyring (recommended)",
                    );
                    ui.radio_value(
                        &mut state.secret_storage,
                        SecretStorageMode::Plaintext,
                        "Plaintext in SQLite",
                    );
                });
            }
            if show_endpoint {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Endpoint Override:").color(palette.fg_soft));
                    ui.add(
                        egui::TextEdit::singleline(&mut state.endpoint_override)
                            .hint_text("Optional HTTPS (or localhost) URL")
                            .desired_width(250.0),
                    );
                });
            }
        });
    }

    // Per-account & per-quota-type Notification thresholds
    ui.add_space(8.0);
    if let Some(notif_action) = render_account_notifications_editor(ui, palette, state, settings) {
        quick_action = Some(notif_action);
    }

    if let Some(err) = &state.error {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(err).color(palette.crit)).wrap());
    }

    (quick_action, enter_consumed)
}

/// Seeds `notifications.bucket_rules` with real live buckets from `snapshot` (or
/// provider default quota windows before the first fetch) while preserving any
/// user-customized rules.
fn seed_notification_buckets(
    notifications: &mut AccountNotificationConfig,
    provider: ProviderKind,
    snapshot: Option<&UsageSnapshot>,
    default_pct: f64,
) {
    let fallback_pct = notifications
        .default_threshold_used_pct
        .unwrap_or(default_pct)
        .clamp(50.0, 100.0);

    let mut live_bounded_buckets: Vec<(String, String)> = Vec::new();
    if let Some(snap) = snapshot {
        for bucket in format::display_buckets(snap) {
            if bucket.id.eq_ignore_ascii_case("local-projected") {
                continue;
            }
            let is_bounded = bucket.unit == "%" || bucket.limit.is_some_and(|l| l > 0.0);
            if is_bounded {
                live_bounded_buckets.push((bucket.id.clone(), bucket.label.clone()));
            }
        }
    }

    let default_buckets = provider.default_notification_buckets();
    if !live_bounded_buckets.is_empty() {
        // Prune stale placeholder rules that match neither live buckets nor known
        // provider default buckets (so custom rules like `aws-projected` survive
        // editing before a snapshot includes that bucket).
        notifications.bucket_rules.retain(|r| {
            live_bounded_buckets.iter().any(|(id, label)| {
                r.bucket_key.eq_ignore_ascii_case(id) || r.label.eq_ignore_ascii_case(label)
            }) || default_buckets.iter().any(|&(key, label)| {
                r.bucket_key.eq_ignore_ascii_case(key) || r.label.eq_ignore_ascii_case(label)
            })
        });
        for (id, label) in live_bounded_buckets {
            if let Some(existing) = notifications.bucket_rules.iter_mut().find(|r| {
                r.bucket_key.eq_ignore_ascii_case(&id) || r.label.eq_ignore_ascii_case(&label)
            }) {
                // Keep checkbox labels fresh (e.g. `Projected month (est.)` -> `Projected month`).
                if existing.bucket_key.eq_ignore_ascii_case(&id) {
                    existing.label = label;
                }
            } else {
                let threshold_used_pct =
                    crate::models::default_bucket_threshold_pct(&id, fallback_pct);
                notifications.bucket_rules.push(BucketNotificationRule {
                    bucket_key: id,
                    label,
                    enabled: true,
                    threshold_used_pct,
                });
            }
        }
        // Also ensure provider default buckets (such as `aws-projected` on budgeted
        // AWS accounts before the first forecast fetch) are visible and editable.
        for &(key, label) in default_buckets {
            let exists = notifications.bucket_rules.iter().any(|r| {
                r.bucket_key.eq_ignore_ascii_case(key) || r.label.eq_ignore_ascii_case(label)
            });
            if !exists {
                let threshold_used_pct =
                    crate::models::default_bucket_threshold_pct(key, fallback_pct);
                notifications.bucket_rules.push(BucketNotificationRule {
                    bucket_key: key.to_string(),
                    label: label.to_string(),
                    enabled: true,
                    threshold_used_pct,
                });
            }
        }
    } else {
        for &(key, label) in default_buckets {
            let exists = notifications.bucket_rules.iter().any(|r| {
                r.bucket_key.eq_ignore_ascii_case(key) || r.label.eq_ignore_ascii_case(label)
            });
            if !exists {
                let threshold_used_pct =
                    crate::models::default_bucket_threshold_pct(key, fallback_pct);
                notifications.bucket_rules.push(BucketNotificationRule {
                    bucket_key: key.to_string(),
                    label: label.to_string(),
                    enabled: true,
                    threshold_used_pct,
                });
            }
        }
    }
}

fn render_account_notifications_editor(
    ui: &mut Ui,
    palette: Palette,
    state: &mut AccountEditorState,
    settings: &AppSettings,
) -> Option<AccountsAction> {
    let mut reset_thresholds = false;
    let mut open_settings = false;
    let global_pct = settings
        .default_notification_threshold_pct
        .clamp(50.0, 100.0);

    widgets::compact_card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 7.0;
            Sides::new().shrink_left().show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new("Threshold Notifications")
                            .size(13.0)
                            .strong()
                            .color(palette.fg),
                    );
                },
                |ui| {
                    if widgets::subtle_button(ui, palette, "Reset Thresholds", true)
                        .on_hover_text("Reset alert percentages to Settings default without changing muted rules")
                        .clicked()
                    {
                        reset_thresholds = true;
                    }
                },
            );

            if !settings.notifications_enabled {
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.label(
                            RichText::new("Global notifications are turned off in Settings.")
                                .size(11.5)
                                .color(palette.warn),
                        );
                    },
                    |ui| {
                        if widgets::subtle_button(ui, palette, "Open Settings", true).clicked() {
                            open_settings = true;
                        }
                    },
                );
            }

            ui.checkbox(
                &mut state.notifications.enabled,
                "Enable notifications for this account",
            );

            ui.add_enabled_ui(state.notifications.enabled, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.checkbox(
                    &mut state.notifications.notify_on_reset,
                    "Notify when usage resets (scheduled or early)",
                );
                ui.checkbox(
                    &mut state.notifications.notify_on_error,
                    "Notify on session expiry or account errors",
                );

                if !state.notifications.bucket_rules.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Per-quota alert thresholds (global default: {:.0}% used):",
                            global_pct
                        ))
                        .size(11.5)
                        .color(palette.fg_soft),
                    );
                    for rule in &mut state.notifications.bucket_rules {
                        let rule_enabled = rule.enabled;
                        let bucket_default = crate::models::default_bucket_threshold_pct(
                            &rule.bucket_key,
                            global_pct,
                        );
                        let is_inherited = rule_enabled
                            && (rule.threshold_used_pct - bucket_default).abs() <= 0.01;
                        Sides::new().shrink_left().show(
                            ui,
                            |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.checkbox(&mut rule.enabled, &rule.label);
                                    let tag = if !rule_enabled {
                                        ("Muted", palette.fg_faint)
                                    } else if is_inherited {
                                        ("Default", palette.fg_faint)
                                    } else {
                                        ("Custom", palette.accent)
                                    };
                                    ui.label(RichText::new(tag.0).size(10.5).color(tag.1));
                                });
                            },
                            |ui| {
                                widgets::threshold_slider(
                                    ui,
                                    palette,
                                    ("account_bucket_slider", &rule.bucket_key),
                                    &mut rule.threshold_used_pct,
                                    50.0..=100.0,
                                    5.0,
                                    palette.accent,
                                    rule_enabled,
                                );
                            },
                        );
                    }
                } else {
                    // Fallback account-level threshold slider for balance-only providers
                    // (e.g. Runpod/DeepSeek) before any bounded limit bucket is seen.
                    let mut val = state
                        .notifications
                        .default_threshold_used_pct
                        .unwrap_or(global_pct);
                    let tag = if state.notifications.default_threshold_used_pct.is_some() {
                        "Account threshold (Custom)"
                    } else {
                        "Account threshold (Default)"
                    };
                    Sides::new().shrink_left().show(
                        ui,
                        |ui| {
                            ui.label(RichText::new(tag).size(11.5).color(palette.fg_soft));
                        },
                        |ui| {
                            if widgets::threshold_slider(
                                ui,
                                palette,
                                "account_fallback_threshold_slider",
                                &mut val,
                                50.0..=100.0,
                                5.0,
                                palette.accent,
                                true,
                            )
                            .changed()
                            {
                                state.notifications.default_threshold_used_pct =
                                    if (val - global_pct).abs() <= 0.01 {
                                        None
                                    } else {
                                        Some(val)
                                    };
                            }
                        },
                    );
                }
            });
        });
    });

    if reset_thresholds {
        state.notifications.default_threshold_used_pct = None;
        for rule in &mut state.notifications.bucket_rules {
            rule.threshold_used_pct =
                crate::models::default_bucket_threshold_pct(&rule.bucket_key, global_pct);
        }
    }

    if open_settings {
        Some(AccountsAction::OpenSettings)
    } else {
        None
    }
}

pub(crate) fn refresh_policy_combo(
    ui: &mut Ui,
    id_salt: &str,
    policy: &mut RefreshPolicy,
    include_inherit: bool,
) -> bool {
    let before = *policy;
    ComboBox::from_id_salt(id_salt)
        .selected_text(policy.label())
        .width(170.0)
        .show_ui(ui, |ui| {
            if include_inherit {
                ui.selectable_value(policy, RefreshPolicy::Inherit, "Default (safe)");
            }
            ui.selectable_value(policy, RefreshPolicy::ManualOnly, "Manual only");
            for &(secs, label) in &[
                (300, "Every 5m"),
                (900, "Every 15m"),
                (1_800, "Every 30m"),
                (3_600, "Every 1h"),
                (21_600, "Every 6h"),
                (43_200, "Every 12h"),
                (86_400, "Daily (24h)"),
                (7 * 86_400, "Weekly (7d)"),
            ] {
                ui.selectable_value(policy, RefreshPolicy::Interval { seconds: secs }, label);
            }
        });
    *policy != before
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AwsScheduleMode {
    Inherit,
    Manual,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AwsIntervalUnit {
    Minutes,
    Hours,
    Days,
}

impl AwsIntervalUnit {
    fn label(self) -> &'static str {
        match self {
            Self::Minutes => "minutes",
            Self::Hours => "hours",
            Self::Days => "days",
        }
    }

    fn secs_per_unit(self) -> u64 {
        match self {
            Self::Minutes => 60,
            Self::Hours => 3_600,
            Self::Days => 86_400,
        }
    }

    fn default_amount(self) -> u32 {
        match self {
            Self::Minutes => 30,
            Self::Hours => 6,
            Self::Days => 1,
        }
    }

    fn range(self) -> std::ops::RangeInclusive<u32> {
        match self {
            Self::Minutes => 5..=1_440,
            Self::Hours => 1..=168,
            Self::Days => 1..=30,
        }
    }
}

fn decompose_interval_secs(secs: u64) -> (u32, AwsIntervalUnit) {
    let clamped = secs.max(AWS_MIN_REFRESH_INTERVAL_SECS);
    if clamped.is_multiple_of(86_400) && clamped >= 86_400 {
        (
            ((clamped / 86_400) as u32).clamp(1, 30),
            AwsIntervalUnit::Days,
        )
    } else if clamped.is_multiple_of(3_600) && clamped >= 3_600 {
        (
            ((clamped / 3_600) as u32).clamp(1, 168),
            AwsIntervalUnit::Hours,
        )
    } else {
        (
            ((clamped / 60) as u32).clamp(5, 1_440),
            AwsIntervalUnit::Minutes,
        )
    }
}

/// Intuitive AWS Cost Explorer refresh schedule picker with flexible custom
/// intervals (minutes / hours / days), quick presets, and an always-visible
/// live estimated monthly API cost readout.
#[allow(clippy::too_many_arguments)]
pub(crate) fn aws_refresh_policy_editor(
    ui: &mut Ui,
    palette: Palette,
    id_salt: &str,
    policy: &mut RefreshPolicy,
    include_inherit: bool,
    global_default: RefreshPolicy,
    requests_per_fetch: u32,
    monthly_cap: u32,
) -> bool {
    let before = *policy;
    let unit_mem_id = ui.make_persistent_id((id_salt, "chosen_unit"));

    let mut mode = match *policy {
        RefreshPolicy::Inherit if include_inherit => AwsScheduleMode::Inherit,
        RefreshPolicy::Inherit | RefreshPolicy::ManualOnly => AwsScheduleMode::Manual,
        RefreshPolicy::Interval { .. } => AwsScheduleMode::Custom,
    };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 7.0;

        if include_inherit {
            let default_lbl = format!("Default ({})", global_default.label());
            if widgets::segmented_control(
                ui,
                palette,
                &mut mode,
                &[
                    (AwsScheduleMode::Inherit, default_lbl.as_str()),
                    (AwsScheduleMode::Manual, "Manual only"),
                    (AwsScheduleMode::Custom, "Custom schedule"),
                ],
                false,
            ) {
                ui.ctx()
                    .data_mut(|d| d.remove::<AwsIntervalUnit>(unit_mem_id));
                *policy = match mode {
                    AwsScheduleMode::Inherit => RefreshPolicy::Inherit,
                    AwsScheduleMode::Manual => RefreshPolicy::ManualOnly,
                    AwsScheduleMode::Custom => match before {
                        RefreshPolicy::Interval { seconds } => RefreshPolicy::Interval {
                            seconds: seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS),
                        },
                        _ => RefreshPolicy::Interval { seconds: 86_400 },
                    },
                };
            }
        } else if widgets::segmented_control(
            ui,
            palette,
            &mut mode,
            &[
                (AwsScheduleMode::Manual, "Manual only (Safest)"),
                (AwsScheduleMode::Custom, "Scheduled"),
            ],
            false,
        ) {
            ui.ctx()
                .data_mut(|d| d.remove::<AwsIntervalUnit>(unit_mem_id));
            *policy = match mode {
                AwsScheduleMode::Inherit | AwsScheduleMode::Manual => RefreshPolicy::ManualOnly,
                AwsScheduleMode::Custom => match before {
                    RefreshPolicy::Interval { seconds } => RefreshPolicy::Interval {
                        seconds: seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS),
                    },
                    _ => RefreshPolicy::Interval { seconds: 86_400 },
                },
            };
        }

        if let RefreshPolicy::Interval { seconds } = *policy {
            let clamped_secs = seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS);
            let stored_unit: Option<AwsIntervalUnit> = ui.ctx().data(|d| d.get_temp(unit_mem_id));
            let mut unit = stored_unit.unwrap_or_else(|| decompose_interval_secs(clamped_secs).1);
            let prev_unit = unit;
            let range = unit.range();
            let mut amount =
                ((clamped_secs / unit.secs_per_unit()) as u32).clamp(*range.start(), *range.end());

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new("Check every")
                        .size(12.0)
                        .color(palette.fg_soft),
                );
                let drag_resp = ui.add(
                    egui::DragValue::new(&mut amount)
                        .range(unit.range())
                        .speed(0.15)
                        .clamp_existing_to_range(true),
                );
                ComboBox::from_id_salt((id_salt, "unit"))
                    .selected_text(if amount == 1 {
                        unit.label().trim_end_matches('s')
                    } else {
                        unit.label()
                    })
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for &u in &[
                            AwsIntervalUnit::Minutes,
                            AwsIntervalUnit::Hours,
                            AwsIntervalUnit::Days,
                        ] {
                            ui.selectable_value(&mut unit, u, u.label());
                        }
                    });
                if unit != prev_unit {
                    // Use a sane default for the newly selected unit (e.g. 30m, 6h, 1d)
                    // instead of clamping `1 day` into `5 minutes` ($86.40/mo)!
                    amount = unit.default_amount();
                    ui.ctx().data_mut(|d| d.insert_temp(unit_mem_id, unit));
                    let new_secs = (u64::from(amount) * unit.secs_per_unit())
                        .max(AWS_MIN_REFRESH_INTERVAL_SECS);
                    *policy = RefreshPolicy::Interval { seconds: new_secs };
                } else if drag_resp.changed() {
                    ui.ctx().data_mut(|d| d.insert_temp(unit_mem_id, unit));
                    let new_secs = (u64::from(amount) * unit.secs_per_unit())
                        .max(AWS_MIN_REFRESH_INTERVAL_SECS);
                    *policy = RefreshPolicy::Interval { seconds: new_secs };
                }
            });

            // Quick 1-click presets from 30 minutes up to Weekly
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.spacing_mut().item_spacing.y = 4.0;
                for &(preset_secs, preset_label) in &[
                    (1_800u64, "30m"),
                    (3_600, "1h"),
                    (21_600, "6h"),
                    (43_200, "12h"),
                    (86_400, "Daily"),
                    (3 * 86_400, "3d"),
                    (7 * 86_400, "Weekly"),
                ] {
                    let active = *policy
                        == RefreshPolicy::Interval {
                            seconds: preset_secs,
                        };
                    let fill = if active {
                        palette.accent_soft
                    } else {
                        palette.bg_elevated
                    };
                    let stroke_col = if active {
                        palette.accent
                    } else {
                        palette.border_subtle
                    };
                    let text_col = if active {
                        palette.accent
                    } else {
                        palette.fg_soft
                    };
                    let btn =
                        egui::Button::new(RichText::new(preset_label).size(11.0).color(text_col))
                            .fill(fill)
                            .stroke(Stroke::new(1.0, stroke_col))
                            .corner_radius(CornerRadius::same(6));
                    if ui.add(btn).clicked() {
                        let (_, preset_unit) = decompose_interval_secs(preset_secs);
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(unit_mem_id, preset_unit));
                        *policy = RefreshPolicy::Interval {
                            seconds: preset_secs,
                        };
                    }
                }
            });
        }

        // Always-visible live monthly cost box (including for Default and Manual)
        render_aws_cost_box(
            ui,
            palette,
            *policy,
            global_default,
            requests_per_fetch,
            monthly_cap,
        );
    });

    *policy != before
}

fn render_aws_cost_box(
    ui: &mut Ui,
    palette: Palette,
    policy: RefreshPolicy,
    global_default: RefreshPolicy,
    requests_per_fetch: u32,
    monthly_cap: u32,
) {
    let per_fetch = requests_per_fetch.max(1);
    let per_fetch_usd = f64::from(per_fetch) * AWS_COST_PER_REQUEST_USD;
    let effective = if policy == RefreshPolicy::Inherit {
        global_default
    } else {
        policy
    };
    let inherited_prefix = if policy == RefreshPolicy::Inherit {
        format!("Using Settings default ({}) · ", global_default.label())
    } else {
        String::new()
    };

    let (headline, subtext, cap_warning, fg, bg) = match effective {
        RefreshPolicy::ManualOnly | RefreshPolicy::Inherit => (
            "Estimated API cost: $0.00/mo automatically".to_string(),
            format!(
                "{inherited_prefix}{per_fetch} req (~${per_fetch_usd:.2}) only when you click Fetch."
            ),
            None,
            palette.ok,
            palette.ok_bg,
        ),
        RefreshPolicy::Interval { seconds } => {
            let (est_reqs, est_usd) = estimate_aws_monthly_cost(effective, per_fetch);
            let exceeds_cap = monthly_cap > 0 && est_reqs > monthly_cap;
            let cap_warn = exceeds_cap.then(|| {
                format!(
                    "Exceeds your {monthly_cap} req/mo (${:.2}) cap — automatic polling pauses once reached.",
                    f64::from(monthly_cap) * AWS_COST_PER_REQUEST_USD
                )
            });
            let (fg, bg) = if est_usd >= 5.0 || exceeds_cap {
                (palette.crit, palette.crit_bg)
            } else if est_usd >= 1.0 {
                (palette.warn, palette.warn_bg)
            } else {
                (palette.ok, palette.ok_bg)
            };
            (
                format!("Estimated API cost: ~${est_usd:.2}/mo"),
                format!(
                    "{inherited_prefix}Every {} · ~{est_reqs} req/mo ({per_fetch} req/fetch × $0.01).",
                    format_duration_short(seconds.max(AWS_MIN_REFRESH_INTERVAL_SECS))
                ),
                cap_warn,
                fg,
                bg,
            )
        }
    };

    let border = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 80);
    Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(RichText::new(&headline).size(12.0).strong().color(fg)).wrap(),
                );
                ui.add(
                    egui::Label::new(RichText::new(&subtext).size(11.0).color(palette.fg_soft))
                        .wrap(),
                );
                if let Some(warn) = cap_warning {
                    ui.add(
                        egui::Label::new(
                            RichText::new(warn).size(11.0).strong().color(palette.crit),
                        )
                        .wrap(),
                    );
                }
            });
        });
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn parse_opt_f64(raw: &str, field: &str) -> Result<Option<f64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val = trimmed
        .parse::<f64>()
        .map_err(|_| format!("{field} must be a positive number."))?;
    if !val.is_finite() || val <= 0.0 {
        return Err(format!("{field} must be greater than zero."));
    }
    Ok(Some(val))
}

fn compute_drop_slot(row_rects: &[egui::Rect], pointer_y: f32) -> usize {
    for (idx, rect) in row_rects.iter().enumerate() {
        if pointer_y < rect.center().y {
            return idx;
        }
    }
    row_rects.len()
}

/// Reorders `ids` by moving `from_idx` into insertion slot `drop_slot` (`0..=ids.len()`).
/// Returns `None` if the drop leaves order unchanged.
fn compute_reordered_ids(ids: &[String], from_idx: usize, drop_slot: usize) -> Option<Vec<String>> {
    if from_idx >= ids.len() || drop_slot == from_idx || drop_slot == from_idx + 1 {
        return None;
    }
    let mut next = ids.to_vec();
    let item = next.remove(from_idx);
    let insert_at = if drop_slot > from_idx {
        drop_slot - 1
    } else {
        drop_slot
    }
    .min(next.len());
    next.insert(insert_at, item);
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_reorder_moves_items_up_down_and_ignores_no_op_drops() {
        let ids: Vec<String> = ["a", "b", "c", "d"].into_iter().map(String::from).collect();

        // Dropping in the slot immediately before or after the same item is a no-op.
        assert_eq!(compute_reordered_ids(&ids, 1, 1), None);
        assert_eq!(compute_reordered_ids(&ids, 1, 2), None);

        // Dragging "b" (idx 1) to the very bottom (slot 4) -> ["a", "c", "d", "b"]
        assert_eq!(
            compute_reordered_ids(&ids, 1, 4).unwrap(),
            vec!["a", "c", "d", "b"]
        );

        // Dragging "d" (idx 3) to the very top (slot 0) -> ["d", "a", "b", "c"]
        assert_eq!(
            compute_reordered_ids(&ids, 3, 0).unwrap(),
            vec!["d", "a", "b", "c"]
        );

        // Dragging "a" (idx 0) past "b" (slot 2) -> ["b", "a", "c", "d"]
        assert_eq!(
            compute_reordered_ids(&ids, 0, 2).unwrap(),
            vec!["b", "a", "c", "d"]
        );
    }
}
