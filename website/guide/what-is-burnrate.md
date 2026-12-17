# What is Burnrate?

Burnrate puts AI quotas, reset times, API credits and cloud spend in your macOS menu bar or Linux system tray. It runs as a native Rust app and supports [18 providers](/#providers).

<AppScreen name="overview" alt="Design preview of the dashboard with sample account limits and reset times." />

The [design preview](/#product-tour) uses sample data. The current release has a different dashboard layout.

## Check your limits

Click the flame to see which accounts are approaching a limit. Open the dashboard to inspect an account, set alerts or add another login. Burnrate stores manual credentials in the OS keyring by default.

[Local insights](/guide/local-insights) show how your projects and models use tokens. Use the provider's quota and billing data to see what remains on your plan.

## Control refreshes

Most providers refresh every five minutes by default. [AWS Cost Explorer](/providers/aws) uses a separate daily schedule and a monthly request cap. Global refresh skips billable AWS requests.

## Get started

[Install Burnrate](/guide/installation), [connect your accounts](/guide/getting-started) or [use the CLI and MCP server](/guide/agent-integration).
