//! Anthropic Admin API organization cost report (`GET /v1/organizations/cost_report`).
//!
//! Tracks month-to-date USD API spend across the organization using an Anthropic
//! Admin API key (`sk-ant-admin-...`) and compares it against an optional user
//! monthly budget.

use anyhow::{Context, Result, anyhow};
use chrono::{Datelike, TimeZone, Utc};
use reqwest::Client;
use serde::Deserialize;

use crate::{
    config::default_auto_account,
    models::{AccountConfig, ProviderKind, SnapshotStatus, UsageBucketSnapshot, UsageSnapshot},
};

use super::{endpoint, primary_quota, status_from_remaining, token_from_config};

const DEFAULT_ENDPOINT: &str = "https://api.anthropic.com/v1/organizations/cost_report";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const MAX_PAGES: usize = 20;

#[derive(Debug, Deserialize)]
struct CostReportPage {
    #[serde(default)]
    data: Vec<CostBucketEntry>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CostBucketEntry {
    #[serde(default)]
    amount: Option<serde_json::Value>,
    #[serde(default)]
    results: Vec<CostResultItem>,
}

#[derive(Debug, Deserialize)]
struct CostResultItem {
    #[serde(default)]
    amount: Option<serde_json::Value>,
}

pub(crate) fn detect() -> Option<AccountConfig> {
    let key = std::env::var("ANTHROPIC_ADMIN_KEY").ok()?;
    if key.trim().is_empty() {
        return None;
    }
    Some(default_auto_account(
        "anthropic-api-env",
        ProviderKind::AnthropicApi,
        "Anthropic API",
        std::path::PathBuf::from("env:ANTHROPIC_ADMIN_KEY"),
    ))
}

pub(crate) async fn fetch(http: &Client, account: &AccountConfig) -> Result<UsageSnapshot> {
    let key = token_from_config(account)?
        .or_else(|| {
            std::env::var("ANTHROPIC_ADMIN_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .ok_or_else(|| {
            anyhow!(
                "Missing Anthropic Admin API key (`sk-ant-admin-...`). Add it in Accounts or set ANTHROPIC_ADMIN_KEY."
            )
        })?;

    let base_url = endpoint(account, "BURNRATE_ANTHROPIC_COST_URL", DEFAULT_ENDPOINT)?;
    let now = Utc::now();
    let month_start = Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .expect("first of month is valid");
    let starting_at = month_start.to_rfc3339();
    let ending_at = now.to_rfc3339();

    let mut total_usd = 0.0;
    let mut next_page: Option<String> = None;

    for _ in 0..MAX_PAGES {
        let mut req = http
            .get(&base_url)
            .header("x-api-key", &key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("Accept", "application/json")
            .query(&[
                ("starting_at", starting_at.as_str()),
                ("ending_at", ending_at.as_str()),
                ("bucket_width", "1d"),
            ]);
        if let Some(ref cursor) = next_page {
            req = req.query(&[("page", cursor.as_str())]);
        }

        let resp = req
            .send()
            .await
            .context("failed to query Anthropic cost_report")?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "Anthropic Admin API returned {status}{}",
                if body.trim().is_empty() {
                    String::new()
                } else {
                    format!(": {}", body.chars().take(200).collect::<String>())
                }
            ));
        }

        let page: CostReportPage = resp
            .json()
            .await
            .context("failed to decode Anthropic cost_report response")?;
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
        id: "anthropic-mtd".to_string(),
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
        provider: ProviderKind::AnthropicApi,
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
        message: Some("Anthropic organization cost report (month-to-date).".to_string()),
        fetched_at: Utc::now(),
    })
}

fn sum_page_usd(page: &CostReportPage) -> f64 {
    // Anthropic's `/v1/organizations/cost_report` returns `amount` as a decimal
    // string in lowest currency units (USD cents), so divide by 100.0 for USD.
    let mut total_cents = 0.0;
    for entry in &page.data {
        if let Some(amount) = entry.amount.as_ref().and_then(parse_amount) {
            total_cents += amount;
        }
        for item in &entry.results {
            if let Some(amount) = item.amount.as_ref().and_then(parse_amount) {
                total_cents += amount;
            }
        }
    }
    total_cents / 100.0
}

fn parse_amount(value: &serde_json::Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse::<f64>().ok()))
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::models::{RefreshPolicy, SecretStorageMode};

    #[tokio::test]
    async fn fetches_and_sums_anthropic_cost_report() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .and(header("x-api-key", "sk-ant-admin-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    { "starting_at": "2026-12-01T00:00:00Z", "amount": "1425.00" },
                    { "starting_at": "2026-12-02T00:00:00Z", "results": [{ "amount": "575" }] }
                ],
                "has_more": false,
                "next_page": null
            })))
            .mount(&server)
            .await;

        let account = AccountConfig {
            id: "ant-1".to_string(),
            provider: ProviderKind::AnthropicApi,
            label: "Anthropic API".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: Some(server.uri()),
            secret_storage: SecretStorageMode::Plaintext,
            keyring_account: None,
            plaintext_secret: Some("sk-ant-admin-test".to_string()),
            email: None,
            config_dir: None,
            aws_profile: None,
            aws_region: None,
            aws_monthly_budget_usd: None,
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: RefreshPolicy::Inherit,
            monthly_budget_usd: Some(25.0),
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let snap = fetch(&Client::new(), &account).await.unwrap();
        assert_eq!(snap.status, SnapshotStatus::Warning);
        assert!((snap.quota.unwrap().used - 20.0).abs() < 0.001);
    }
}
