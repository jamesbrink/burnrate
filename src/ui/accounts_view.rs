//! Accounts management view, Add/Edit account modal, and interactive Login / Device-Auth modal.

use egui::{ComboBox, RichText, ScrollArea, Ui, containers::Sides};

use crate::{
    models::{
        AWS_COST_PER_REQUEST_USD, AccountInput, AccountView, AwsCategoryConfig, AwsCostFilter,
        CopilotPlan, LoginMethod, ProviderKind, RefreshPolicy, SecretStorageMode,
    },
    providers::aws,
};

use super::{theme::Palette, widgets};

pub(crate) enum AccountsAction {
    DetectAccounts,
    SaveAccount(AccountInput),
    ToggleAccount {
        id: String,
        enabled: bool,
    },
    RemoveAccount(String),
    LogoutAccount(String),
    ReorderAccounts(Vec<String>),
    StartLogin {
        provider: ProviderKind,
        method: LoginMethod,
        label: String,
        reauth_id: Option<String>,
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
    pub aws_profile: String,
    pub aws_region: String,
    pub monthly_budget_str: String,
    pub aws_categories: Vec<AwsCategoryConfig>,
    pub new_cat_label: String,
    pub new_cat_service: String,
    pub copilot_plan: Option<CopilotPlan>,
    pub copilot_custom_str: String,
    pub refresh_policy: RefreshPolicy,
    pub error: Option<String>,
    pub last_snapshot_error: Option<String>,
    pub has_managed_cli_dir: bool,
    pub aws_profiles_cache: Vec<String>,
}

impl AccountEditorState {
    pub(crate) fn new_blank() -> Self {
        Self {
            editing_id: None,
            provider: ProviderKind::ClaudeCode,
            label: "Claude Code".to_string(),
            enabled: true,
            endpoint_override: String::new(),
            secret_storage: SecretStorageMode::Keyring,
            secret_input: String::new(),
            aws_profile: String::new(),
            aws_region: "us-east-1".to_string(),
            monthly_budget_str: String::new(),
            aws_categories: Vec::new(),
            new_cat_label: String::new(),
            new_cat_service: String::new(),
            copilot_plan: Some(CopilotPlan::Pro),
            copilot_custom_str: String::new(),
            refresh_policy: RefreshPolicy::Inherit,
            error: None,
            last_snapshot_error: None,
            has_managed_cli_dir: false,
            aws_profiles_cache: aws::discover_aws_profiles(),
        }
    }

    pub(crate) fn from_account(acc: &AccountView, last_snapshot_error: Option<String>) -> Self {
        let budget = if acc.provider == ProviderKind::Aws {
            acc.aws_monthly_budget_usd.or(acc.monthly_budget_usd)
        } else {
            acc.monthly_budget_usd.or(acc.aws_monthly_budget_usd)
        };
        Self {
            editing_id: Some(acc.id.clone()),
            provider: acc.provider,
            label: acc.label.clone(),
            enabled: acc.enabled,
            endpoint_override: acc.endpoint_override.clone().unwrap_or_default(),
            secret_storage: acc.secret_storage,
            secret_input: String::new(),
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
            error: None,
            last_snapshot_error,
            has_managed_cli_dir: acc.config_dir.is_some(),
            aws_profiles_cache: aws::discover_aws_profiles(),
        }
    }

    fn to_input(&self) -> Result<AccountInput, String> {
        let label = self.label.trim();
        if label.is_empty() {
            return Err("Account label cannot be empty.".to_string());
        }
        let budget = parse_opt_f64(&self.monthly_budget_str, "Monthly budget")?;
        let copilot_custom = parse_opt_f64(&self.copilot_custom_str, "Custom Copilot limit")?;
        let endpoint = non_empty(&self.endpoint_override);
        let secret = non_empty(&self.secret_input);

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
    snapshots: &[crate::models::UsageSnapshot],
    editor: &mut Option<AccountEditorState>,
    confirm_delete_id: &mut Option<String>,
    login_ui: &mut Option<ActiveLoginUi>,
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
                    *editor = Some(AccountEditorState::new_blank());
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
        let total = accounts.len();
        for (idx, account) in accounts.iter().enumerate() {
            widgets::card_frame(palette).show(ui, |ui| {
                ui.set_width(ui.available_width());
                Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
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
                                let mut meta = vec![account.provider.display_name().to_string()];
                                if let Some(email) = &account.email {
                                    meta.push(email.clone());
                                }
                                meta.push(format!("Refresh: {}", account.refresh_policy.label()));
                                if let Some(profile) = &account.aws_profile {
                                    meta.push(format!("Profile: {profile}"));
                                }
                                if account.has_secret {
                                    meta.push(match account.secret_storage {
                                        SecretStorageMode::Keyring => "Keyring vault".to_string(),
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
                    },
                    |ui| {
                        // Sides lays out right slot right-to-left, so add rightmost control first
                        // to render visually left-to-right as: [↑] [↓] [✓] [Re-auth] [Edit] [Remove].
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            if confirm_delete_id.as_deref() == Some(account.id.as_str()) {
                                if widgets::subtle_button(ui, palette, "Keep", true).clicked() {
                                    *confirm_delete_id = None;
                                }
                                if ui
                                    .button(
                                        RichText::new("Confirm Remove").color(palette.crit).small(),
                                    )
                                    .clicked()
                                {
                                    *confirm_delete_id = None;
                                    action = Some(AccountsAction::RemoveAccount(account.id.clone()));
                                }
                            } else {
                                if ui
                                    .small_button(RichText::new("Remove").color(palette.crit))
                                    .clicked()
                                {
                                    *confirm_delete_id = Some(account.id.clone());
                                }
                                if widgets::subtle_button(ui, palette, "Edit", true).clicked() {
                                    let snap_err = snapshots
                                        .iter()
                                        .find(|s| {
                                            s.account_id == account.id
                                                && matches!(
                                                    s.status,
                                                    crate::models::SnapshotStatus::Error
                                                        | crate::models::SnapshotStatus::Stale
                                                )
                                        })
                                        .and_then(|s| s.message.clone());
                                    *editor =
                                        Some(AccountEditorState::from_account(account, snap_err));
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
                                    });
                                }
                                let mut enabled = account.enabled;
                                if ui
                                    .checkbox(&mut enabled, "")
                                    .on_hover_text("Enable / Disable")
                                    .changed()
                                {
                                    action = Some(AccountsAction::ToggleAccount {
                                        id: account.id.clone(),
                                        enabled,
                                    });
                                }
                                if ui
                                    .add_enabled(idx + 1 < total, egui::Button::new("↓").small())
                                    .on_hover_text("Move down")
                                    .clicked()
                                {
                                    let mut ids: Vec<String> =
                                        accounts.iter().map(|a| a.id.clone()).collect();
                                    ids.swap(idx, idx + 1);
                                    action = Some(AccountsAction::ReorderAccounts(ids));
                                }
                                if ui
                                    .add_enabled(idx > 0, egui::Button::new("↑").small())
                                    .on_hover_text("Move up")
                                    .clicked()
                                {
                                    let mut ids: Vec<String> =
                                        accounts.iter().map(|a| a.id.clone()).collect();
                                    ids.swap(idx, idx - 1);
                                    action = Some(AccountsAction::ReorderAccounts(ids));
                                }
                            }
                        });
                    },
                );
            });
        }
    });

    // Account Add / Edit modal window
    if let Some(state) = editor.as_mut() {
        let mut close_modal = false;
        let title = if state.editing_id.is_some() {
            "Edit Account"
        } else {
            "Add Account"
        };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_width(500.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ui.ctx(), |ui| {
                ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    if let Some(modal_action) = render_editor_body(ui, palette, state) {
                        action = Some(modal_action);
                        close_modal = true;
                    }
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save Account").clicked() {
                            match state.to_input() {
                                Ok(input) => {
                                    action = Some(AccountsAction::SaveAccount(input));
                                    close_modal = true;
                                }
                                Err(err) => state.error = Some(err),
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            close_modal = true;
                        }
                        if let Some(ref edit_id) = state.editing_id
                            && state.provider.supports_browser_login()
                            && state.has_managed_cli_dir
                        {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .button(
                                            RichText::new("Sign Out & Remove").color(palette.crit),
                                        )
                                        .clicked()
                                    {
                                        action =
                                            Some(AccountsAction::LogoutAccount(edit_id.clone()));
                                        close_modal = true;
                                    }
                                },
                            );
                        }
                    });
                });
            });
        if close_modal {
            *editor = None;
        }
    }

    // Active Interactive Login / Device-Auth modal
    if let Some(login) = login_ui.as_mut() {
        let mut cancel_clicked = false;
        egui::Window::new(format!("Sign in — {}", login.provider.display_name()))
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ui.ctx(), |ui| {
                ui.vertical(|ui| {
                    let method_note = match login.method {
                        LoginMethod::Browser => "Authenticating via official provider CLI…",
                        LoginMethod::DeviceAuth => "Device token authorization in progress…",
                    };
                    ui.label(RichText::new(method_note).color(palette.fg_soft));
                    ui.add_space(6.0);

                    if let Some(code) = &login.device_code {
                        widgets::compact_card_frame(palette).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Device Code:").color(palette.fg_soft));
                                ui.label(
                                    RichText::new(code)
                                        .size(18.0)
                                        .strong()
                                        .monospace()
                                        .color(palette.ember),
                                );
                                if ui.small_button("Copy").clicked() {
                                    ui.ctx().copy_text(code.clone());
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }

                    if let Some(url) = &login.url {
                        ui.horizontal(|ui| {
                            if ui.button("Open Sign-In URL in Browser").clicked() {
                                let _ = open::that(url);
                            }
                            if ui.small_button("Copy URL").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                        });
                        ui.add_space(4.0);
                    }

                    if login.needs_code {
                        ui.label(
                            RichText::new("Paste authentication code from browser:")
                                .strong()
                                .color(palette.fg),
                        );
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut login.code_input);
                            if ui.button("Submit Code").clicked() {
                                action = Some(AccountsAction::SubmitLoginCode {
                                    id: login.account_id.clone(),
                                    code: login.code_input.clone(),
                                });
                            }
                        });
                        ui.add_space(6.0);
                    }

                    if !login.log_lines.is_empty() {
                        ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                            for line in &login.log_lines {
                                ui.label(
                                    RichText::new(line)
                                        .size(11.5)
                                        .monospace()
                                        .color(palette.fg_soft),
                                );
                            }
                        });
                    }

                    if let Some(err) = &login.error {
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).color(palette.crit));
                    }

                    ui.add_space(8.0);
                    if ui.button("Cancel Sign-In").clicked() {
                        cancel_clicked = true;
                        action = Some(AccountsAction::CancelLogin(login.account_id.clone()));
                    }
                });
            });
        if cancel_clicked {
            *login_ui = None;
        }
    }

    action
}

pub(super) fn render_editor_body(
    ui: &mut Ui,
    palette: Palette,
    state: &mut AccountEditorState,
) -> Option<AccountsAction> {
    let mut quick_action = None;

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

    // Provider selector (locked when editing an existing account)
    ui.horizontal(|ui| {
        ui.label("Provider:");
        if state.editing_id.is_some() {
            ui.label(RichText::new(state.provider.display_name()).strong());
        } else {
            let prev = state.provider;
            ComboBox::from_id_salt("editor_provider_combo")
                .selected_text(state.provider.display_name())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for &kind in ProviderKind::ALL {
                        ui.selectable_value(&mut state.provider, kind, kind.display_name());
                    }
                });
            if state.provider != prev {
                state.label = state.provider.display_name().to_string();
                if state.provider == ProviderKind::Aws {
                    state.refresh_policy = RefreshPolicy::ManualOnly;
                } else {
                    state.refresh_policy = RefreshPolicy::Inherit;
                }
            }
        }
    });

    ui.horizontal(|ui| {
        ui.label("Label:");
        ui.text_edit_singleline(&mut state.label);
        ui.checkbox(&mut state.enabled, "Enabled");
    });

    // Quick interactive sign-in options for new accounts (or browser/device login)
    if state.editing_id.is_none()
        && (state.provider.supports_browser_login() || state.provider.supports_device_login())
    {
        ui.add_space(6.0);
        widgets::compact_card_frame(palette).show(ui, |ui| {
            ui.label(
                RichText::new("Interactive CLI Sign-In (Recommended for Multi-Account)")
                    .size(12.0)
                    .strong()
                    .color(palette.accent),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if state.provider.supports_browser_login()
                    && ui.button("Sign In via Browser").clicked()
                {
                    quick_action = Some(AccountsAction::StartLogin {
                        provider: state.provider,
                        method: LoginMethod::Browser,
                        label: state.label.clone(),
                        reauth_id: None,
                    });
                }
                if state.provider.supports_device_login()
                    && ui.button("Sign In via Device Token").clicked()
                {
                    quick_action = Some(AccountsAction::StartLogin {
                        provider: state.provider,
                        method: LoginMethod::DeviceAuth,
                        label: state.label.clone(),
                        reauth_id: None,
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
    }

    // Per-account refresh policy
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Refresh policy:");
        refresh_policy_combo(
            ui,
            "account_refresh_policy",
            &mut state.refresh_policy,
            true,
        );
    });
    if state.provider.is_billable() {
        let est = estimate_editor_aws_requests(&state.aws_categories);
        ui.label(
            RichText::new(format!(
                "AWS Cost Explorer charges $0.01/request. Estimated per fetch: {} request{} (~${:.2}). Manual-only is recommended.",
                est,
                if est == 1 { "" } else { "s" },
                f64::from(est) * AWS_COST_PER_REQUEST_USD
            ))
            .size(11.5)
            .color(palette.warn),
        );
    }

    // Secret / API Key / Long-lived Token section
    if state.provider.supports_manual_secret() {
        ui.add_space(6.0);
        ui.label(
            RichText::new(state.provider.secret_hint())
                .size(11.5)
                .color(palette.fg_soft),
        );
        ui.horizontal(|ui| {
            ui.label("Secret:");
            ui.add(
                egui::TextEdit::singleline(&mut state.secret_input)
                    .password(true)
                    .hint_text(if state.editing_id.is_some() {
                        "Leave blank to keep existing secret"
                    } else {
                        "Paste token or API key"
                    })
                    .desired_width(290.0),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Secret storage:");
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
                if ui.small_button("×").clicked() {
                    remove_idx = Some(i);
                }
            });
        }
        if let Some(i) = remove_idx {
            state.aws_categories.remove(i);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.new_cat_label)
                    .hint_text("Label (e.g. Bedrock)")
                    .desired_width(130.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut state.new_cat_service)
                    .hint_text("AWS Service (e.g. Amazon Bedrock)")
                    .desired_width(190.0),
            );
            if ui.small_button("+ Add").clicked()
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
    }

    // Endpoint override for HTTP providers
    if !state.provider.is_local_harness()
        && state.provider != ProviderKind::Aws
        && state.provider != ProviderKind::Antigravity
    {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Endpoint Override:");
            ui.add(
                egui::TextEdit::singleline(&mut state.endpoint_override)
                    .hint_text("Optional HTTPS (or localhost) URL")
                    .desired_width(270.0),
            );
        });
    }

    if let Some(err) = &state.error {
        ui.add_space(6.0);
        ui.label(RichText::new(err).color(palette.crit));
    }

    quick_action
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
                (86_400, "Every 24h"),
                (7 * 86_400, "Every 7d"),
            ] {
                ui.selectable_value(policy, RefreshPolicy::Interval { seconds: secs }, label);
            }
        });
    *policy != before
}

fn estimate_editor_aws_requests(categories: &[AwsCategoryConfig]) -> u32 {
    let extra = categories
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
    1 + extra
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
