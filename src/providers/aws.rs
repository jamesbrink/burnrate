use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, anyhow};
use aws_config::{BehaviorVersion, meta::region::RegionProviderChain, retry::RetryConfig};
use aws_sdk_costexplorer::{
    Client as CostExplorerClient,
    operation::get_cost_and_usage::GetCostAndUsageOutput,
    operation::get_cost_forecast::GetCostForecastOutput,
    types::{
        CostCategoryValues, DateInterval, Dimension, DimensionValues, Expression, Granularity,
        GroupDefinition, GroupDefinitionType, Metric, MetricValue, TagValues,
    },
};
use aws_sdk_sts::Client as StsClient;
use aws_types::region::Region;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};

use crate::models::{
    AccountConfig, AwsCategoryConfig, AwsCostFilter, AwsGroupBy, AwsGroupByKind, ProviderKind,
    SnapshotStatus, UsageBucketSnapshot, UsageSnapshot,
};

use super::{overall_status, primary_quota};

const COST_METRIC: &str = "UnblendedCost";
const DEFAULT_REGION: &str = "us-east-1";
const USD: &str = "USD";
const MAX_AUTO_SERVICE_BUCKETS: usize = 8;
const MIN_DISPLAY_SERVICE_USD: f64 = 0.005;

fn normalize_usd(amount: f64) -> f64 {
    if !amount.is_finite() || amount.abs() < 1e-9 {
        0.0
    } else {
        amount
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct CostQueryResult {
    amount: f64,
    unit: String,
    estimated: bool,
    pages: usize,
    groups: Vec<CostGroup>,
}

#[derive(Debug, Clone, PartialEq)]
struct CostGroup {
    keys: Vec<String>,
    amount: f64,
    unit: String,
}

#[derive(Debug, Clone, PartialEq)]
struct AwsForecast {
    projected_total: f64,
    unit: String,
    from_aws_api: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct ForecastResolution {
    forecast: Option<AwsForecast>,
    billable_requests: usize,
    fallback_note: Option<&'static str>,
}

enum ForecastQueryOutcome {
    Ok(f64, String),
    Capped,
    ApiUnavailable,
}

#[derive(Debug)]
pub(crate) struct AwsFetchOutcome {
    pub snapshot: UsageSnapshot,
    pub billable_requests: u32,
}

#[derive(Debug)]
pub(crate) struct AwsFetchError {
    error: anyhow::Error,
    billable_requests: u32,
}

impl AwsFetchError {
    fn before_cost_explorer(error: anyhow::Error) -> Self {
        Self {
            error,
            billable_requests: 0,
        }
    }

    fn after_cost_explorer(error: anyhow::Error, billable_requests: u32) -> Self {
        Self {
            error,
            billable_requests: billable_requests.max(1),
        }
    }

    pub(crate) fn into_parts(self) -> (anyhow::Error, u32) {
        (self.error, self.billable_requests)
    }
}

/// Estimate the minimum number of billable Cost Explorer requests (`$0.01` each)
/// a single fetch of `account` will issue:
/// - 1 for the account-wide SERVICE query (`GetCostAndUsage`)
/// - +1 for AWS month-end forecast (`GetCostForecast`) when a monthly budget is set
/// - +1 per enabled non-SERVICE category
pub(crate) fn estimate_requests(account: &AccountConfig) -> u32 {
    estimate_requests_for(&account.aws_categories, account.aws_monthly_budget_usd)
}

/// Shared Cost Explorer request estimator used by both runtime cap planning and
/// live UI cost previews (Account editor & Settings).
pub(crate) fn estimate_requests_for(
    categories: &[AwsCategoryConfig],
    monthly_budget_usd: Option<f64>,
) -> u32 {
    let extra: u32 = categories
        .iter()
        .filter(|cat| cat.enabled && cat.id != "all-aws")
        .filter(|cat| {
            !matches!(
                &cat.filter,
                AwsCostFilter::Dimension { key, values }
                    if key.eq_ignore_ascii_case("SERVICE")
                        && values.iter().any(|v| !v.trim().is_empty())
            )
        })
        .count() as u32;
    let forecast = u32::from(monthly_budget_usd.is_some_and(|b| b.is_finite() && b > 0.0));
    1 + forecast + extra
}

/// Discover AWS profile names from `~/.aws/config` and `~/.aws/credentials`
/// (pure local file read — zero AWS API calls).
pub(crate) fn discover_aws_profiles() -> Vec<String> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut profiles = std::collections::BTreeSet::new();
    for (file, strip_profile_prefix) in [
        (home.join(".aws/config"), true),
        (home.join(".aws/credentials"), false),
    ] {
        let Ok(contents) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in contents.lines() {
            let trimmed = line.trim();
            if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let name = if strip_profile_prefix {
                    inner
                        .trim()
                        .strip_prefix("profile ")
                        .unwrap_or(inner.trim())
                } else {
                    inner.trim()
                };
                if !name.is_empty() && !name.starts_with("sso-session ") {
                    profiles.insert(name.to_string());
                }
            }
        }
    }
    profiles.into_iter().collect()
}

/// Fetches AWS Cost Explorer spend while atomically reserving every single
/// paginated `GetCostAndUsage` request via `reserve_page` BEFORE issuing it so
/// neither multi-page responses nor concurrent processes can overshoot the cap.
pub(crate) async fn fetch_with_reserver<F>(
    account: &AccountConfig,
    mut reserve_page: F,
) -> std::result::Result<AwsFetchOutcome, AwsFetchError>
where
    F: FnMut() -> Result<bool>,
{
    let shared_config = sdk_config(account).await;
    let identity = caller_identity(&shared_config)
        .await
        .map_err(AwsFetchError::before_cost_explorer)?;
    let client = cost_explorer_client(&shared_config);
    // Pin a single UTC calendar date for both `GetCostAndUsage` (`[month_start, tomorrow)`)
    // and `GetCostForecast` (`[tomorrow, next_month_start)`) so a fetch spanning UTC midnight
    // never skips a day or double-counts across a month boundary.
    let today = Utc::now().date_naive();
    let period = current_month_period_for(today).map_err(AwsFetchError::before_cost_explorer)?;

    // Query `GetCostAndUsage` at Monthly granularity grouped by `[SERVICE, USAGE_TYPE]`.
    // On UTC days 1–3 (when new-month billing may not have posted yet), include the
    // previous calendar month in the same single request (`[prev_month_start, tomorrow)`)
    // so Burnrate can show the prior month's breakdown behind the forecast. On days 4–31,
    // query only the current month (`[month_start, tomorrow)`) to keep row count small.
    let include_prev_month = should_query_prev_month(today);
    let account_period = if include_prev_month {
        two_month_period_for(today).map_err(AwsFetchError::before_cost_explorer)?
    } else {
        period.clone()
    };
    let mut requests_made = 0u32;
    let mut cap_truncated = false;
    let (overall, prev_month) = query_account_service_breakdown(
        &client,
        account_period,
        today,
        include_prev_month,
        &mut requests_made,
        &mut reserve_page,
        &mut cap_truncated,
    )
    .await
    .context("AWS Cost Explorer GetCostAndUsage failed for all AWS spend")
    .map_err(|err| AwsFetchError::after_cost_explorer(err, requests_made))?;

    let categories = enabled_categories(account);
    let mut category_results = Vec::new();
    for category in &categories {
        if let Some(result) = derive_service_category(category, &overall) {
            category_results.push((category, result));
            continue;
        }
        let filter = category_filter_expression(category)
            .map_err(|err| AwsFetchError::after_cost_explorer(err, requests_made))?;
        let group_by = group_definition(category.group_by.as_ref());
        let result = query_cost(
            &client,
            period.clone(),
            filter,
            group_by,
            &mut requests_made,
            &mut reserve_page,
            &mut cap_truncated,
        )
        .await;
        match result {
            Ok(res) => category_results.push((category, res)),
            Err(_) if cap_truncated => break,
            Err(err) => {
                return Err(AwsFetchError::after_cost_explorer(
                    err.context(format!(
                        "AWS Cost Explorer failed for category '{}'",
                        category.label
                    )),
                    requests_made,
                ));
            }
        }
    }

    let forecast_res = if cap_truncated {
        ForecastResolution::default()
    } else {
        resolve_month_forecast(
            account,
            &client,
            &overall,
            today,
            &mut requests_made,
            &mut reserve_page,
        )
        .await
    };

    let mut snapshot = snapshot_from_costs_with_prev(
        account,
        &identity,
        overall,
        prev_month,
        forecast_res,
        &category_results,
        today,
    );
    if cap_truncated {
        snapshot.status = SnapshotStatus::Stale;
        snapshot.message = Some(
            "Monthly AWS Cost Explorer request cap reached mid-fetch — showing partial results."
                .to_string(),
        );
    }
    Ok(AwsFetchOutcome {
        snapshot,
        billable_requests: requests_made,
    })
}

async fn resolve_month_forecast<F>(
    account: &AccountConfig,
    client: &CostExplorerClient,
    overall: &CostQueryResult,
    today: NaiveDate,
    requests_made: &mut u32,
    reserve_page: &mut F,
) -> ForecastResolution
where
    F: FnMut() -> Result<bool>,
{
    let Some(budget) = account.aws_monthly_budget_usd else {
        return ForecastResolution::default();
    };
    if !budget.is_finite() || budget <= 0.0 {
        return ForecastResolution::default();
    }

    // Last day of the month: `GetCostAndUsage` already covers [month_start, next_month_start),
    // so month-end spend equals MTD with zero extra API requests.
    let Some(period) = remaining_month_forecast_period_for(today).ok().flatten() else {
        return ForecastResolution {
            forecast: Some(AwsForecast {
                projected_total: overall.amount,
                unit: overall.unit.clone(),
                from_aws_api: true,
            }),
            billable_requests: 0,
            fallback_note: None,
        };
    };

    match query_remaining_month_forecast(client, period, requests_made, reserve_page).await {
        ForecastQueryOutcome::Ok(remaining_amount, unit) => ForecastResolution {
            forecast: Some(AwsForecast {
                projected_total: (overall.amount + remaining_amount).max(overall.amount),
                unit,
                from_aws_api: true,
            }),
            billable_requests: 1,
            fallback_note: None,
        },
        ForecastQueryOutcome::Capped => ForecastResolution {
            forecast: local_linear_month_projection(overall.amount, today).map(|est| AwsForecast {
                projected_total: est,
                unit: overall.unit.clone(),
                from_aws_api: false,
            }),
            billable_requests: 0,
            fallback_note: Some("monthly cap skipped AWS forecast — using linear estimate"),
        },
        ForecastQueryOutcome::ApiUnavailable => ForecastResolution {
            // Count the reserved request even when AWS returns an error or empty forecast so
            // `status_message` always matches `requests_made` and SQLite `aws_api_usage`.
            forecast: local_linear_month_projection(overall.amount, today).map(|est| AwsForecast {
                projected_total: est,
                unit: overall.unit.clone(),
                from_aws_api: false,
            }),
            billable_requests: 1,
            fallback_note: Some("AWS forecast unavailable — using linear estimate"),
        },
    }
}

async fn query_remaining_month_forecast<F>(
    client: &CostExplorerClient,
    period: DateInterval,
    requests_made: &mut u32,
    reserve_page: &mut F,
) -> ForecastQueryOutcome
where
    F: FnMut() -> Result<bool>,
{
    match reserve_page() {
        Ok(true) => {}
        Ok(false) | Err(_) => return ForecastQueryOutcome::Capped,
    }
    *requests_made = requests_made.saturating_add(1);
    let Ok(output) = client
        .get_cost_forecast()
        .time_period(period)
        .metric(Metric::UnblendedCost)
        .granularity(Granularity::Monthly)
        .send()
        .await
    else {
        return ForecastQueryOutcome::ApiUnavailable;
    };
    match parse_forecast_output(&output) {
        Some((amount, unit)) => ForecastQueryOutcome::Ok(amount, unit),
        None => ForecastQueryOutcome::ApiUnavailable,
    }
}

fn parse_forecast_output(output: &GetCostForecastOutput) -> Option<(f64, String)> {
    if let Some(total) = output.total()
        && let Some(amount_str) = total.amount()
        && let Ok(amount) = amount_str.parse::<f64>()
        && amount.is_finite()
    {
        let unit = total.unit().unwrap_or(USD).to_string();
        return Some((amount.max(0.0), unit));
    }

    let mut sum = 0.0;
    let mut any = false;
    for entry in output.forecast_results_by_time() {
        if let Some(mean) = entry.mean_value()
            && let Ok(val) = mean.parse::<f64>()
            && val.is_finite()
        {
            sum += val.max(0.0);
            any = true;
        }
    }
    any.then(|| (sum, USD.to_string()))
}

fn first_day_of_prev_month(today: NaiveDate) -> Option<NaiveDate> {
    if today.month() == 1 {
        NaiveDate::from_ymd_opt(today.year() - 1, 12, 1)
    } else {
        NaiveDate::from_ymd_opt(today.year(), today.month() - 1, 1)
    }
}

fn month_short_label(date: NaiveDate) -> String {
    date.format("%b").to_string()
}

fn month_long_label(date: NaiveDate) -> String {
    date.format("%B").to_string()
}

/// Only widen the account-wide query to include the previous calendar month on
/// UTC days 1–3, when Cost Explorer's new-month billing lag can make MTD $0.00
/// (or a few cents) while the month-end forecast reflects last month's spend.
fn should_query_prev_month(today: NaiveDate) -> bool {
    today.day() <= 3
}

/// Decide whether to surface the previous UTC month's service breakdown.
/// Triggers only on UTC days 1–3 when the previous month had meaningful spend
/// AND current MTD is still empty or a tiny fraction (<5%) of prior-month spend.
fn should_show_prev_month_fallback(
    today: NaiveDate,
    overall: &CostQueryResult,
    prev_month: &CostQueryResult,
) -> bool {
    if !should_query_prev_month(today) {
        return false;
    }
    let prev_pos = positive_service_total(prev_month);
    if prev_pos < MIN_DISPLAY_SERVICE_USD {
        return false;
    }
    let cur_pos = positive_service_total(overall);
    cur_pos < MIN_DISPLAY_SERVICE_USD || cur_pos < prev_pos * 0.05
}

fn positive_service_total(source: &CostQueryResult) -> f64 {
    let mut by_service: BTreeMap<&str, f64> = BTreeMap::new();
    for group in &source.groups {
        if let Some(service) = group
            .keys
            .first()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            *by_service.entry(service).or_insert(0.0) += group.amount;
        }
    }
    by_service
        .into_values()
        .filter(|&amt| amt >= MIN_DISPLAY_SERVICE_USD)
        .sum()
}

fn format_currency_amount(amount: f64, unit: &str) -> String {
    let amount = normalize_usd(amount);
    if unit.eq_ignore_ascii_case(USD) || unit.is_empty() {
        if amount < 0.0 {
            format!("-${:.2}", amount.abs())
        } else {
            format!("${amount:.2}")
        }
    } else {
        format!("{amount:.2} {unit}")
    }
}

fn first_day_of_next_month(today: NaiveDate) -> Option<NaiveDate> {
    if today.month() == 12 {
        NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)
    }
}

fn first_of_next_month_utc(today: NaiveDate) -> Option<DateTime<Utc>> {
    let next = first_day_of_next_month(today)?;
    Utc.with_ymd_and_hms(next.year(), next.month(), next.day(), 0, 0, 0)
        .single()
}

/// Build the future forecast window `[tomorrow, first_of_next_month)`.
/// Returns `Ok(None)` on the last day of the month when `GetCostAndUsage`
/// (`[month_start, tomorrow)`) already covers the full month.
fn remaining_month_forecast_period_for(today: NaiveDate) -> Result<Option<DateInterval>> {
    let tomorrow = today
        .succ_opt()
        .ok_or_else(|| anyhow!("failed to build forecast start date"))?;
    let next_month = first_day_of_next_month(today)
        .ok_or_else(|| anyhow!("failed to build next month start date"))?;
    if tomorrow >= next_month {
        return Ok(None);
    }
    DateInterval::builder()
        .start(tomorrow.format("%Y-%m-%d").to_string())
        .end(next_month.format("%Y-%m-%d").to_string())
        .build()
        .map(Some)
        .context("failed to build AWS Cost Explorer forecast period")
}

/// Zero-cost linear month-end spend projection used as a fallback when AWS
/// `GetCostForecast` is unavailable or when patching a cached snapshot in-place
/// after a budget edit. Requires `today.day() >= 2` to avoid noisy Day-1 spikes.
pub(crate) fn local_linear_month_projection(mtd: f64, today: NaiveDate) -> Option<f64> {
    if !mtd.is_finite() || mtd < 0.0 || today.day() < 2 {
        return None;
    }
    let month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;
    let next_month = first_day_of_next_month(today)?;
    let days_in_month = (next_month - month_start).num_days() as f64;
    let elapsed_days = f64::from(today.day());
    if days_in_month <= 0.0 || elapsed_days <= 0.0 {
        return None;
    }
    Some((mtd * (days_in_month / elapsed_days)).max(mtd))
}

/// Status rule for `aws-projected`: Healthy while projected month-end spend
/// remains under budget; Warning once projected spend reaches or exceeds budget.
pub(crate) fn projected_budget_status(projected: f64, limit: Option<f64>) -> SnapshotStatus {
    match limit {
        Some(limit) if limit > 0.0 && projected >= limit => SnapshotStatus::Warning,
        _ => SnapshotStatus::Healthy,
    }
}

/// Synthesize a fallback `aws-projected` bucket from an existing MTD spend when
/// a user adds a monthly budget to a cached AWS snapshot (zero API cost).
pub(crate) fn synthesize_projected_bucket(
    mtd_used: f64,
    unit: &str,
    budget: Option<f64>,
    today: NaiveDate,
) -> Option<UsageBucketSnapshot> {
    if !mtd_used.is_finite() {
        return None;
    }
    let limit = budget.filter(|b| b.is_finite() && *b > 0.0)?;
    let projected = if remaining_month_forecast_period_for(today)
        .ok()
        .flatten()
        .is_none()
    {
        mtd_used
    } else {
        local_linear_month_projection(mtd_used, today)?
    };
    Some(projected_cost_bucket(
        projected,
        unit,
        Some(limit),
        false,
        first_of_next_month_utc(today),
    ))
}

fn projected_cost_bucket(
    projected: f64,
    unit: &str,
    limit: Option<f64>,
    from_aws_api: bool,
    reset_at: Option<DateTime<Utc>>,
) -> UsageBucketSnapshot {
    let remaining = limit.map(|b| (b - projected).max(0.0));
    UsageBucketSnapshot {
        id: "aws-projected".to_string(),
        label: if from_aws_api {
            "Projected month".to_string()
        } else {
            "Projected month (est.)".to_string()
        },
        window: Some(if from_aws_api {
            "month-end forecast".to_string()
        } else {
            "month-end estimate".to_string()
        }),
        used: projected,
        limit,
        remaining,
        unit: unit.to_string(),
        reset_at,
        status: projected_budget_status(projected, limit),
    }
}

/// Reuse the account-wide SERVICE grouping for category filters whose only
/// semantic requirement is a set of service names. Category groupings are not
/// exposed as separate buckets, so deriving their aggregate preserves the wire
/// result while avoiding another Cost Explorer request.
fn derive_service_category(
    category: &AwsCategoryConfig,
    overall: &CostQueryResult,
) -> Option<CostQueryResult> {
    if category.id == "all-aws" {
        let mut result = overall.clone();
        result.pages = 0;
        return Some(result);
    }
    let AwsCostFilter::Dimension { key, values } = &category.filter else {
        return None;
    };
    if !key.eq_ignore_ascii_case("SERVICE") {
        return None;
    }
    let wanted: Vec<&str> = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect();
    if wanted.is_empty() {
        return None;
    }

    let amount = normalize_usd(
        overall
            .groups
            .iter()
            .filter(|group| {
                group.keys.first().is_some_and(|service| {
                    wanted
                        .iter()
                        .any(|value| service.eq_ignore_ascii_case(value))
                })
            })
            .map(|group| group.amount)
            .sum(),
    );
    Some(CostQueryResult {
        amount,
        unit: overall.unit.clone(),
        estimated: overall.estimated,
        pages: 0,
        groups: Vec::new(),
    })
}

fn service_slug(service: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in service.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "other".to_string()
    } else {
        slug
    }
}

fn short_aws_service_name(service: &str) -> String {
    let trimmed = service.trim();
    match trimmed {
        "Amazon Simple Storage Service" => "S3".to_string(),
        "Amazon Elastic Compute Cloud - Compute" => "EC2 Compute".to_string(),
        "EC2 - Other" => "EC2 - Other".to_string(),
        "AWS Data Transfer" => "Data Transfer".to_string(),
        "Amazon CloudFront" => "CloudFront".to_string(),
        "Amazon Virtual Private Cloud" => "VPC".to_string(),
        "Amazon Relational Database Service" => "RDS".to_string(),
        "Amazon Route 53" => "Route 53".to_string(),
        "Amazon Bedrock" => "Bedrock".to_string(),
        "Amazon Elastic Load Balancing" => "Load Balancing".to_string(),
        "Amazon CloudWatch" => "CloudWatch".to_string(),
        "AWS Secrets Manager" => "Secrets Manager".to_string(),
        "AWS Key Management Service" => "KMS".to_string(),
        "Amazon DynamoDB" => "DynamoDB".to_string(),
        "AWS Lambda" => "Lambda".to_string(),
        "Amazon Elastic Container Service" => "ECS".to_string(),
        "Amazon Elastic Kubernetes Service" => "EKS".to_string(),
        "Amazon EC2 Container Registry (ECR)" => "ECR".to_string(),
        "Amazon ElastiCache" => "ElastiCache".to_string(),
        "Amazon Simple Queue Service" => "SQS".to_string(),
        "Amazon Simple Notification Service" => "SNS".to_string(),
        "Amazon Simple Email Service" => "SES".to_string(),
        "AWS Cost Explorer" => "Cost Explorer".to_string(),
        other => other
            .strip_prefix("Amazon ")
            .or_else(|| other.strip_prefix("AWS "))
            .unwrap_or(other)
            .to_string(),
    }
}

/// Classify raw AWS Cost Explorer `USAGE_TYPE` strings (e.g. `USW1-DataTransfer-Out-Bytes`,
/// `USW1-DataTransfer-Regional-Bytes`, `USW1-AWS-Out-Bytes`, `USE1-NatGateway-Bytes`,
/// `USW1-TimedStorage-ByteHrs`) into accurate, human-readable cost drivers.
fn classify_usage_type(usage_type: &str) -> &'static str {
    let lower = usage_type.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "n/a" || lower == "nousagetype" {
        return "Other usage";
    }
    if lower.contains("natgateway") {
        return "NAT Gateway";
    }
    // Distinguish inter-AZ and inter-region transfer from internet egress!
    if lower.contains("datatransfer-regional") || lower.contains("interzone") {
        return "Inter-AZ transfer";
    }
    if lower.contains("aws-out-bytes") || lower.contains("aws-in-bytes") {
        return "Inter-region transfer";
    }
    if lower.contains("datatransfer-out")
        || lower.contains("cloudfront-out-bytes")
        || lower.contains("-out-bytes")
        || lower.contains("internetout")
        || lower.contains("egress")
    {
        return "Internet egress";
    }
    if lower.contains("datatransfer") {
        return "Data transfer";
    }
    if lower.contains("publicipv4") || lower.contains("elasticip") {
        return "Public IPv4";
    }
    if lower.contains("timedstorage")
        || lower.contains("volumeusage")
        || lower.contains("snapshotusage")
        || lower.contains("storageusage")
        || lower.contains("glacier")
        || lower.contains("backupstorage")
        || lower.contains("ebs:")
    {
        return "Storage";
    }
    if lower.contains("boxusage")
        || lower.contains("dedicatedusage")
        || lower.contains("fargate")
        || lower.contains("lambda-gb-second")
        || lower.contains("instanceusage")
        || lower.contains("nodeusage")
        || lower.contains("spotusage")
        || lower.contains("heavyusage")
        || lower.contains("runinstances")
    {
        return "Compute";
    }
    if lower.contains("inputtokens")
        || lower.contains("outputtokens")
        || lower.contains("input-tokens")
        || lower.contains("output-tokens")
        || lower.contains("inputtokencount")
        || lower.contains("outputtokencount")
        || lower.contains("cacheread")
        || lower.contains("cachewrite")
        || lower.contains("cache-read")
        || lower.contains("cache-write")
    {
        return "Inference / Tokens";
    }
    if lower.contains("requests-tier")
        || lower.contains("requests-http")
        || lower.contains("requests-https")
        || lower.contains("apirequest")
        || lower.contains("-request")
    {
        return "API Requests";
    }
    if lower.contains("rds:")
        || lower.contains("aurora")
        || lower.contains("capacityunit")
        || lower.contains("storageiousage")
        || lower.contains("serverlessv2usage")
    {
        return "Database";
    }
    if lower.contains("hostedzone")
        || lower.contains("healthcheck")
        || lower.contains("loadbalancerusage")
        || lower.contains("lcuusage")
        || lower.contains("standard-queries")
    {
        return "DNS / Load Balancing";
    }
    if lower.contains("dataprocessing-bytes")
        || lower.contains("ingest-bytes")
        || lower.contains("putlogevents")
        || lower.contains("metric")
        || lower.contains("alarm")
    {
        return "Logging / Metrics";
    }
    "Other usage"
}

#[derive(Debug, Default)]
struct ServiceSpendAggregate {
    total: f64,
    unit: String,
    drivers: BTreeMap<&'static str, f64>,
}

fn summarize_service_drivers(
    drivers: &BTreeMap<&'static str, f64>,
    service_total: f64,
    unit: &str,
) -> String {
    if service_total <= 0.0 || drivers.is_empty() {
        return String::new();
    }
    let mut ranked: Vec<(&'static str, f64)> = drivers
        .iter()
        .filter(|&(_, &amt)| amt >= MIN_DISPLAY_SERVICE_USD)
        .map(|(&name, &amt)| (name, amt))
        .collect();
    if ranked.len() == 1 && ranked[0].0 == "Other usage" {
        return String::new();
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked
        .into_iter()
        .take(2)
        .map(|(name, amt)| format!("{name} {}", format_currency_amount(amt, unit)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn build_service_buckets(
    source: &CostQueryResult,
    id_prefix: &str,
    period_tag: &str,
) -> (Vec<UsageBucketSnapshot>, Vec<String>) {
    let mut by_service: BTreeMap<String, ServiceSpendAggregate> = BTreeMap::new();
    for group in &source.groups {
        let Some(service) = group
            .keys
            .first()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let entry =
            by_service
                .entry(service.to_string())
                .or_insert_with(|| ServiceSpendAggregate {
                    total: 0.0,
                    unit: if group.unit.is_empty() {
                        source.unit.clone()
                    } else {
                        group.unit.clone()
                    },
                    drivers: BTreeMap::new(),
                });
        entry.total += group.amount;
        if let Some(usage_type) = group.keys.get(1) {
            let driver = classify_usage_type(usage_type);
            *entry.drivers.entry(driver).or_insert(0.0) += group.amount;
        }
    }

    let mut positive: Vec<(String, ServiceSpendAggregate)> = Vec::new();
    let mut credits: Vec<(String, ServiceSpendAggregate)> = Vec::new();
    for (service, agg) in by_service {
        if agg.total >= MIN_DISPLAY_SERVICE_USD {
            positive.push((service, agg));
        } else if agg.total <= -MIN_DISPLAY_SERVICE_USD {
            credits.push((service, agg));
        }
    }
    positive.sort_by(|a, b| b.1.total.total_cmp(&a.1.total).then_with(|| a.0.cmp(&b.0)));
    credits.sort_by(|a, b| {
        b.1.total
            .abs()
            .total_cmp(&a.1.total.abs())
            .then_with(|| a.0.cmp(&b.0))
    });

    if positive.is_empty() && credits.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let positive_total: f64 = positive.iter().map(|(_, agg)| agg.total).sum();

    let mut buckets = Vec::new();
    // Only record services that are actually displayed individually so a 9th-ranked
    // explicitly enabled category is never mistakenly suppressed as "already shown".
    let mut displayed_services = Vec::new();
    let mut remainder_pos = 0.0;
    let mut remainder_pos_count = 0usize;

    for (idx, (service, agg)) in positive.into_iter().enumerate() {
        if idx >= MAX_AUTO_SERVICE_BUCKETS {
            remainder_pos += agg.total;
            remainder_pos_count += 1;
            continue;
        }
        displayed_services.push(service.clone());
        let amount = normalize_usd(agg.total);
        let pct_part = if positive_total > 0.0 {
            let pct = (amount / positive_total * 100.0).round();
            format!("{pct:.0}% · {period_tag}")
        } else {
            period_tag.to_string()
        };
        let driver_part = summarize_service_drivers(&agg.drivers, amount, &agg.unit);
        // Put the driver FIRST so narrow UI slots (like the tray dropdown) keep the
        // highest-signal information visible even when truncated.
        let window = if driver_part.is_empty() {
            pct_part
        } else {
            format!("{driver_part} · {pct_part}")
        };
        let mut bucket = cost_bucket(
            format!("{id_prefix}{}", service_slug(&service)),
            short_aws_service_name(&service),
            amount,
            &agg.unit,
            None,
        );
        bucket.window = Some(window);
        buckets.push(bucket);
    }

    if remainder_pos_count > 0 && remainder_pos >= MIN_DISPLAY_SERVICE_USD {
        let amount = normalize_usd(remainder_pos);
        let mut bucket = cost_bucket(
            format!("{id_prefix}other-aws-services"),
            format!("Other AWS ({remainder_pos_count})"),
            amount,
            source.unit.as_str(),
            None,
        );
        bucket.window = Some(if positive_total > 0.0 {
            let pct = (amount / positive_total * 100.0).round();
            format!("{pct:.0}% · {period_tag}")
        } else {
            period_tag.to_string()
        });
        buckets.push(bucket);
    }

    // Surface negative credits/refunds separately so they never silently cancel
    // positive spend inside "Other AWS".
    if !credits.is_empty() {
        let credit_total = normalize_usd(credits.iter().map(|(_, a)| a.total).sum());
        let credit_unit = credits
            .first()
            .map(|(_, a)| a.unit.as_str())
            .filter(|u| !u.is_empty())
            .unwrap_or(source.unit.as_str());
        let label = if credits.len() == 1 {
            short_aws_service_name(&credits[0].0)
        } else {
            format!("Credits & refunds ({})", credits.len())
        };
        if credits.len() == 1 {
            displayed_services.push(credits[0].0.clone());
        }
        let mut bucket = cost_bucket(
            format!("{id_prefix}credits-and-refunds"),
            label,
            credit_total,
            credit_unit,
            None,
        );
        bucket.window = Some(format!("Credits / refunds · {period_tag}"));
        buckets.push(bucket);
    }

    (buckets, displayed_services)
}

fn is_default_service_category(category: &AwsCategoryConfig) -> bool {
    matches!(
        category.id.as_str(),
        "all-aws" | "bedrock" | "ec2-compute" | "s3"
    ) && matches!(
        &category.filter,
        AwsCostFilter::Dimension { key, .. } if key.eq_ignore_ascii_case("SERVICE")
    )
}

#[cfg(test)]
fn snapshot_from_costs(
    account: &AccountConfig,
    identity: &str,
    overall: CostQueryResult,
    category_results: &[(&AwsCategoryConfig, CostQueryResult)],
) -> UsageSnapshot {
    snapshot_from_costs_at(
        account,
        identity,
        overall,
        ForecastResolution::default(),
        category_results,
        Utc::now().date_naive(),
    )
}

#[cfg(test)]
fn snapshot_from_costs_at(
    account: &AccountConfig,
    identity: &str,
    overall: CostQueryResult,
    forecast_res: ForecastResolution,
    category_results: &[(&AwsCategoryConfig, CostQueryResult)],
    today: NaiveDate,
) -> UsageSnapshot {
    snapshot_from_costs_with_prev(
        account,
        identity,
        overall,
        CostQueryResult::default(),
        forecast_res,
        category_results,
        today,
    )
}

fn snapshot_from_costs_with_prev(
    account: &AccountConfig,
    identity: &str,
    overall: CostQueryResult,
    prev_month: CostQueryResult,
    forecast_res: ForecastResolution,
    category_results: &[(&AwsCategoryConfig, CostQueryResult)],
    today: NaiveDate,
) -> UsageSnapshot {
    let mut any_estimated = overall.estimated;
    let mut total_pages = overall.pages + forecast_res.billable_requests;
    let month_reset_at = first_of_next_month_utc(today);
    let mtd_amount = normalize_usd(overall.amount);

    let mut buckets = Vec::new();
    let mut mtd_bucket = cost_bucket(
        "aws-mtd",
        "AWS month-to-date",
        mtd_amount,
        overall.unit.as_str(),
        account.aws_monthly_budget_usd,
    );
    mtd_bucket.reset_at = month_reset_at;
    buckets.push(mtd_bucket);

    let has_forecast = forecast_res.forecast.is_some();
    if let Some(forecast) = forecast_res.forecast {
        buckets.push(projected_cost_bucket(
            normalize_usd(forecast.projected_total),
            forecast.unit.as_str(),
            account.aws_monthly_budget_usd,
            forecast.from_aws_api,
            month_reset_at,
        ));
    }

    let cur_month_short = month_short_label(today);
    let prev_month_date = first_day_of_prev_month(today);
    let prev_month_short = prev_month_date
        .map(month_short_label)
        .unwrap_or_else(|| "Prior".to_string());
    let prev_month_long = prev_month_date
        .map(month_long_label)
        .unwrap_or_else(|| "Prior month".to_string());

    let (mtd_service_buckets, mtd_services) =
        build_service_buckets(&overall, "aws-service-", "MTD");
    let show_prev_fallback = should_show_prev_month_fallback(today, &overall, &prev_month);
    let (prev_service_buckets, prev_services) = if show_prev_fallback {
        build_service_buckets(&prev_month, "aws-prev-service-", &prev_month_short)
    } else {
        (Vec::new(), Vec::new())
    };
    let showing_prev_fallback = !prev_service_buckets.is_empty();
    if showing_prev_fallback {
        any_estimated |= prev_month.estimated;
    }

    let mut displayed_services: Vec<String> = Vec::new();
    if !mtd_service_buckets.is_empty() {
        displayed_services.extend(mtd_services);
        buckets.extend(mtd_service_buckets);
    }
    if showing_prev_fallback {
        let prev_total = normalize_usd(prev_month.amount);
        let mut prev_bucket = cost_bucket(
            "aws-prev-month",
            format!("{prev_month_long} (UTC billing)"),
            prev_total,
            prev_month.unit.as_str(),
            None,
        );
        let reason = match (overall.groups.is_empty(), has_forecast) {
            (true, true) => format!("{cur_month_short} billing pending · drives forecast"),
            (true, false) => format!("{cur_month_short} billing pending"),
            (false, true) => format!("Early {cur_month_short} · drives forecast"),
            (false, false) => format!("Early {cur_month_short} · prior full month"),
        };
        prev_bucket.window = Some(reason);
        buckets.push(prev_bucket);
        displayed_services.extend(prev_services);
        buckets.extend(prev_service_buckets);
    }

    let has_auto_breakdown = !displayed_services.is_empty();
    for (category, result) in category_results {
        any_estimated |= result.estimated;
        total_pages += result.pages;
        // When live service breakdown is shown, omit redundant `All AWS` and
        // already-displayed or empty default SERVICE buckets (`Bedrock`, `EC2 compute`, `S3`).
        if has_auto_breakdown && category.id == "all-aws" {
            continue;
        }
        if has_auto_breakdown
            && is_default_service_category(category)
            && let AwsCostFilter::Dimension { values, .. } = &category.filter
        {
            let already_shown = values.iter().any(|v| {
                displayed_services
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(v.trim()))
            });
            if already_shown || result.amount.abs() < MIN_DISPLAY_SERVICE_USD {
                continue;
            }
        }
        buckets.push(cost_bucket(
            format!("aws-category-{}", category.id),
            category.label.clone(),
            normalize_usd(result.amount),
            result.unit.as_str(),
            None,
        ));
    }

    let status = overall_status(&buckets);
    let quota = primary_quota(&buckets);
    let prev_note = if showing_prev_fallback {
        let prev_amt = format_currency_amount(prev_month.amount, prev_month.unit.as_str());
        Some(if overall.groups.is_empty() {
            format!(
                "{cur_month_short} billing not posted yet — showing {prev_month_long} breakdown ({prev_amt})"
            )
        } else {
            format!("Early {cur_month_short} — showing {prev_month_long} breakdown ({prev_amt})")
        })
    } else {
        None
    };
    let message = status_message(
        account,
        identity,
        any_estimated,
        total_pages,
        category_results.len(),
        forecast_res.fallback_note,
        prev_note.as_deref(),
    );

    UsageSnapshot {
        account_id: account.id.clone(),
        provider: ProviderKind::Aws,
        label: account.label.clone(),
        status,
        email: None,
        subscription: None,
        usage_buckets: buckets,
        quota,
        message,
        fetched_at: Utc::now(),
    }
}

async fn sdk_config(account: &AccountConfig) -> aws_types::SdkConfig {
    let region = account
        .aws_region
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(DEFAULT_REGION)
        .to_string();
    let region_provider = RegionProviderChain::first_try(Some(Region::new(region)));
    let mut loader = aws_config::defaults(BehaviorVersion::latest()).region(region_provider);
    if let Some(profile) = account
        .aws_profile
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        loader = loader.profile_name(profile);
    }
    loader.load().await
}

/// Builds a Cost Explorer client with automatic SDK retries disabled (`max_attempts = 1`)
/// so every atomic `reserve_page()` slot maps 1-to-1 to at most one outbound HTTP attempt
/// (even when `SdkConfig` defaults to 3 attempts or `AWS_MAX_ATTEMPTS` is set higher).
/// Free STS / credential-provider calls on `shared_config` keep normal SDK retries.
fn cost_explorer_client(shared_config: &aws_types::SdkConfig) -> CostExplorerClient {
    let conf = aws_sdk_costexplorer::config::Builder::from(shared_config)
        .retry_config(RetryConfig::disabled())
        .build();
    CostExplorerClient::from_conf(conf)
}

async fn caller_identity(config: &aws_types::SdkConfig) -> Result<String> {
    let identity = StsClient::new(config)
        .get_caller_identity()
        .send()
        .await
        .map_err(|error| anyhow!(aws_permission_message(error)))?;
    let account = identity.account().unwrap_or("unknown-account");
    let arn = identity.arn().unwrap_or("unknown-arn");
    Ok(format!("{account} ({arn})"))
}

async fn query_cost<F>(
    client: &CostExplorerClient,
    period: DateInterval,
    filter: Option<Expression>,
    group_by: Option<GroupDefinition>,
    requests_made: &mut u32,
    reserve_page: &mut F,
    cap_truncated: &mut bool,
) -> Result<CostQueryResult>
where
    F: FnMut() -> Result<bool>,
{
    let mut next_page_token: Option<String> = None;
    let mut aggregate = CostQueryResult {
        unit: USD.to_string(),
        ..CostQueryResult::default()
    };

    loop {
        // Atomically reserve this page in SQLite BEFORE calling AWS so neither
        // concurrent processes nor a mid-fetch crash can overshoot the cap.
        let allowed = reserve_page()
            .context("Blocked billable AWS Cost Explorer page: cap accounting failed")?;
        if !allowed {
            *cap_truncated = true;
            if aggregate.pages == 0 {
                return Err(anyhow!("Monthly AWS Cost Explorer request cap reached."));
            }
            break;
        }
        let mut request = client
            .get_cost_and_usage()
            .time_period(period.clone())
            .granularity(Granularity::Monthly)
            .metrics(COST_METRIC);
        if let Some(filter) = filter.clone() {
            request = request.filter(filter);
        }
        if let Some(group_by) = group_by.clone() {
            request = request.group_by(group_by);
        }
        if let Some(token) = next_page_token.clone() {
            request = request.next_page_token(token);
        }

        *requests_made = requests_made.saturating_add(1);
        let page = request
            .send()
            .await
            .map_err(|error| anyhow!(aws_permission_message(error)))?;
        merge_page(&mut aggregate, parse_cost_page(&page));
        next_page_token = page.next_page_token().map(ToString::to_string);
        if next_page_token.is_none() {
            break;
        }
    }

    Ok(aggregate)
}

#[cfg(test)]
fn current_month_period() -> Result<DateInterval> {
    current_month_period_for(Utc::now().date_naive())
}

async fn query_account_service_breakdown<F>(
    client: &CostExplorerClient,
    period: DateInterval,
    today: NaiveDate,
    include_prev_month: bool,
    requests_made: &mut u32,
    reserve_page: &mut F,
    cap_truncated: &mut bool,
) -> Result<(CostQueryResult, CostQueryResult)>
where
    F: FnMut() -> Result<bool>,
{
    let current_start = format!("{:04}-{:02}-01", today.year(), today.month());
    let prev_start = if include_prev_month {
        first_day_of_prev_month(today)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let group_service = GroupDefinition::builder()
        .r#type(GroupDefinitionType::Dimension)
        .key("SERVICE")
        .build();
    let group_usage = GroupDefinition::builder()
        .r#type(GroupDefinitionType::Dimension)
        .key("USAGE_TYPE")
        .build();

    let mut next_page_token: Option<String> = None;
    let mut current = CostQueryResult {
        unit: String::new(),
        ..CostQueryResult::default()
    };
    let mut prev = CostQueryResult {
        unit: String::new(),
        ..CostQueryResult::default()
    };

    loop {
        let allowed = reserve_page()
            .context("Blocked billable AWS Cost Explorer page: cap accounting failed")?;
        if !allowed {
            *cap_truncated = true;
            // Never return a partial/incomplete account-wide query (a truncated
            // multi-page response could omit current-month rows and overwrite the
            // cached snapshot with a false $0.00 month).
            return Err(anyhow!("Monthly AWS Cost Explorer request cap reached."));
        }
        let mut request = client
            .get_cost_and_usage()
            .time_period(period.clone())
            .granularity(Granularity::Monthly)
            .metrics(COST_METRIC)
            .group_by(group_service.clone())
            .group_by(group_usage.clone());
        if let Some(token) = next_page_token.clone() {
            request = request.next_page_token(token);
        }

        *requests_made = requests_made.saturating_add(1);
        let page = request
            .send()
            .await
            .map_err(|error| anyhow!(aws_permission_message(error)))?;
        let (cur_page, prev_page) = parse_two_month_page(&page, &current_start, &prev_start);
        merge_page(&mut current, cur_page);
        merge_page(&mut prev, prev_page);
        next_page_token = page.next_page_token().map(ToString::to_string);
        if next_page_token.is_none() {
            break;
        }
    }

    if current.unit.is_empty() {
        current.unit = if !prev.unit.is_empty() {
            prev.unit.clone()
        } else {
            USD.to_string()
        };
    }
    if prev.unit.is_empty() {
        prev.unit = current.unit.clone();
    }

    Ok((current, prev))
}

fn two_month_period_for(today: NaiveDate) -> Result<DateInterval> {
    let start = first_day_of_prev_month(today)
        .ok_or_else(|| anyhow!("failed to build previous month start date"))?;
    let end = today
        .succ_opt()
        .ok_or_else(|| anyhow!("failed to build Cost Explorer end date"))?;
    DateInterval::builder()
        .start(start.format("%Y-%m-%d").to_string())
        .end(end.format("%Y-%m-%d").to_string())
        .build()
        .context("failed to build AWS Cost Explorer two-month period")
}

fn current_month_period_for(today: NaiveDate) -> Result<DateInterval> {
    let start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)
        .ok_or_else(|| anyhow!("failed to build current month start date"))?;
    let end = today
        .succ_opt()
        .ok_or_else(|| anyhow!("failed to build Cost Explorer end date"))?;
    DateInterval::builder()
        .start(start.format("%Y-%m-%d").to_string())
        .end(end.format("%Y-%m-%d").to_string())
        .build()
        .context("failed to build AWS Cost Explorer time period")
}

fn enabled_categories(account: &AccountConfig) -> Vec<AwsCategoryConfig> {
    account
        .aws_categories
        .iter()
        .filter(|category| category.enabled)
        .cloned()
        .collect()
}

fn category_filter_expression(category: &AwsCategoryConfig) -> Result<Option<Expression>> {
    if category.id == "all-aws" {
        Ok(None)
    } else {
        filter_expression(&category.filter).map(Some)
    }
}

fn filter_expression(filter: &AwsCostFilter) -> Result<Expression> {
    match filter {
        AwsCostFilter::Dimension { key, values } => {
            let values = clean_values(values, key)?;
            let mut dimensions = DimensionValues::builder().key(Dimension::from(key.as_str()));
            for value in values {
                dimensions = dimensions.values(value);
            }
            Ok(Expression::builder().dimensions(dimensions.build()).build())
        }
        AwsCostFilter::Tag { key, values } => {
            let values = clean_values(values, key)?;
            let mut tags = TagValues::builder().key(key);
            for value in values {
                tags = tags.values(value);
            }
            Ok(Expression::builder().tags(tags.build()).build())
        }
        AwsCostFilter::CostCategory { key, values } => {
            let values = clean_values(values, key)?;
            let mut cost_category = CostCategoryValues::builder().key(key);
            for value in values {
                cost_category = cost_category.values(value);
            }
            Ok(Expression::builder()
                .cost_categories(cost_category.build())
                .build())
        }
    }
}

fn clean_values(values: &[String], key: &str) -> Result<Vec<String>> {
    let values: Vec<String> = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .collect();
    if values.is_empty() {
        Err(anyhow!(
            "AWS Cost Explorer filter '{key}' must include at least one value"
        ))
    } else {
        Ok(values)
    }
}

fn group_definition(group_by: Option<&AwsGroupBy>) -> Option<GroupDefinition> {
    group_by.map(|group| {
        let group_type = match group.kind {
            AwsGroupByKind::Dimension => GroupDefinitionType::Dimension,
            AwsGroupByKind::Tag => GroupDefinitionType::Tag,
            AwsGroupByKind::CostCategory => GroupDefinitionType::CostCategory,
        };
        GroupDefinition::builder()
            .r#type(group_type)
            .key(group.key.clone())
            .build()
    })
}

fn parse_time_entry(
    time: &aws_sdk_costexplorer::types::ResultByTime,
    target: &mut CostQueryResult,
) {
    target.estimated |= time.estimated();
    let total = time.total().and_then(metric_amount);
    let mut group_sum = 0.0;
    let mut group_unit: Option<String> = None;
    for group in time.groups() {
        if let Some(metrics) = group.metrics()
            && let Some((amount, unit)) = metric_amount(metrics)
        {
            group_sum += amount;
            group_unit = Some(unit.clone());
            target.groups.push(CostGroup {
                keys: group.keys().to_vec(),
                amount: normalize_usd(amount),
                unit,
            });
        }
    }
    if let Some((amount, unit)) = total {
        target.amount += amount;
        target.unit = unit;
    } else if !time.groups().is_empty() {
        target.amount += group_sum;
        target.unit = group_unit.unwrap_or_else(|| USD.to_string());
    }
}

fn parse_two_month_page(
    output: &GetCostAndUsageOutput,
    current_start: &str,
    prev_start: &str,
) -> (CostQueryResult, CostQueryResult) {
    let mut current = CostQueryResult {
        unit: String::new(),
        pages: 1,
        ..CostQueryResult::default()
    };
    let mut prev = CostQueryResult {
        unit: String::new(),
        pages: 0,
        ..CostQueryResult::default()
    };
    for time in output.results_by_time() {
        let start = time.time_period().map(|p| p.start());
        if !prev_start.is_empty() && start == Some(prev_start) {
            parse_time_entry(time, &mut prev);
        } else if start.is_none() || start == Some(current_start) {
            parse_time_entry(time, &mut current);
        }
    }
    current.amount = normalize_usd(current.amount);
    prev.amount = normalize_usd(prev.amount);
    (current, prev)
}

fn parse_cost_page(output: &GetCostAndUsageOutput) -> CostQueryResult {
    let mut result = CostQueryResult {
        unit: USD.to_string(),
        pages: 1,
        ..CostQueryResult::default()
    };
    for time in output.results_by_time() {
        parse_time_entry(time, &mut result);
    }
    result.amount = normalize_usd(result.amount);
    result
}

fn metric_amount(metrics: &HashMap<String, MetricValue>) -> Option<(f64, String)> {
    let metric = metrics.get(COST_METRIC)?;
    let amount = metric.amount()?.parse::<f64>().ok()?;
    let unit = metric.unit().unwrap_or(USD).to_string();
    Some((amount, unit))
}

fn merge_page(total: &mut CostQueryResult, page: CostQueryResult) {
    total.amount += page.amount;
    total.estimated |= page.estimated;
    total.pages += page.pages;
    if !page.unit.is_empty() {
        total.unit = page.unit;
    }
    total.groups.extend(page.groups);
}

fn cost_bucket(
    id: impl Into<String>,
    label: impl Into<String>,
    used: f64,
    unit: &str,
    limit: Option<f64>,
) -> UsageBucketSnapshot {
    let remaining = limit.map(|limit| (limit - used).max(0.0));
    let status = budget_status(limit, used);
    UsageBucketSnapshot {
        id: id.into(),
        label: label.into(),
        window: Some("month-to-date".to_string()),
        used,
        limit,
        remaining,
        unit: unit.to_string(),
        reset_at: None,
        status,
    }
}

fn budget_status(limit: Option<f64>, used: f64) -> SnapshotStatus {
    match limit {
        Some(limit) if limit > 0.0 && (limit - used).max(0.0) / limit <= 0.05 => {
            SnapshotStatus::Exhausted
        }
        Some(limit) if limit > 0.0 && (limit - used).max(0.0) / limit <= 0.2 => {
            SnapshotStatus::Warning
        }
        _ => SnapshotStatus::Healthy,
    }
}

fn status_message(
    account: &AccountConfig,
    identity: &str,
    estimated: bool,
    pages: usize,
    category_count: usize,
    forecast_note: Option<&str>,
    prev_month_note: Option<&str>,
) -> Option<String> {
    let mut parts = vec![format!("AWS account {identity}")];
    if let Some(profile) = account
        .aws_profile
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        parts.push(format!("profile {profile}"));
    }
    if estimated {
        parts.push("Cost Explorer marks current data as estimated".to_string());
    }
    if let Some(note) = prev_month_note {
        parts.push(note.to_string());
    }
    if let Some(note) = forecast_note {
        parts.push(note.to_string());
    }
    parts.push(format!(
        "made {pages} billable Cost Explorer request{}",
        if pages == 1 { "" } else { "s" }
    ));
    if category_count > 0 {
        parts.push(format!("{category_count} enabled AWS categories"));
    }
    Some(parts.join(" · "))
}

fn aws_permission_message(error: impl std::fmt::Display) -> String {
    let message = error.to_string();
    let lower = message.to_ascii_lowercase();
    if lower.contains("accessdenied") || lower.contains("unauthorized") {
        return "AWS credentials lack required read-only permissions. Grant ce:GetCostAndUsage and sts:GetCallerIdentity (plus optional ce:GetCostForecast for budgeted month-end forecasts).".to_string();
    }
    if lower.contains("expired") || lower.contains("sso") || lower.contains("credential") {
        return "AWS credentials are unavailable or expired. Run `aws sso login` or verify AWS_PROFILE/shared credentials, then refresh Burnrate.".to_string();
    }
    if lower.contains("data unavailable") || lower.contains("bill") {
        return "AWS Cost Explorer data is unavailable yet. Enable Cost Explorer/billing access and allow AWS billing data to refresh.".to_string();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_costexplorer::types::{Group, ResultByTime};

    fn metric(amount: &str) -> MetricValue {
        MetricValue::builder().amount(amount).unit(USD).build()
    }

    fn account() -> AccountConfig {
        AccountConfig {
            id: "aws-main".to_string(),
            provider: ProviderKind::Aws,
            label: "AWS".to_string(),
            enabled: true,
            auto_detected: false,
            credential_path: None,
            endpoint_override: None,
            secret_storage: crate::models::SecretStorageMode::Keyring,
            keyring_account: None,
            plaintext_secret: None,
            email: None,
            config_dir: None,
            aws_profile: Some("work".to_string()),
            aws_region: Some(DEFAULT_REGION.to_string()),
            aws_monthly_budget_usd: None,
            aws_categories: vec![AwsCategoryConfig {
                id: "bedrock".to_string(),
                label: "Bedrock".to_string(),
                enabled: true,
                filter: AwsCostFilter::Dimension {
                    key: "SERVICE".to_string(),
                    values: vec!["Amazon Bedrock".to_string()],
                },
                group_by: None,
            }],
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: crate::models::RefreshPolicy::Inherit,
            monthly_budget_usd: None,
            notifications: Default::default(),
            order_index: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn parses_cost_explorer_totals_groups_estimated_and_pagination() {
        let page = GetCostAndUsageOutput::builder()
            .next_page_token("next")
            .results_by_time(
                ResultByTime::builder()
                    .estimated(true)
                    .total(COST_METRIC, metric("12.34"))
                    .groups(
                        Group::builder()
                            .keys("us-east-1")
                            .metrics(COST_METRIC, metric("2.50"))
                            .build(),
                    )
                    .build(),
            )
            .build();

        let parsed = parse_cost_page(&page);

        assert_eq!(parsed.amount, 12.34);
        assert_eq!(parsed.unit, USD);
        assert!(parsed.estimated);
        assert_eq!(parsed.pages, 1);
        assert_eq!(parsed.groups[0].keys, vec!["us-east-1"]);
        assert_eq!(parsed.groups[0].amount, 2.50);
    }

    #[test]
    fn parses_group_amounts_when_total_is_absent() {
        let page = GetCostAndUsageOutput::builder()
            .results_by_time(
                ResultByTime::builder()
                    .groups(
                        Group::builder()
                            .keys("Amazon Bedrock")
                            .metrics(COST_METRIC, metric("2.50"))
                            .build(),
                    )
                    .groups(
                        Group::builder()
                            .keys("Amazon S3")
                            .metrics(COST_METRIC, metric("1.25"))
                            .build(),
                    )
                    .build(),
            )
            .build();

        let parsed = parse_cost_page(&page);

        assert_eq!(parsed.amount, 3.75);
        assert_eq!(parsed.unit, USD);
        assert_eq!(parsed.groups.len(), 2);
    }

    #[test]
    fn builds_current_month_period() {
        let period = current_month_period().unwrap();
        assert!(period.start().ends_with("-01"));
        assert!(period.end() >= period.start());
    }

    #[test]
    fn all_aws_category_uses_no_filter() {
        let category = AwsCategoryConfig {
            id: "all-aws".to_string(),
            label: "All AWS".to_string(),
            enabled: true,
            filter: AwsCostFilter::Dimension {
                key: "SERVICE".to_string(),
                values: vec![String::new()],
            },
            group_by: None,
        };

        assert!(category_filter_expression(&category).unwrap().is_none());
    }

    #[test]
    fn builds_dimension_filter_and_grouping() {
        let filter = AwsCostFilter::Dimension {
            key: "SERVICE".to_string(),
            values: vec!["Amazon Bedrock".to_string(), "Amazon S3".to_string()],
        };
        let expression = filter_expression(&filter).unwrap();
        let dimensions = expression.dimensions().unwrap();
        assert_eq!(dimensions.key(), Some(&Dimension::Service));
        assert_eq!(dimensions.values().len(), 2);

        let group = group_definition(Some(&AwsGroupBy {
            kind: AwsGroupByKind::Dimension,
            key: "USAGE_TYPE".to_string(),
        }))
        .unwrap();
        assert_eq!(group.r#type(), Some(&GroupDefinitionType::Dimension));
        assert_eq!(group.key(), Some("USAGE_TYPE"));
    }

    #[test]
    fn builds_tag_and_cost_category_filters_and_grouping() {
        let tag = filter_expression(&AwsCostFilter::Tag {
            key: "Team".to_string(),
            values: vec!["AI".to_string()],
        })
        .unwrap();
        let tags = tag.tags().unwrap();
        assert_eq!(tags.key(), Some("Team"));
        assert_eq!(tags.values(), ["AI"]);

        let cost_category = filter_expression(&AwsCostFilter::CostCategory {
            key: "BusinessUnit".to_string(),
            values: vec!["Platform".to_string()],
        })
        .unwrap();
        let cost_categories = cost_category.cost_categories().unwrap();
        assert_eq!(cost_categories.key(), Some("BusinessUnit"));
        assert_eq!(cost_categories.values(), ["Platform"]);

        let tag_group = group_definition(Some(&AwsGroupBy {
            kind: AwsGroupByKind::Tag,
            key: "Team".to_string(),
        }))
        .unwrap();
        assert_eq!(tag_group.r#type(), Some(&GroupDefinitionType::Tag));

        let category_group = group_definition(Some(&AwsGroupBy {
            kind: AwsGroupByKind::CostCategory,
            key: "BusinessUnit".to_string(),
        }))
        .unwrap();
        assert_eq!(
            category_group.r#type(),
            Some(&GroupDefinitionType::CostCategory)
        );
    }

    #[test]
    fn rejects_blank_filter_values() {
        let error = filter_expression(&AwsCostFilter::Tag {
            key: "Team".to_string(),
            values: vec![" ".to_string()],
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("must include at least one value"));
    }

    #[test]
    fn builds_usage_snapshot_from_overall_and_category_costs() {
        let account = AccountConfig {
            aws_monthly_budget_usd: Some(10.0),
            ..account()
        };
        let category = account.aws_categories[0].clone();
        let category_result = CostQueryResult {
            amount: 2.0,
            unit: USD.to_string(),
            estimated: true,
            pages: 2,
            groups: Vec::new(),
        };
        let snapshot = snapshot_from_costs(
            &account,
            "123456789012 (arn)",
            CostQueryResult {
                amount: 9.0,
                unit: USD.to_string(),
                estimated: false,
                pages: 1,
                groups: Vec::new(),
            },
            &[(&category, category_result)],
        );

        assert_eq!(snapshot.account_id, "aws-main");
        assert_eq!(snapshot.provider, ProviderKind::Aws);
        assert_eq!(snapshot.status, SnapshotStatus::Warning);
        assert_eq!(snapshot.usage_buckets.len(), 2);
        assert_eq!(snapshot.quota.unwrap().remaining, Some(1.0));
        assert!(
            snapshot
                .message
                .unwrap()
                .contains("made 3 billable Cost Explorer requests")
        );
    }

    #[test]
    fn merges_cost_pages_and_updates_status_message() {
        let mut total = CostQueryResult {
            amount: 2.0,
            unit: USD.to_string(),
            estimated: false,
            pages: 1,
            groups: Vec::new(),
        };
        merge_page(
            &mut total,
            CostQueryResult {
                amount: 3.0,
                unit: "EUR".to_string(),
                estimated: true,
                pages: 2,
                groups: vec![CostGroup {
                    keys: vec!["Team".to_string()],
                    amount: 3.0,
                    unit: "EUR".to_string(),
                }],
            },
        );

        assert_eq!(total.amount, 5.0);
        assert_eq!(total.unit, "EUR");
        assert!(total.estimated);
        assert_eq!(total.pages, 3);
        assert_eq!(total.groups.len(), 1);

        let message =
            status_message(&account(), "123456789012 (arn)", true, 3, 1, None, None).unwrap();
        assert!(message.contains("profile work"));
        assert!(message.contains("estimated"));
        assert!(message.contains("made 3 billable Cost Explorer requests"));
        assert!(message.contains("1 enabled AWS categories"));
    }

    #[test]
    fn metric_amount_rejects_missing_and_invalid_values() {
        assert!(metric_amount(&HashMap::new()).is_none());
        let mut metrics = HashMap::new();
        metrics.insert(
            COST_METRIC.to_string(),
            MetricValue::builder().amount("not-a-number").build(),
        );
        assert!(metric_amount(&metrics).is_none());
    }

    #[test]
    fn no_limit_cost_bucket_is_healthy_without_remaining() {
        let bucket = cost_bucket("aws-mtd", "AWS", 42.0, USD, None);
        assert_eq!(bucket.status, SnapshotStatus::Healthy);
        assert_eq!(bucket.limit, None);
        assert_eq!(bucket.remaining, None);
    }

    #[test]
    fn budget_limit_maps_warning_and_exhausted_statuses() {
        assert_eq!(budget_status(Some(100.0), 79.0), SnapshotStatus::Healthy);
        assert_eq!(budget_status(Some(100.0), 80.0), SnapshotStatus::Warning);
        assert_eq!(budget_status(Some(100.0), 95.0), SnapshotStatus::Exhausted);
        assert_eq!(budget_status(Some(100.0), 100.0), SnapshotStatus::Exhausted);
    }

    #[test]
    fn enabled_categories_skip_disabled_entries() {
        let mut account = account();
        account.aws_categories.push(AwsCategoryConfig {
            id: "ec2".to_string(),
            label: "EC2".to_string(),
            enabled: false,
            filter: AwsCostFilter::Dimension {
                key: "SERVICE".to_string(),
                values: vec!["Amazon Elastic Compute Cloud - Compute".to_string()],
            },
            group_by: None,
        });

        let categories = enabled_categories(&account);
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].id, "bedrock");
    }

    #[test]
    fn derives_simple_service_categories_from_the_grouped_overall_query() {
        let category = account().aws_categories.remove(0);
        let overall = CostQueryResult {
            amount: 12.0,
            unit: USD.to_string(),
            estimated: true,
            pages: 1,
            groups: vec![
                CostGroup {
                    keys: vec!["Amazon Bedrock".to_string()],
                    amount: 4.5,
                    unit: USD.to_string(),
                },
                CostGroup {
                    keys: vec!["Amazon Simple Storage Service".to_string()],
                    amount: 7.5,
                    unit: USD.to_string(),
                },
            ],
        };

        let derived = derive_service_category(&category, &overall).unwrap();

        assert_eq!(derived.amount, 4.5);
        assert_eq!(derived.pages, 0);
        assert!(derived.estimated);
    }

    #[test]
    fn fetch_errors_record_whether_a_billable_request_was_attempted() {
        let (error, requests) =
            AwsFetchError::before_cost_explorer(anyhow!("STS failed")).into_parts();
        assert_eq!(requests, 0);
        assert_eq!(error.to_string(), "STS failed");

        let (error, requests) =
            AwsFetchError::after_cost_explorer(anyhow!("Cost Explorer failed"), 2).into_parts();
        assert_eq!(requests, 2);
        assert_eq!(error.to_string(), "Cost Explorer failed");
    }

    #[test]
    fn derives_all_aws_but_rejects_blank_or_non_service_dimensions() {
        let overall = CostQueryResult {
            amount: 12.0,
            unit: USD.to_string(),
            estimated: false,
            pages: 2,
            groups: Vec::new(),
        };
        let mut category = account().aws_categories.remove(0);
        category.id = "all-aws".to_string();
        let derived = derive_service_category(&category, &overall).unwrap();
        assert_eq!(derived.amount, 12.0);
        assert_eq!(derived.pages, 0);

        category.id = "custom".to_string();
        category.filter = AwsCostFilter::Dimension {
            key: "REGION".to_string(),
            values: vec!["us-east-1".to_string()],
        };
        assert!(derive_service_category(&category, &overall).is_none());

        category.filter = AwsCostFilter::Dimension {
            key: "SERVICE".to_string(),
            values: vec![" ".to_string()],
        };
        assert!(derive_service_category(&category, &overall).is_none());
    }

    #[test]
    fn non_service_categories_need_an_extra_query_but_service_groupings_do_not() {
        let mut category = account().aws_categories.remove(0);
        category.filter = AwsCostFilter::Tag {
            key: "Team".to_string(),
            values: vec!["Platform".to_string()],
        };
        assert!(derive_service_category(&category, &CostQueryResult::default()).is_none());

        category.filter = AwsCostFilter::Dimension {
            key: "SERVICE".to_string(),
            values: vec!["Amazon Bedrock".to_string()],
        };
        category.group_by = Some(AwsGroupBy {
            kind: AwsGroupByKind::Tag,
            key: "Team".to_string(),
        });
        assert!(derive_service_category(&category, &CostQueryResult::default()).is_some());
    }

    #[test]
    fn permission_and_credential_errors_are_clear() {
        let access_denied = aws_permission_message("AccessDeniedException: denied");
        assert!(access_denied.contains("ce:GetCostAndUsage"));
        assert!(!access_denied.contains("ce:GetDimensionValues"));
        assert!(aws_permission_message("SSO token expired").contains("aws sso login"));
        assert!(
            aws_permission_message("Data unavailable for billing")
                .contains("Cost Explorer data is unavailable")
        );
    }

    #[test]
    fn forecast_period_covers_remaining_month_and_skips_last_day() {
        let mid = NaiveDate::from_ymd_opt(2026, 4, 13).unwrap();
        let period = remaining_month_forecast_period_for(mid).unwrap().unwrap();
        assert_eq!(period.start(), "2026-04-14");
        assert_eq!(period.end(), "2026-05-01");

        let last_apr = NaiveDate::from_ymd_opt(2026, 4, 30).unwrap();
        assert!(
            remaining_month_forecast_period_for(last_apr)
                .unwrap()
                .is_none()
        );

        let dec_mid = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let dec_period = remaining_month_forecast_period_for(dec_mid)
            .unwrap()
            .unwrap();
        assert_eq!(dec_period.start(), "2026-12-21");
        assert_eq!(dec_period.end(), "2027-01-01");

        let dec_last = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        assert!(
            remaining_month_forecast_period_for(dec_last)
                .unwrap()
                .is_none()
        );

        let leap_feb = NaiveDate::from_ymd_opt(2028, 2, 28).unwrap();
        let leap_period = remaining_month_forecast_period_for(leap_feb)
            .unwrap()
            .unwrap();
        assert_eq!(leap_period.start(), "2028-02-29");
        assert_eq!(leap_period.end(), "2028-03-01");
    }

    #[test]
    fn parses_cost_forecast_total_and_mean_value_fallback() {
        let with_total = GetCostForecastOutput::builder()
            .total(metric("1925.50"))
            .build();
        assert_eq!(
            parse_forecast_output(&with_total),
            Some((1925.50, USD.to_string()))
        );

        let by_time = GetCostForecastOutput::builder()
            .forecast_results_by_time(
                aws_sdk_costexplorer::types::ForecastResult::builder()
                    .mean_value("400.25")
                    .build(),
            )
            .forecast_results_by_time(
                aws_sdk_costexplorer::types::ForecastResult::builder()
                    .mean_value("600.75")
                    .build(),
            )
            .build();
        assert_eq!(
            parse_forecast_output(&by_time),
            Some((1001.0, USD.to_string()))
        );

        let empty = GetCostForecastOutput::builder().build();
        assert_eq!(parse_forecast_output(&empty), None);
    }

    #[test]
    fn linear_projection_skips_day_one_and_scales_mid_month() {
        let day1 = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
        assert_eq!(local_linear_month_projection(100.0, day1), None);

        let day15 = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        let proj = local_linear_month_projection(1500.0, day15).unwrap();
        assert!((proj - 3000.0).abs() < 0.01);

        assert_eq!(local_linear_month_projection(-10.0, day15), None);
    }

    #[test]
    fn estimate_requests_adds_forecast_only_when_budget_is_configured() {
        let mut acc = account();
        acc.aws_monthly_budget_usd = None;
        assert_eq!(estimate_requests(&acc), 1);

        acc.aws_monthly_budget_usd = Some(3000.0);
        assert_eq!(estimate_requests(&acc), 2);

        // Non-SERVICE tag category still adds +1 on top of overall + forecast
        acc.aws_categories.push(AwsCategoryConfig {
            id: "team".to_string(),
            label: "Team".to_string(),
            enabled: true,
            filter: AwsCostFilter::Tag {
                key: "Team".to_string(),
                values: vec!["AI".to_string()],
            },
            group_by: None,
        });
        assert_eq!(estimate_requests(&acc), 3);
    }

    #[test]
    fn snapshot_includes_projected_bucket_and_escalates_only_at_or_above_budget() {
        let today = NaiveDate::from_ymd_opt(2026, 4, 13).unwrap();
        let acc = AccountConfig {
            aws_monthly_budget_usd: Some(3000.0),
            ..account()
        };
        let overall = CostQueryResult {
            amount: 1100.0,
            unit: USD.to_string(),
            estimated: true,
            pages: 1,
            groups: Vec::new(),
        };

        // Under budget ($2,600 / $3,000) -> Healthy
        let under = snapshot_from_costs_at(
            &acc,
            "123456789012 (arn)",
            overall.clone(),
            ForecastResolution {
                forecast: Some(AwsForecast {
                    projected_total: 2600.0,
                    unit: USD.to_string(),
                    from_aws_api: true,
                }),
                billable_requests: 1,
                fallback_note: None,
            },
            &[],
            today,
        );
        assert_eq!(under.status, SnapshotStatus::Healthy);
        assert_eq!(under.usage_buckets.len(), 2);
        assert_eq!(under.usage_buckets[0].id, "aws-mtd");
        assert_eq!(under.usage_buckets[1].id, "aws-projected");
        assert_eq!(under.usage_buckets[1].label, "Projected month");
        assert_eq!(under.usage_buckets[1].status, SnapshotStatus::Healthy);
        assert_eq!(
            under.usage_buckets[1].reset_at,
            first_of_next_month_utc(today)
        );
        assert!(
            under
                .message
                .as_deref()
                .unwrap()
                .contains("made 2 billable Cost Explorer requests")
        );

        // Over budget ($3,250 / $3,000) with failed AWS forecast -> Warning & still counts 2 requests!
        let over = snapshot_from_costs_at(
            &acc,
            "123456789012 (arn)",
            overall.clone(),
            ForecastResolution {
                forecast: Some(AwsForecast {
                    projected_total: 3250.0,
                    unit: USD.to_string(),
                    from_aws_api: false,
                }),
                billable_requests: 1,
                fallback_note: Some("AWS forecast unavailable — using linear estimate"),
            },
            &[],
            today,
        );
        assert_eq!(over.status, SnapshotStatus::Warning);
        assert_eq!(over.usage_buckets[0].status, SnapshotStatus::Healthy);
        assert_eq!(over.usage_buckets[1].status, SnapshotStatus::Warning);
        assert_eq!(over.usage_buckets[1].label, "Projected month (est.)");
        assert_eq!(over.usage_buckets[1].remaining, Some(0.0));
        assert!(
            over.message
                .as_deref()
                .unwrap()
                .contains("made 2 billable Cost Explorer requests")
        );
        assert!(
            over.message
                .as_deref()
                .unwrap()
                .contains("AWS forecast unavailable")
        );

        // Failed Day-1 forecast (forecast == None) still counts the attempted request.
        let day1_failed = snapshot_from_costs_at(
            &acc,
            "123456789012 (arn)",
            overall,
            ForecastResolution {
                forecast: None,
                billable_requests: 1,
                fallback_note: Some("AWS forecast unavailable — using linear estimate"),
            },
            &[],
            NaiveDate::from_ymd_opt(2026, 4, 1).unwrap(),
        );
        assert_eq!(day1_failed.usage_buckets.len(), 1);
        assert!(
            day1_failed
                .message
                .as_deref()
                .unwrap()
                .contains("made 2 billable Cost Explorer requests")
        );
        assert!(
            synthesize_projected_bucket(
                f64::NAN,
                USD,
                Some(3000.0),
                NaiveDate::from_ymd_opt(2026, 4, 30).unwrap()
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn cost_explorer_disables_automatic_retries_on_503_for_actuals_and_forecasts() {
        use std::sync::atomic::{AtomicU32, Ordering};

        use aws_sdk_costexplorer::config::{Credentials, SharedCredentialsProvider};
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503).set_body_string("Service Unavailable"))
            .mount(&server)
            .await;

        // Shared config explicitly carries the SDK default 3-attempt retry policy (which STS
        // and credential providers keep); `cost_explorer_client` must override it to 1 attempt.
        let shared_config = aws_types::SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(DEFAULT_REGION))
            .credentials_provider(SharedCredentialsProvider::new(Credentials::for_tests()))
            .endpoint_url(server.uri())
            .retry_config(RetryConfig::standard().with_max_attempts(3))
            .build();
        assert_eq!(shared_config.retry_config().unwrap().max_attempts(), 3);

        let client = cost_explorer_client(&shared_config);
        assert_eq!(client.config().retry_config().unwrap().max_attempts(), 1);

        let reservations = AtomicU32::new(0);
        let mut reserve_page = || -> Result<bool> {
            reservations.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        };
        let mut requests_made = 0u32;
        let mut cap_truncated = false;
        let today = NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();

        // 1. `GetCostAndUsage` (actuals): 1 reservation -> strictly 1 HTTP attempt on 503.
        let actual_period = current_month_period_for(today).unwrap();
        let actual_err = query_cost(
            &client,
            actual_period,
            None,
            None,
            &mut requests_made,
            &mut reserve_page,
            &mut cap_truncated,
        )
        .await;
        assert!(actual_err.is_err());
        assert!(!cap_truncated);
        assert_eq!(reservations.load(Ordering::Relaxed), 1);
        assert_eq!(requests_made, 1);
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "GetCostAndUsage must not retry on 503 beyond its single reserved slot"
        );

        // 2. `GetCostForecast` (forecasts): 1 reservation -> strictly 1 HTTP attempt on 503.
        let forecast_period = remaining_month_forecast_period_for(today).unwrap().unwrap();
        let outcome = query_remaining_month_forecast(
            &client,
            forecast_period,
            &mut requests_made,
            &mut reserve_page,
        )
        .await;
        assert!(matches!(outcome, ForecastQueryOutcome::ApiUnavailable));
        assert_eq!(reservations.load(Ordering::Relaxed), 2);
        assert_eq!(requests_made, 2);
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            2,
            "GetCostForecast must not retry on 503 beyond its single reserved slot"
        );
    }

    #[test]
    fn parses_two_month_breakdown_and_surfaces_service_drivers_including_day1_fallback() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let page = GetCostAndUsageOutput::builder()
            .results_by_time(
                ResultByTime::builder()
                    .time_period(
                        DateInterval::builder()
                            .start("2026-12-01")
                            .end("2027-01-01")
                            .build()
                            .unwrap(),
                    )
                    .estimated(false)
                    .groups(
                        Group::builder()
                            .keys("Amazon Simple Storage Service")
                            .keys("USW1-DataTransfer-Out-Bytes")
                            .metrics(COST_METRIC, metric("128.40"))
                            .build(),
                    )
                    .groups(
                        Group::builder()
                            .keys("Amazon Simple Storage Service")
                            .keys("USW1-TimedStorage-ByteHrs")
                            .metrics(COST_METRIC, metric("14.10"))
                            .build(),
                    )
                    .groups(
                        Group::builder()
                            .keys("EC2 - Other")
                            .keys("USW1-NatGateway-Bytes")
                            .metrics(COST_METRIC, metric("27.92"))
                            .build(),
                    )
                    .build(),
            )
            .results_by_time(
                ResultByTime::builder()
                    .time_period(
                        DateInterval::builder()
                            .start("2027-01-01")
                            .end("2027-01-02")
                            .build()
                            .unwrap(),
                    )
                    .estimated(true)
                    .build(),
            )
            .build();

        let (current, prev) = parse_two_month_page(&page, "2027-01-01", "2026-12-01");
        assert_eq!(current.amount, 0.0);
        assert_eq!(current.pages, 1);
        assert!((prev.amount - 170.42).abs() < 1e-6);
        assert_eq!(prev.pages, 0);

        let mut acc = account();
        acc.aws_monthly_budget_usd = Some(150.0);
        let default_cats = [
            AwsCategoryConfig {
                id: "all-aws".into(),
                label: "All AWS".into(),
                enabled: true,
                filter: AwsCostFilter::Dimension {
                    key: "SERVICE".into(),
                    values: vec![String::new()],
                },
                group_by: None,
            },
            AwsCategoryConfig {
                id: "bedrock".into(),
                label: "Bedrock".into(),
                enabled: true,
                filter: AwsCostFilter::Dimension {
                    key: "SERVICE".into(),
                    values: vec!["Amazon Bedrock".into()],
                },
                group_by: None,
            },
        ];
        let cat_results: Vec<(&AwsCategoryConfig, CostQueryResult)> = default_cats
            .iter()
            .map(|c| (c, derive_service_category(c, &current).unwrap()))
            .collect();

        // Day 1: MTD is $0.00, forecast is $172.60 -> shows Dec breakdown & omits $0.00 default buckets!
        let day1 = snapshot_from_costs_with_prev(
            &acc,
            "042506291754 (arn)",
            current,
            prev.clone(),
            ForecastResolution {
                forecast: Some(AwsForecast {
                    projected_total: 172.60,
                    unit: USD.to_string(),
                    from_aws_api: true,
                }),
                billable_requests: 1,
                fallback_note: None,
            },
            &cat_results,
            today,
        );
        let ids: Vec<&str> = day1.usage_buckets.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "aws-mtd",
                "aws-projected",
                "aws-prev-month",
                "aws-prev-service-amazon-simple-storage-service",
                "aws-prev-service-ec2-other",
            ]
        );
        assert_eq!(day1.usage_buckets[2].label, "December (UTC billing)");
        assert!((day1.usage_buckets[2].used - 170.42).abs() < 1e-6);
        assert_eq!(day1.usage_buckets[3].label, "S3");
        assert!((day1.usage_buckets[3].used - 142.50).abs() < 1e-6);
        let s3_window = day1.usage_buckets[3].window.as_deref().unwrap();
        assert!(
            s3_window.contains("Internet egress $128.40") && s3_window.contains("84% · Dec"),
            "got: {s3_window}"
        );
        assert!(
            day1.usage_buckets[4]
                .window
                .as_deref()
                .unwrap()
                .contains("NAT Gateway $27.92")
        );
        assert!(
            day1.message
                .as_deref()
                .unwrap()
                .contains("Jan billing not posted yet")
        );

        // Day 1 with tiny $0.02 Cost Explorer charge still keeps the December fallback alongside MTD!
        let tiny_jan = CostQueryResult {
            amount: 0.02,
            unit: USD.to_string(),
            estimated: true,
            pages: 1,
            groups: vec![CostGroup {
                keys: vec!["AWS Cost Explorer".to_string(), "APIRequest".to_string()],
                amount: 0.02,
                unit: USD.to_string(),
            }],
        };
        let day1_tiny = snapshot_from_costs_with_prev(
            &acc,
            "042506291754 (arn)",
            tiny_jan,
            prev.clone(),
            ForecastResolution {
                forecast: Some(AwsForecast {
                    projected_total: 172.60,
                    unit: USD.to_string(),
                    from_aws_api: true,
                }),
                billable_requests: 1,
                fallback_note: None,
            },
            &[],
            today,
        );
        assert!(
            day1_tiny
                .usage_buckets
                .iter()
                .any(|b| b.id == "aws-service-aws-cost-explorer")
        );
        assert!(
            day1_tiny
                .usage_buckets
                .iter()
                .any(|b| b.id == "aws-prev-month")
        );
        assert!(
            day1_tiny
                .message
                .as_deref()
                .unwrap()
                .contains("Early Jan — showing December breakdown")
        );

        // Mid-month (day 15) with $0.00 MTD does NOT falsely show "not posted yet" or Dec fallback.
        let mid_zero = snapshot_from_costs_with_prev(
            &acc,
            "042506291754 (arn)",
            CostQueryResult {
                unit: USD.to_string(),
                pages: 1,
                ..Default::default()
            },
            prev.clone(),
            ForecastResolution::default(),
            &[],
            NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
        );
        assert!(
            mid_zero
                .usage_buckets
                .iter()
                .all(|b| b.id != "aws-prev-month")
        );
        assert!(
            !mid_zero
                .message
                .as_deref()
                .unwrap()
                .contains("not posted yet")
        );

        // Normal mid-month (MTD has spend): emits current MTD service breakdown directly!
        let mid_month = snapshot_from_costs_with_prev(
            &acc,
            "042506291754 (arn)",
            prev,
            CostQueryResult::default(),
            ForecastResolution::default(),
            &cat_results,
            NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
        );
        let mid_ids: Vec<&str> = mid_month
            .usage_buckets
            .iter()
            .map(|b| b.id.as_str())
            .collect();
        assert_eq!(
            mid_ids,
            vec![
                "aws-mtd",
                "aws-service-amazon-simple-storage-service",
                "aws-service-ec2-other",
            ]
        );
        assert!(
            mid_month.usage_buckets[1]
                .window
                .as_deref()
                .unwrap()
                .contains("Internet egress $128.40")
        );
    }

    #[test]
    fn classifies_egress_vs_inter_az_vs_inter_region_bedrock_and_unclassified_usage() {
        assert_eq!(
            classify_usage_type("USW1-DataTransfer-Out-Bytes"),
            "Internet egress"
        );
        assert_eq!(
            classify_usage_type("USW1-CloudFront-Out-Bytes"),
            "Internet egress"
        );
        assert_eq!(
            classify_usage_type("USW1-DataTransfer-Regional-Bytes"),
            "Inter-AZ transfer"
        );
        assert_eq!(
            classify_usage_type("USW1-AWS-Out-Bytes"),
            "Inter-region transfer"
        );
        assert_eq!(classify_usage_type("USE1-NatGateway-Bytes"), "NAT Gateway");
        assert_eq!(
            classify_usage_type("USE1-Bedrock-input-tokens"),
            "Inference / Tokens"
        );
        assert_eq!(
            classify_usage_type("USE1-InputTokenCount"),
            "Inference / Tokens"
        );
        assert_eq!(
            classify_usage_type("USE1-CustomExoticMetric"),
            "Logging / Metrics"
        );
        assert_eq!(
            classify_usage_type("USE1-CompletelyUnknownSKU"),
            "Other usage"
        );
    }

    #[test]
    fn more_than_eight_services_preserves_ninth_default_category_and_separates_credits() {
        let mut groups = Vec::new();
        for i in 1..=8 {
            groups.push(CostGroup {
                keys: vec![format!("Service {i}"), "USE1-BoxUsage".into()],
                amount: 100.0 - f64::from(i),
                unit: USD.to_string(),
            });
        }
        // 9th service is Amazon Bedrock ($50) AND a -$50 credit exists: neither must vanish!
        groups.push(CostGroup {
            keys: vec!["Amazon Bedrock".into(), "USE1-InputTokenCount".into()],
            amount: 50.0,
            unit: USD.to_string(),
        });
        groups.push(CostGroup {
            keys: vec!["AWS Credits".into(), "Credit".into()],
            amount: -50.0,
            unit: USD.to_string(),
        });
        let overall = CostQueryResult {
            amount: groups.iter().map(|g| g.amount).sum(),
            unit: USD.to_string(),
            estimated: false,
            pages: 1,
            groups,
        };
        let acc = account();
        let bedrock = acc.aws_categories[0].clone();
        let cat_res = derive_service_category(&bedrock, &overall).unwrap();
        let snap = snapshot_from_costs(&acc, "123456789012 (arn)", overall, &[(&bedrock, cat_res)]);

        // Top 8 services + Other AWS (1) + Credits row + explicitly configured 9th-ranked Bedrock!
        assert!(
            snap.usage_buckets
                .iter()
                .any(|b| b.id == "aws-service-other-aws-services" && (b.used - 50.0).abs() < 1e-6)
        );
        assert!(
            snap.usage_buckets
                .iter()
                .any(|b| b.id == "aws-service-credits-and-refunds" && (b.used + 50.0).abs() < 1e-6)
        );
        assert!(
            snap.usage_buckets
                .iter()
                .any(|b| b.id == "aws-category-bedrock" && (b.used - 50.0).abs() < 1e-6),
            "9th-ranked enabled Bedrock category must not be suppressed"
        );
    }

    #[tokio::test]
    async fn multi_page_breakdown_accumulates_and_errors_if_cap_hits_mid_pagination() {
        use aws_sdk_costexplorer::config::{Credentials, SharedCredentialsProvider};
        use std::sync::atomic::{AtomicU32, Ordering};
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

        let server = MockServer::start().await;
        let page1 = r#"{
            "NextPageToken": "tok-2",
            "ResultsByTime": [{
                "TimePeriod": {"Start": "2026-12-01", "End": "2027-01-01"},
                "Estimated": true,
                "Groups": [{"Keys": ["Amazon S3", "USW1-DataTransfer-Out-Bytes"],
                            "Metrics": {"UnblendedCost": {"Amount": "90.00", "Unit": "EUR"}}}]
            }]
        }"#;
        let page2 = r#"{
            "ResultsByTime": [{
                "TimePeriod": {"Start": "2027-01-01", "End": "2027-01-02"},
                "Estimated": true,
                "Groups": [{"Keys": ["Amazon S3", "USW1-DataTransfer-Out-Bytes"],
                            "Metrics": {"UnblendedCost": {"Amount": "12.50", "Unit": "EUR"}}}]
            }]
        }"#;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(page1))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(page2))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let shared = aws_types::SdkConfig::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(DEFAULT_REGION))
            .credentials_provider(SharedCredentialsProvider::new(Credentials::for_tests()))
            .endpoint_url(server.uri())
            .build();
        let client = cost_explorer_client(&shared);
        let today = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let period = two_month_period_for(today).unwrap();

        let mut reqs = 0;
        let mut trunc = false;
        let mut allow_all = || Ok(true);
        let (cur, prev) = query_account_service_breakdown(
            &client,
            period.clone(),
            today,
            true,
            &mut reqs,
            &mut allow_all,
            &mut trunc,
        )
        .await
        .unwrap();
        assert_eq!(reqs, 2);
        assert!(!trunc);
        assert!((cur.amount - 12.50).abs() < 1e-6);
        assert_eq!(cur.unit, "EUR");
        assert!((prev.amount - 90.00).abs() < 1e-6);
        assert_eq!(prev.unit, "EUR");

        // Now verify cap hit after page 1 returns Err (never false $0.00 current month).
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(page1))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let remaining = AtomicU32::new(1);
        let mut allow_one = || {
            let prev_val =
                remaining.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
            Ok(prev_val.is_ok())
        };
        let mut reqs2 = 0;
        let mut trunc2 = false;
        let err = query_account_service_breakdown(
            &client,
            period,
            today,
            true,
            &mut reqs2,
            &mut allow_one,
            &mut trunc2,
        )
        .await;
        assert!(err.is_err());
        assert!(trunc2);
        assert_eq!(reqs2, 1);
    }
}
