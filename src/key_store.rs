//! Secret storage backed by a SINGLE OS keyring vault entry (`service="burnrate"`,
//! `account="vault"`), with an explicit plaintext fallback.
//!
//! Why a single vault item instead of one Keychain item per account?
//! On macOS, Keychain "Always Allow" ACLs are bound *per item*. Storing one item
//! per account causes N separate macOS Keychain password prompts whenever N
//! accounts exist. Consolidating all secrets into a single JSON vault item
//! guarantees at most ONE Keychain prompt ever — regardless of how many
//! accounts or API keys are configured.
//!
//! Legacy per-account items written by Burnrate v0.1.x are seamlessly migrated
//! into the single vault on first read and removed afterwards.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result, bail};

use crate::models::{AccountConfig, SecretStorageMode};

const SERVICE: &str = "burnrate";
const VAULT_ACCOUNT: &str = "vault";

#[derive(Default)]
struct VaultState {
    /// `Some(map)` once the single `"burnrate"/"vault"` item has been read this process.
    loaded: Option<HashMap<String, String>>,
    /// If the user denied Keychain access, remember it for this process so background
    /// refreshes never re-prompt in a loop.
    access_denied: bool,
    /// Legacy per-account keys already checked this process (prevents repeated lookups).
    legacy_checked: HashMap<String, Option<String>>,
}

static VAULT: OnceLock<Mutex<VaultState>> = OnceLock::new();

fn vault_mutex() -> &'static Mutex<VaultState> {
    VAULT.get_or_init(|| Mutex::new(VaultState::default()))
}

fn secret_slot_key(account: &AccountConfig) -> String {
    account
        .keyring_account
        .clone()
        .unwrap_or_else(|| format!("{}:{}", account.provider.as_str(), account.id))
}

fn load_vault_locked(state: &mut VaultState) -> Result<&mut HashMap<String, String>> {
    if state.access_denied {
        bail!("OS keyring access was denied for this session; restart Burnrate to retry");
    }
    if state.loaded.is_none() {
        let entry = keyring::Entry::new(SERVICE, VAULT_ACCOUNT)
            .context("failed to open OS keyring vault")?;
        let map = match entry.get_password() {
            Ok(raw) => {
                if raw.trim().is_empty() {
                    HashMap::new()
                } else {
                    serde_json::from_str::<HashMap<String, String>>(&raw).context(
                        "Burnrate OS keyring vault contains invalid JSON; refusing to overwrite existing secrets",
                    )?
                }
            }
            Err(keyring::Error::NoEntry) => HashMap::new(),
            Err(error) => {
                if is_user_denied(&error) {
                    state.access_denied = true;
                }
                return Err(error).context("failed to read secret vault from OS keyring");
            }
        };
        state.loaded = Some(map);
    }
    Ok(state.loaded.as_mut().expect("vault loaded"))
}

fn persist_vault_locked(state: &VaultState) -> Result<()> {
    let Some(map) = state.loaded.as_ref() else {
        return Ok(());
    };
    let entry =
        keyring::Entry::new(SERVICE, VAULT_ACCOUNT).context("failed to open OS keyring vault")?;
    // Persist `{}` rather than deleting the Keychain item when empty so macOS
    // retains the user's "Always Allow" ACL on the vault item.
    let payload = serde_json::to_string(map).context("failed to encode secret vault")?;
    entry
        .set_password(&payload)
        .context("failed to save secret vault in OS keyring")
}

fn is_user_denied(error: &keyring::Error) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("denied")
        || text.contains("canceled")
        || text.contains("cancelled")
        || text.contains("user interaction is not allowed")
        || text.contains("-25293")
        || text.contains("-128")
}

pub(crate) fn set_secret(account: &mut AccountConfig, secret: Option<String>) -> Result<()> {
    let Some(secret) = secret else {
        return Ok(());
    };

    match account.secret_storage {
        SecretStorageMode::Keyring => {
            let slot_key = format!("{}:{}", account.provider.as_str(), account.id);
            let mut state = vault_mutex().lock().expect("vault mutex poisoned");
            state.access_denied = false;
            let map = load_vault_locked(&mut state)?;
            if let Some(old_key) = account.keyring_account.as_deref()
                && old_key != slot_key
            {
                map.remove(old_key);
            }
            map.insert(slot_key.clone(), secret);
            persist_vault_locked(&state)?;
            account.keyring_account = Some(slot_key);
            account.plaintext_secret = None;
        }
        SecretStorageMode::Plaintext => {
            if let Some(old_key) = account.keyring_account.take() {
                let _ = remove_from_vault(&old_key);
            }
            account.plaintext_secret = Some(secret);
        }
    }

    Ok(())
}

pub(crate) fn migrate_secret(previous: &AccountConfig, account: &mut AccountConfig) -> Result<()> {
    if previous.secret_storage == account.secret_storage {
        return Ok(());
    }

    let Some(secret) = get_secret(previous)? else {
        clear_secret_refs(account);
        return Ok(());
    };

    set_secret(account, Some(secret))?;
    remove_secret(previous)?;
    Ok(())
}

pub(crate) fn clear_secret(account: &mut AccountConfig) -> Result<()> {
    remove_secret(account)?;
    clear_secret_refs(account);
    Ok(())
}

fn clear_secret_refs(account: &mut AccountConfig) {
    account.keyring_account = None;
    account.plaintext_secret = None;
}

pub(crate) fn get_secret(account: &AccountConfig) -> Result<Option<String>> {
    match account.secret_storage {
        SecretStorageMode::Keyring => {
            let Some(keyring_account) = &account.keyring_account else {
                return Ok(None);
            };
            let mut state = vault_mutex().lock().expect("vault mutex poisoned");
            let map = load_vault_locked(&mut state)?;
            if let Some(secret) = map.get(keyring_account).cloned() {
                return Ok(Some(secret));
            }

            // One-time transparent migration from legacy v0.1.x per-account Keychain items
            // into the single consolidated vault item.
            if let Some(cached) = state.legacy_checked.get(keyring_account) {
                return Ok(cached.clone());
            }
            if keyring_account == VAULT_ACCOUNT {
                return Ok(None);
            }

            let legacy_entry = keyring::Entry::new(SERVICE, keyring_account)
                .context("failed to open legacy OS keyring entry")?;
            match legacy_entry.get_password() {
                Ok(secret) => {
                    if let Some(map) = state.loaded.as_mut() {
                        map.insert(keyring_account.clone(), secret.clone());
                    }
                    if persist_vault_locked(&state).is_ok() {
                        // Best-effort cleanup of the legacy item so macOS never prompts for it again.
                        let _ = legacy_entry.delete_credential();
                    }
                    state
                        .legacy_checked
                        .insert(keyring_account.clone(), Some(secret.clone()));
                    Ok(Some(secret))
                }
                Err(keyring::Error::NoEntry) => {
                    state.legacy_checked.insert(keyring_account.clone(), None);
                    Ok(None)
                }
                Err(error) => {
                    if is_user_denied(&error) {
                        state.access_denied = true;
                    }
                    Err(error).context("failed to read secret from OS keyring")
                }
            }
        }
        SecretStorageMode::Plaintext => Ok(account.plaintext_secret.clone()),
    }
}

pub(crate) fn remove_secret(account: &AccountConfig) -> Result<()> {
    if account.secret_storage == SecretStorageMode::Plaintext {
        return Ok(());
    }
    let Some(keyring_account) = &account.keyring_account else {
        return Ok(());
    };
    remove_from_vault(keyring_account)
}

fn remove_from_vault(slot_key: &str) -> Result<()> {
    let mut state = vault_mutex().lock().expect("vault mutex poisoned");
    state.legacy_checked.remove(slot_key);
    if !state.access_denied {
        let map = load_vault_locked(&mut state)?;
        if map.remove(slot_key).is_some() {
            persist_vault_locked(&state)?;
        }
    }
    if slot_key != VAULT_ACCOUNT
        && let Ok(legacy_entry) = keyring::Entry::new(SERVICE, slot_key)
    {
        let _ = legacy_entry.delete_credential();
    }
    Ok(())
}

pub(crate) fn validate_plaintext_mode(account: &AccountConfig) -> Result<()> {
    if account.secret_storage == SecretStorageMode::Plaintext && account.plaintext_secret.is_none()
    {
        bail!("plaintext mode is enabled but no plaintext secret is stored");
    }
    Ok(())
}

/// Ensure all secrets are pre-warmed into the in-memory vault cache on a single
/// serialized call before concurrent provider tasks fan out.
#[allow(dead_code)]
pub(crate) fn slot_key_for_tests(account: &AccountConfig) -> String {
    secret_slot_key(account)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::models::{ProviderKind, RefreshPolicy, SecretStorageMode};

    fn account(mode: SecretStorageMode) -> AccountConfig {
        AccountConfig {
            id: "openrouter-main".to_string(),
            provider: ProviderKind::OpenRouter,
            label: "OpenRouter".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: None,
            secret_storage: mode,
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
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn plaintext_mode_stores_secret_in_config() {
        let mut account = account(SecretStorageMode::Plaintext);
        set_secret(&mut account, Some("sk-test".to_string())).unwrap();

        assert_eq!(get_secret(&account).unwrap(), Some("sk-test".to_string()));
        assert!(account.keyring_account.is_none());
    }

    #[test]
    fn plaintext_validation_requires_explicit_secret() {
        let account = account(SecretStorageMode::Plaintext);
        assert!(validate_plaintext_mode(&account).is_err());
    }

    #[test]
    fn clear_secret_removes_plaintext_secret_refs() {
        let mut account = account(SecretStorageMode::Plaintext);
        account.plaintext_secret = Some("sk-test".to_string());

        clear_secret(&mut account).unwrap();

        assert!(account.keyring_account.is_none());
        assert!(account.plaintext_secret.is_none());
    }

    #[test]
    fn migration_clears_stale_refs_when_previous_secret_is_missing() {
        let previous = account(SecretStorageMode::Plaintext);
        let mut next = account(SecretStorageMode::Keyring);
        next.keyring_account = Some("stale".to_string());

        migrate_secret(&previous, &mut next).unwrap();

        assert!(next.keyring_account.is_none());
        assert!(next.plaintext_secret.is_none());
    }

    #[test]
    fn vault_slot_key_formats_provider_and_id() {
        let acc = account(SecretStorageMode::Keyring);
        assert_eq!(slot_key_for_tests(&acc), "openrouter:openrouter-main");
    }

    #[test]
    fn detects_user_denied_keyring_errors() {
        assert!(is_user_denied(&keyring::Error::PlatformFailure(
            "User canceled the operation (-128)".into()
        )));
        assert!(!is_user_denied(&keyring::Error::NoEntry));
    }
}
