//! OpenAI Platform organization costs (`GET /v1/organization/costs`).
//!
//! Uses an OpenAI Admin API key (`OPENAI_ADMIN_KEY` or stored in keyring) to
//! sum month-to-date USD spend across daily buckets, optionally checked against
//! a user-configured monthly budget.

use anyhow::{Context, Result, anyhow};
use chrono::{Datelike, TimeZone, Utc};
use reqwest::Client;
use serde::Deserialize;

use crate::{
    config::default_auto_account,
    models::{AccountConfig, ProviderKind, SnapshotStatus, UsageBucketSnapshot, UsageSnapshot},
};

use super::{endpoint, primary_quota, status_from_remaining, token_from_config};

const DEFAULT_ENDPOINT: &str = "https://api.openai.com/v1/organization/costs";
const MAX_PAGES: usize = 20;

#[derive(Debug, Deserialize)]
struct OpenAiCostsPage {
    #[serde(default)]
    data: Vec<OpenAiCostBucket>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiCostBucket {
    #[serde(default)]
    results: Vec<OpenAiCostResult>,
}

#[derive(Debug, Deserialize)]
struct OpenAiCostResult {
    amount: Option<OpenAiAmount>,
}

#[derive(Debug, Deserialize)]
struct OpenAiAmount {
    value: Option<serde_json::Value>,
}

pub(crate) fn detect() -> Option<AccountConfig> {
    let key = std::env::var("OPENAI_ADMIN_KEY").ok()?;
    if key.trim().is_empty() {
        return None;
    }
    Some(default_auto_account(
        "openai-api-env",
        ProviderKind::OpenAiApi,
        "OpenAI API",
        std::path::PathBuf::from("env:OPENAI_ADMIN_KEY"),
    ))
}

pub(crate) async fn fetch(http: &Client, account: &AccountConfig) -> Result<UsageSnapshot> {
    let key = token_from_config(account)?
        .or_else(|| {
            std::env::var("OPENAI_ADMIN_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .ok_or_else(|| {
            anyhow!(
                "Missing OpenAI Admin API key (`sk-admin-...`). Add it in Accounts or set OPENAI_ADMIN_KEY."
            )
        })?;

    let base_url = endpoint(account, "BURNRATE_OPENAI_COSTS_URL", DEFAULT_ENDPOINT)?;
    let now = Utc::now();
    let month_start = Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .expect("first of month is valid");
    let start_ts = month_start.timestamp().to_string();

    let mut total_usd = 0.0;
    let mut next_page: Option<String> = None;

    for _ in 0..MAX_PAGES {
        let mut req = http
            .get(&base_url)
            .bearer_auth(&key)
            .header("Accept", "application/json")
            .query(&[("start_time", start_ts.as_str()), ("limit", "31")]);
        if let Some(ref cursor) = next_page {
            req = req.query(&[("page", cursor.as_str())]);
        }

        let resp = req
            .send()
            .await
            .context("failed to query OpenAI organization costs")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "OpenAI Admin API returned {status}{}",
                if body.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", body.chars().take(200).collect::<String>())
                }
            ));
        }

        let page: OpenAiCostsPage = resp
            .json()
            .await
            .context("failed to decode OpenAI organization costs")?;
        total_usd += sum_page_usd(&page);
        if page.has_more && page.next_page.is_some() {
            next_page = page.next_page;
        } else {
            break;
        }
    }

    let budget = account.effective_budget_usd().filter(|b| *b > 0.0);
    let remaining = budget.map(|b| (b - total_usd).max(0.0));
    let status = status_from_remaining(budget, remaining);

    let bucket = UsageBucketSnapshot {
        id: "openai-mtd".to_string(),
        label: "API month-to-date".to_string(),
        window: Some("month-to-date".to_string()),
        used: total_usd,
        limit: budget,
        remaining,
        unit: "USD".to_string(),
        reset_at: None,
        status,
    };
    let quota = primary_quota(std::slice::from_ref(&bucket));

    Ok(UsageSnapshot {
        account_id: account.id.clone(),
        provider: ProviderKind::OpenAiApi,
        label: account.label.clone(),
        status: if budget.is_some() {
            status
        } else {
            SnapshotStatus::Healthy
        },
        email: None,
        subscription: None,
        usage_buckets: vec![bucket],
        quota,
        message: Some("OpenAI organization costs (month-to-date).".to_string()),
        fetched_at: Utc::now(),
    })
}

fn sum_page_usd(page: &OpenAiCostsPage) -> f64 {
    page.data
        .iter()
        .flat_map(|b| b.results.iter())
        .filter_map(|r| r.amount.as_ref()?.value.as_ref())
        .filter_map(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::models::{RefreshPolicy, SecretStorageMode};

    #[tokio::test]
    async fn fetches_and_sums_openai_org_costs() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .and(header("authorization", "Bearer sk-admin-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": "page",
                "data": [
                    { "results": [{ "amount": { "value": 12.5, "currency": "usd" } }] },
                    { "results": [{ "amount": { "value": "7.50", "currency": "usd" } }] }
                ],
                "has_more": false,
                "next_page": null
            })))
            .mount(&server)
            .await;

        let account = AccountConfig {
            id: "oai-1".to_string(),
            provider: ProviderKind::OpenAiApi,
            label: "OpenAI API".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: Some(server.uri()),
            secret_storage: SecretStorageMode::Plaintext,
            keyring_account: None,
            plaintext_secret: Some("sk-admin-test".to_string()),
            email: None,
            config_dir: None,
            aws_profile: None,
            aws_region: None,
            aws_monthly_budget_usd: None,
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: RefreshPolicy::Inherit,
            monthly_budget_usd: Some(100.0),
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let snap = fetch(&Client::new(), &account).await.unwrap();
        assert_eq!(snap.status, SnapshotStatus::Healthy);
        assert!((snap.quota.unwrap().used - 20.0).abs() < 0.001);
    }
}
