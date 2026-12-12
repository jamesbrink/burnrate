use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{
    AccountConfig, AccountInput, AccountView, AppSettings, ProviderKind, RefreshPolicy,
    SecretStorageMode,
};

pub(crate) const CONFIG_FILE: &str = "accounts.json";
pub(crate) const DATABASE_FILE: &str = "burnrate.sqlite";
pub(crate) const NOUS_ACCOUNT_ID: &str = "nous-local";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppConfig {
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl AppConfig {
    pub(crate) fn views(&self) -> Vec<AccountView> {
        self.sorted_accounts()
            .into_iter()
            .map(|account| AccountView {
                id: account.id.clone(),
                provider: account.provider,
                label: account.label.clone(),
                enabled: account.enabled,
                auto_detected: account.auto_detected,
                credential_path: account.credential_path.clone(),
                endpoint_override: account.endpoint_override.clone(),
                secret_storage: account.secret_storage,
                has_secret: match account.secret_storage {
                    SecretStorageMode::Keyring => account.keyring_account.is_some(),
                    SecretStorageMode::Plaintext => account.plaintext_secret.is_some(),
                },
                email: account.email.clone(),
                config_dir: account.config_dir.clone(),
                aws_profile: account.aws_profile.clone(),
                aws_region: account.aws_region.clone(),
                aws_monthly_budget_usd: account.aws_monthly_budget_usd,
                aws_categories: account.aws_categories.clone(),
                copilot_plan: account.copilot_plan,
                copilot_custom_limit: account.copilot_custom_limit,
                refresh_policy: account.refresh_policy,
                monthly_budget_usd: account.monthly_budget_usd,
                notifications: account.notifications.clone(),
                created_at: account.created_at,
                updated_at: account.updated_at,
            })
            .collect()
    }

    /// Accounts in display order: explicit `order_index` first (ascending),
    /// then legacy/unset accounts in their stored insertion order.
    fn sorted_accounts(&self) -> Vec<&AccountConfig> {
        let mut refs: Vec<(usize, &AccountConfig)> = self.accounts.iter().enumerate().collect();
        refs.sort_by(|(ai, a), (bi, b)| match (a.order_index, b.order_index) {
            (Some(x), Some(y)) => x.cmp(&y).then(ai.cmp(bi)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => ai.cmp(bi),
        });
        refs.into_iter().map(|(_, account)| account).collect()
    }

    pub(crate) fn enabled_accounts_ordered(&self) -> Vec<AccountConfig> {
        self.sorted_accounts()
            .into_iter()
            .filter(|account| account.enabled)
            .cloned()
            .collect()
    }

    pub(crate) fn reorder(&mut self, ids: &[String]) {
        let mut ordered: Vec<usize> = Vec::with_capacity(self.accounts.len());
        for id in ids {
            if let Some(index) = self.accounts.iter().position(|account| &account.id == id)
                && !ordered.contains(&index)
            {
                ordered.push(index);
            }
        }
        let remaining: Vec<usize> = self
            .sorted_accounts()
            .into_iter()
            .filter_map(|account| self.accounts.iter().position(|a| a.id == account.id))
            .filter(|index| !ordered.contains(index))
            .collect();
        ordered.extend(remaining);
        for (rank, &index) in ordered.iter().enumerate() {
            self.accounts[index].order_index = Some(rank as i64);
        }
    }

    pub(crate) fn upsert_manual(&mut self, input: AccountInput) -> AccountConfig {
        if input.provider == ProviderKind::Nous
            && input.id.is_none()
            && let Some(existing) = self
                .accounts
                .iter()
                .find(|a| a.provider == ProviderKind::Nous)
        {
            return existing.clone();
        }
        let now = Utc::now();
        let id = input.id.unwrap_or_else(|| {
            if input.provider == ProviderKind::Nous {
                NOUS_ACCOUNT_ID.to_string()
            } else {
                format!("{}-{}", input.provider.as_str(), Uuid::new_v4().simple())
            }
        });

        let existing = self.accounts.iter_mut().find(|account| account.id == id);
        if let Some(account) = existing {
            account.provider = input.provider;
            account.label = input.label;
            account.enabled = input.enabled;
            account.endpoint_override = input.endpoint_override;
            account.secret_storage = input.secret_storage;
            account.aws_profile = input.aws_profile;
            account.aws_region = input.aws_region;
            account.aws_monthly_budget_usd = input.aws_monthly_budget_usd;
            account.aws_categories = input.aws_categories;
            account.copilot_plan = input.copilot_plan;
            account.copilot_custom_limit = input.copilot_custom_limit;
            account.refresh_policy = input.refresh_policy;
            account.monthly_budget_usd = input.monthly_budget_usd;
            account.notifications = input.notifications;
            account.updated_at = now;
            return account.clone();
        }

        let account = AccountConfig {
            id,
            provider: input.provider,
            label: input.label,
            enabled: input.enabled,
            auto_detected: false,
            credential_path: None,
            endpoint_override: input.endpoint_override,
            secret_storage: input.secret_storage,
            keyring_account: None,
            plaintext_secret: None,
            email: None,
            config_dir: None,
            aws_profile: input.aws_profile,
            aws_region: input.aws_region,
            aws_monthly_budget_usd: input.aws_monthly_budget_usd,
            aws_categories: input.aws_categories,
            copilot_plan: input.copilot_plan,
            copilot_custom_limit: input.copilot_custom_limit,
            refresh_policy: input.refresh_policy,
            monthly_budget_usd: input.monthly_budget_usd,
            notifications: input.notifications,
            order_index: None,
            created_at: now,
            updated_at: now,
        };
        self.accounts.push(account.clone());
        account
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<AccountConfig> {
        let index = self.accounts.iter().position(|account| account.id == id)?;
        Some(self.accounts.remove(index))
    }

    pub(crate) fn merge_detected(&mut self, detected: Vec<AccountConfig>) -> bool {
        let mut changed = false;
        for account in detected {
            let is_env_detected = account
                .credential_path
                .as_deref()
                .is_some_and(|p| p.starts_with("env:"));
            // Do not add a duplicate env-var account (e.g. `openrouter-env`) when
            // the user already configured an account for the same provider.
            if is_env_detected
                && self
                    .accounts
                    .iter()
                    .any(|item| item.provider == account.provider && item.id != account.id)
            {
                continue;
            }
            let dedup_by_provider = account.provider == ProviderKind::Nous
                || account.provider == ProviderKind::Antigravity
                || account.provider.is_local_harness();
            if let Some(existing) = self.accounts.iter_mut().find(|item| {
                item.id == account.id || (dedup_by_provider && item.provider == account.provider)
            }) {
                let email_fillable = existing.email.is_none() && account.email.is_some();
                let account_changed = !existing.auto_detected
                    || existing.credential_path != account.credential_path
                    || email_fillable;
                if account_changed {
                    existing.auto_detected = true;
                    existing.credential_path = account.credential_path.clone();
                    if email_fillable {
                        existing.email = account.email.clone();
                    }
                    existing.updated_at = Utc::now();
                    changed = true;
                }
            } else {
                self.accounts.push(account);
                changed = true;
            }
        }
        changed
    }
}

pub(crate) fn create_private_dir(path: &Path) -> Result<()> {
    let existed = path.exists();
    fs::create_dir_all(path).with_context(|| format!("failed to create {}", path.display()))?;
    set_private_dir_permissions(path, existed)
}

pub(crate) fn config_dir() -> Result<PathBuf> {
    if let Ok(path) = std::env::var("BURNRATE_CONFIG_DIR") {
        return Ok(PathBuf::from(path));
    }

    let base = dirs::data_local_dir()
        .or_else(dirs::config_local_dir)
        .context("could not find a local data directory")?;
    Ok(base.join("burnrate"))
}

pub(crate) fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join(CONFIG_FILE))
}

pub(crate) fn database_path() -> Result<PathBuf> {
    Ok(config_dir()?.join(DATABASE_FILE))
}

pub(crate) fn load_or_recover_from_path(path: &Path) -> Result<(AppConfig, bool)> {
    if !path.exists() {
        return Ok((AppConfig::default(), true));
    }

    let contents =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    match serde_json::from_str(&contents) {
        Ok(config) => Ok((config, false)),
        Err(error) => {
            if serde_json::from_str::<serde_json::Value>(&contents).is_ok() {
                return Err(error).with_context(|| {
                    format!(
                        "config {} is valid JSON but is incompatible with this Burnrate build; preserving it instead of resetting account data",
                        path.display()
                    )
                });
            }

            let backup = recovered_config_path(path)?;
            fs::rename(path, &backup).with_context(|| {
                format!(
                    "failed to move malformed config {} to {}",
                    path.display(),
                    backup.display()
                )
            })?;
            eprintln!(
                "Burnrate moved malformed config {} to {}: {error}",
                path.display(),
                backup.display()
            );
            Ok((AppConfig::default(), true))
        }
    }
}

pub(crate) fn recovered_config_path(path: &Path) -> Result<PathBuf> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before UNIX epoch")?
        .as_secs();
    Ok(path.with_extension(format!("json.invalid-{nonce}")))
}

#[cfg(unix)]
pub(crate) fn set_private_file_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to set private permissions on {}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn set_private_file_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_dir_permissions(path: &Path, existed: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !existed {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to set private permissions on {}", path.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_private_dir_permissions(_path: &Path, _existed: bool) -> Result<()> {
    Ok(())
}

pub(crate) fn default_auto_account(
    id: &str,
    provider: ProviderKind,
    label: &str,
    credential_path: PathBuf,
) -> AccountConfig {
    let now = Utc::now();
    AccountConfig {
        id: id.to_string(),
        provider,
        label: label.to_string(),
        enabled: true,
        auto_detected: true,
        credential_path: Some(credential_path.display().to_string()),
        endpoint_override: None,
        secret_storage: SecretStorageMode::Keyring,
        keyring_account: None,
        plaintext_secret: None,
        email: None,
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
        order_index: None,
        created_at: now,
        updated_at: now,
    }
}

pub(crate) fn account_cli_dir(provider: ProviderKind, account_id: &str) -> Result<PathBuf> {
    Ok(config_dir()?
        .join("cli")
        .join(provider.as_str())
        .join(account_id))
}

pub(crate) fn is_managed_cli_dir(path: &Path) -> bool {
    let Ok(root) = config_dir() else {
        return false;
    };
    is_managed_cli_dir_under(&root.join("cli"), path)
}

fn is_managed_cli_dir_under(cli_root: &Path, path: &Path) -> bool {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    if !path.starts_with(cli_root) || path == cli_root {
        return false;
    }
    // Reject symlinks on the target or any intermediate ancestor inside `cli_root`.
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    if let Some(parent) = path.parent()
        && fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink())
    {
        return false;
    }
    // When both exist on disk, require canonical containment inside canonical `cli_root`.
    if let (Ok(canon_root), Ok(canon_path)) = (fs::canonicalize(cli_root), fs::canonicalize(path)) {
        return canon_path.starts_with(&canon_root) && canon_path != canon_root;
    }
    true
}

pub(crate) fn existing_managed_cli_dirs() -> Vec<PathBuf> {
    match config_dir() {
        Ok(root) => managed_cli_dirs_under(&root.join("cli")),
        Err(_) => Vec::new(),
    }
}

fn managed_cli_dirs_under(cli_root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if fs::symlink_metadata(cli_root).is_ok_and(|m| m.file_type().is_symlink()) {
        return dirs;
    }
    let Ok(providers) = fs::read_dir(cli_root) else {
        return dirs;
    };
    for provider in providers.flatten() {
        let known_provider = [
            ProviderKind::ClaudeCode,
            ProviderKind::Codex,
            ProviderKind::Antigravity,
        ]
        .iter()
        .any(|kind| provider.file_name() == kind.as_str());
        if !known_provider {
            continue;
        }
        let provider_path = provider.path();
        if fs::symlink_metadata(&provider_path)
            .map(|m| !m.file_type().is_dir() || m.file_type().is_symlink())
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(accounts) = fs::read_dir(&provider_path) else {
            continue;
        };
        for account in accounts.flatten() {
            let path = account.path();
            if fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false)
            {
                dirs.push(path);
            }
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn reorder_normalizes_indices_without_bumping_updated_at() {
        let mut cfg = AppConfig::default();
        let a = default_auto_account("a", ProviderKind::ClaudeCode, "A", PathBuf::from("/a"));
        let b = default_auto_account("b", ProviderKind::Codex, "B", PathBuf::from("/b"));
        let updated_a = a.updated_at;
        cfg.accounts = vec![a, b];

        cfg.reorder(&["b".to_string(), "a".to_string()]);
        let views = cfg.views();
        assert_eq!(views[0].id, "b");
        assert_eq!(views[1].id, "a");
        assert_eq!(cfg.accounts[0].updated_at, updated_a);
    }

    #[test]
    fn merge_detected_adds_new_and_updates_existing_path() {
        let mut cfg = AppConfig::default();
        let detected = vec![default_auto_account(
            "agy-local",
            ProviderKind::Antigravity,
            "Antigravity",
            PathBuf::from("/home/.gemini/antigravity-cli"),
        )];
        assert!(cfg.merge_detected(detected.clone()));
        assert!(!cfg.merge_detected(detected));
        assert_eq!(cfg.accounts.len(), 1);
    }

    #[test]
    fn merge_detected_skips_env_duplicate_when_provider_already_configured() {
        let mut cfg = AppConfig::default();
        cfg.accounts.push(default_auto_account(
            "openrouter-manual",
            ProviderKind::OpenRouter,
            "My OpenRouter",
            PathBuf::from(""),
        ));
        let env_detected = vec![default_auto_account(
            "openrouter-env",
            ProviderKind::OpenRouter,
            "OpenRouter",
            PathBuf::from("env:OPENROUTER_API_KEY"),
        )];
        assert!(!cfg.merge_detected(env_detected));
        assert_eq!(cfg.accounts.len(), 1);
    }

    #[test]
    fn managed_cli_dirs_ignores_unknown_provider_dirs() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("claude-code/acc-1")).unwrap();
        fs::create_dir_all(dir.path().join("antigravity/acc-2")).unwrap();
        fs::create_dir_all(dir.path().join("unrelated/acc-3")).unwrap();

        let found = managed_cli_dirs_under(dir.path());
        assert_eq!(found.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn managed_cli_dirs_skips_symlinks_escaping_root() {
        let cli_root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        fs::create_dir_all(outside.path().join("victim-account")).unwrap();
        std::os::unix::fs::symlink(outside.path(), cli_root.path().join("claude-code")).unwrap();

        assert!(managed_cli_dirs_under(cli_root.path()).is_empty());
        assert!(!is_managed_cli_dir_under(
            cli_root.path(),
            &cli_root.path().join("claude-code/victim-account")
        ));
    }
}
