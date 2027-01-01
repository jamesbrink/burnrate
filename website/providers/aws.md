# AWS

Burnrate tracks AWS **month-to-date spend** from Cost Explorer, with an
optional monthly budget and configurable per-service buckets.

## Setup

Add AWS from **Accounts → + Add Account → AWS Cost Explorer**. Burnrate uses the
official AWS SDK default credential chain and auto-discovers named profiles from `~/.aws/config` and `~/.aws/credentials`:

- Leave the profile blank to use `AWS_PROFILE` / `default`.
- Or enter a shared config/credentials/SSO profile name.

No static AWS access keys are stored in Burnrate. Cost Explorer is a global
billing API; the SDK region defaults to `us-east-1` when none is
configured.

## What it shows

The primary bucket is current month-to-date `UnblendedCost` from Cost Explorer
`GetCostAndUsage`. Configure an optional **monthly budget** to add an AWS
month-end forecast (`GetCostForecast`) and remaining/warning/exhausted status.

Burnrate groups its account-wide query by `[SERVICE, USAGE_TYPE]` and
automatically surfaces the **top AWS services driving spend** along with their
primary usage drivers (such as **Internet egress**, **Inter-AZ transfer**,
**Inter-region transfer**, **NAT Gateway**, **Storage**, **Compute**,
**Database**, **Inference / Tokens**, and **API Requests**). On UTC days 1–3
before current-month billing posts (or while MTD is still a small fraction of
prior spend), Burnrate includes the previous UTC month in the same single
request so you can immediately see what is driving the month-end forecast.

**Category buckets** are user-editable Cost Explorer filters. Presets
include:

- Bedrock — `SERVICE = Amazon Bedrock`
- EC2 compute — `SERVICE = Amazon Elastic Compute Cloud - Compute`
- S3 — `SERVICE = Amazon Simple Storage Service`

plus custom dimension / tag / cost-category filters with optional group-by.

Simple `SERVICE` categories are derived locally from the account-wide response
with zero extra API calls (redundant `$0.00` default service buckets are hidden
whenever live service breakdown rows are shown). Each enabled tag or
cost-category filter needs an additional `GetCostAndUsage` query. Pagination
adds another billable API request per page (enforced against the monthly cap
before every page), and Burnrate reports the actual request count in the AWS
snapshot message.

## Required permissions

```json
{
  "Version": "2012-10-17",
  "Statement": [
    {
      "Effect": "Allow",
      "Action": ["ce:GetCostAndUsage", "sts:GetCallerIdentity"],
      "Resource": "*"
    }
  ]
}
```

Optional future features may require additional permissions only when
enabled: service discovery/autocomplete (`ce:GetDimensionValues`), Budgets
(`budgets:DescribeBudget`, `budgets:DescribeBudgets`), Free Tier
(`freetier:GetFreeTierUsage`), and Bedrock operational CloudWatch metrics
(`cloudwatch:GetMetricData`, `cloudwatch:ListMetrics`).

## Cost safety & caveats

- AWS charges **$0.01 per paginated Cost Explorer API request** (`GetCostAndUsage`).
- Burnrate defaults AWS accounts to **Daily (24h)** (`~$0.30/mo` at 1 req/fetch) and persists cached snapshots in SQLite across restarts. You can switch to **Manual Only** (`$0.00/mo` automatically) or any custom interval (`30m`..`7d`) in **Edit Account** or **Settings**, and global **Refresh** never double-polls AWS accounts.
- The **Edit Account** and **Settings** schedule pickers calculate the live estimated monthly API cost before you save, and Burnrate enforces a **hard monthly Cost Explorer request cap** (default `60 req/mo` = `$0.60`, configurable in Settings) before every individual paginated API page.
- See [AWS Cost Explorer pricing](https://aws.amazon.com/aws-cost-management/aws-cost-explorer/pricing/).
- Cost Explorer data is **not real time** — current-month data can be
  delayed, and AWS may mark fresh results as estimated. Burnrate surfaces
  estimated results and pagination in the account message.
- `UsageQuantity` is intentionally not used for the primary bucket because
  units aren't meaningful across mixed AWS services.
