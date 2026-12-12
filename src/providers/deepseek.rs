//! DeepSeek API prepaid balance provider (`GET /user/balance`).

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;

use crate::{
    config::default_auto_account,
    models::{AccountConfig, ProviderKind, SnapshotStatus, UsageBucketSnapshot, UsageSnapshot},
};

use super::{endpoint, primary_quota, token_from_config};

const DEFAULT_ENDPOINT: &str = "https://api.deepseek.com/user/balance";

#[derive(Debug, Deserialize)]
struct DeepSeekBalanceResponse {
    is_available: bool,
    #[serde(default)]
    balance_infos: Vec<DeepSeekBalanceInfo>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekBalanceInfo {
    currency: String,
    total_balance: String,
    #[serde(default)]
    granted_balance: Option<String>,
    #[serde(default)]
    topped_up_balance: Option<String>,
}

pub(crate) fn detect() -> Option<AccountConfig> {
    let key = std::env::var("DEEPSEEK_API_KEY").ok()?;
    if key.trim().is_empty() {
        return None;
    }
    Some(default_auto_account(
        "deepseek-env",
        ProviderKind::DeepSeek,
        "DeepSeek",
        std::path::PathBuf::from("env:DEEPSEEK_API_KEY"),
    ))
}

pub(crate) async fn fetch(http: &Client, account: &AccountConfig) -> Result<UsageSnapshot> {
    let token = token_from_config(account)?
        .or_else(|| {
            std::env::var("DEEPSEEK_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .ok_or_else(|| {
            anyhow!("Missing DeepSeek API key. Add one in Accounts or set DEEPSEEK_API_KEY.")
        })?;
    let url = endpoint(account, "BURNRATE_DEEPSEEK_BALANCE_URL", DEFAULT_ENDPOINT)?;
    let resp: DeepSeekBalanceResponse = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await
        .context("failed to fetch DeepSeek balance")?
        .error_for_status()
        .context("DeepSeek balance request failed")?
        .json()
        .await
        .context("failed to decode DeepSeek balance response")?;

    Ok(parse_balance(account, &resp))
}

fn parse_balance(account: &AccountConfig, resp: &DeepSeekBalanceResponse) -> UsageSnapshot {
    let mut buckets = Vec::new();
    for info in &resp.balance_infos {
        let total = info.total_balance.parse::<f64>().unwrap_or(0.0).max(0.0);
        let status = if !resp.is_available || total <= 0.0 {
            SnapshotStatus::Exhausted
        } else if total <= 2.0 {
            SnapshotStatus::Warning
        } else {
            SnapshotStatus::Healthy
        };
        buckets.push(UsageBucketSnapshot {
            id: format!("balance-{}", info.currency.to_ascii_lowercase()),
            label: format!("Balance ({})", info.currency),
            window: None,
            used: 0.0,
            limit: None,
            remaining: Some(total),
            unit: info.currency.clone(),
            reset_at: None,
            status,
        });
        if let Some(granted) = info
            .granted_balance
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| *v > 0.0)
        {
            buckets.push(UsageBucketSnapshot {
                id: format!("granted-{}", info.currency.to_ascii_lowercase()),
                label: "Granted credits".to_string(),
                window: None,
                used: 0.0,
                limit: None,
                remaining: Some(granted),
                unit: info.currency.clone(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            });
        }
        if let Some(topped) = info
            .topped_up_balance
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| *v > 0.0)
        {
            buckets.push(UsageBucketSnapshot {
                id: format!("topped-up-{}", info.currency.to_ascii_lowercase()),
                label: "Topped-up balance".to_string(),
                window: None,
                used: 0.0,
                limit: None,
                remaining: Some(topped),
                unit: info.currency.clone(),
                reset_at: None,
                status: SnapshotStatus::Healthy,
            });
        }
    }

    let status = if !resp.is_available
        || buckets
            .iter()
            .any(|b| b.status == SnapshotStatus::Exhausted)
    {
        SnapshotStatus::Exhausted
    } else if buckets.iter().any(|b| b.status == SnapshotStatus::Warning) {
        SnapshotStatus::Warning
    } else {
        SnapshotStatus::Healthy
    };
    let quota = primary_quota(&buckets);

    UsageSnapshot {
        account_id: account.id.clone(),
        provider: ProviderKind::DeepSeek,
        label: account.label.clone(),
        status,
        email: None,
        subscription: None,
        usage_buckets: buckets,
        quota,
        message: (!resp.is_available)
            .then(|| "DeepSeek reports insufficient balance for API calls.".to_string()),
        fetched_at: Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::models::{RefreshPolicy, SecretStorageMode};

    fn test_account() -> AccountConfig {
        AccountConfig {
            id: "deepseek-1".to_string(),
            provider: ProviderKind::DeepSeek,
            label: "DeepSeek".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Plaintext,
            keyring_account: None,
            plaintext_secret: Some("sk-ds-test".to_string()),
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

    #[tokio::test]
    async fn fetches_and_parses_deepseek_balance() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .and(header("authorization", "Bearer sk-ds-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "is_available": true,
                "balance_infos": [{
                    "currency": "USD",
                    "total_balance": "18.50",
                    "granted_balance": "3.50",
                    "topped_up_balance": "15.00"
                }]
            })))
            .mount(&server)
            .await;

        let mut account = test_account();
        account.endpoint_override = Some(server.uri());
        let snap = fetch(&Client::new(), &account).await.unwrap();
        assert_eq!(snap.status, SnapshotStatus::Healthy);
        assert_eq!(snap.quota.unwrap().remaining, Some(18.5));
        assert_eq!(snap.usage_buckets.len(), 3);
    }
}
