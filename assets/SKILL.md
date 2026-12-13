---
name: burnrate
description: Inspect and manage live AI coding harness quotas, reset windows, API credit balances, AWS Cost Explorer spend, budgets, alerts, and local usage insights via the Burnrate CLI. Use when asked about remaining Claude Code/Codex/Antigravity/Copilot quotas, API or cloud spend, budget alerts, or Burnrate accounts and settings.
license: MIT
compatibility: Requires the burnrate CLI on PATH (or /Applications/Burnrate.app/Contents/MacOS/burnrate on macOS).
metadata:
  version: "{{VERSION}}"
  managed-by: burnrate
---

# Burnrate

Burnrate is a native desktop and CLI usage monitor for AI coding harnesses, direct APIs, cloud billing (AWS Cost Explorer), and `scriber`-powered local usage insights.

When the Burnrate desktop/menu-bar app is running, CLI commands automatically connect to it over a local Unix socket (`<config_dir>/burnrate.sock`) so reads are instant and edits immediately update the Dashboard, HUD, and menu bar. When the app is not running, commands fall back directly to SQLite.

If `burnrate` is not on `PATH` on macOS, invoke `/Applications/Burnrate.app/Contents/MacOS/burnrate` (or run `burnrate cli-link install` to symlink `~/.local/bin/burnrate`).

## Core Commands (Prefer `--json` for structured parsing)

### Inspect Quotas, Spend & Alerts
```bash
burnrate status --json                  # Scheduled status (uses cache for billable AWS)
burnrate status --cached --json         # Instant cached snapshot (zero network calls)
burnrate status --provider claude-code --json
burnrate alerts --json                  # Active Warning, Critical, Stale, or Error accounts
burnrate accounts list --json           # Configured accounts (secrets are never exposed)
burnrate accounts get <id-or-label> --json
burnrate insights --json                # Cross-harness local usage report (21 harnesses)
burnrate aws-budget --json              # Monthly AWS Cost Explorer API request count & cap
burnrate settings get --json            # Current app settings & thresholds
```

### Refresh Usage
```bash
burnrate refresh --json                 # Refresh all free providers (NEVER polls billable AWS)
burnrate refresh <id-or-label> --json   # Refresh one non-billable account
# ONLY run with --force-billable when the user explicitly asks for a live AWS fetch (~$0.01/page):
burnrate refresh <aws-id> --force-billable --json
```

### Manage Accounts & Settings
```bash
burnrate accounts detect --json
burnrate accounts enable <id-or-label> --json
burnrate accounts disable <id-or-label> --json
burnrate accounts update <id-or-label> \
  --label "New Label" \
  --budget 250 \
  --refresh daily \
  --notify-threshold 80 \
  --json
burnrate accounts add <provider> --label "OpenRouter" --secret-env OPENROUTER_API_KEY --json
burnrate accounts remove <id-or-label> --json
burnrate settings set \
  --default-refresh 5m \
  --aws-cap 60 \
  --aws-default-policy daily \
  --notifications on \
  --notify-threshold 80 \
  --json
```

Supported providers: `claude-code`, `codex`, `antigravity`, `copilot`, `nous`, `openrouter`, `runpod`, `deepseek`, `anthropic-api`, `openai-api`, `aws`, `gemini-cli`, `pi`, `omp`, `opencode`, `cline`, `roo-code`, `openclaw`.

Supported refresh policies: `inherit`, `manual`, `daily`, `weekly`, or durations like `5m`, `30m`, `1h`, `12h`, `7d` (minimum `5m` for AWS).

## Safety Rules

1. **AWS Cost Safety:** Never pass `--force-billable` unless the user explicitly asks to make a live billable AWS Cost Explorer API call (`$0.01`/page). Prefer `burnrate status --cached --json` or `burnrate status --json` first.
2. **Secret Hygiene:** Never pass raw API keys or OAuth tokens on the command line. Use `--secret-env VAR_NAME` (or `--secret-stdin` in a secure shell pipe). Interactive OAuth logins (`claude-code`, `codex`, `antigravity`) should be completed by the user in Burnrate's UI.
3. **Destructive Actions:** Confirm with the user before running `burnrate accounts remove <id>`.
4. **Deep Transcript Search:** For searching past coding-agent transcripts, PR links, or session logs, prefer the `scriber` CLI/skill directly; use Burnrate for live quotas, balances, budgets, and alerts.
