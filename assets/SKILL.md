---
name: burnrate
description: Inspect and manage live AI coding harness quotas, reset windows, API credit balances, AWS Cost Explorer spend, budgets, alerts, and local usage insights, and the optional mobile web view via the Burnrate CLI. Use when asked about remaining Claude Code/Codex/Antigravity/Copilot quotas, API or cloud spend, budget alerts, or Burnrate accounts and settings.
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

### Inspect Quotas, Spend, Profiles & Alerts
```bash
burnrate status --json                  # Scheduled status (uses cache for billable AWS)
burnrate status --cached --json         # Instant cached snapshot (zero network calls)
burnrate status --provider claude-code --json
burnrate alerts --json                  # Active Warning, Critical, Stale, or Error accounts
burnrate alerts test --json             # Send a live desktop test notification
burnrate accounts list --json           # Configured accounts (secrets are never exposed)
burnrate accounts get <id-or-label> --json
burnrate insights --json                # Cross-harness local usage report (21 harnesses)
burnrate aws-budget --json              # Monthly AWS Cost Explorer API request count & cap
burnrate aws-profiles --json            # Local AWS CLI profiles (~/.aws/config & credentials)
burnrate settings get --json            # Current app settings & thresholds
burnrate update check --json            # Check GitHub Releases & self-update capability
```

### Self-Update Burnrate & Skill
```bash
burnrate update check --json            # Check for a newer signed Burnrate release
burnrate update install --json          # Download, verify SHA-256 + signature, swap, and relaunch
# After updating, refresh the installed SKILL.md to the new version:
burnrate skill install --json
```

### Mobile Web View (Embedded or Standalone)
A small, phone-friendly page that shows the same quotas and spend. It is **off by default** and has **no login**.
```bash
# Embedded in the running desktop app (live-synced over IPC; no app restart)
burnrate settings set --web-server on --web-bind 127.0.0.1 --web-port 8765 --json   # this device only
burnrate settings set --web-server on --web-bind 0.0.0.0 --web-port 8765 --json     # all interfaces, e.g. Tailscale
burnrate settings set --web-server on --web-allow-refresh off --json                # read-only (no Refresh button)
burnrate settings set --web-server off --json                                       # stop the embedded server
burnrate settings get --json                                                        # shows webServerEnabled, webServerBind, webServerPort

# Standalone, without the desktop app (Ctrl+C or kill the process to stop it)
burnrate serve --bind 127.0.0.1 --port 8765
burnrate serve --bind 0.0.0.0 --port 8765 --no-refresh
```

### Refresh Usage
```bash
burnrate refresh --json                 # Refresh all free providers (NEVER polls billable AWS)
burnrate refresh <id-or-label> --json   # Refresh one non-billable account
# ONLY run with --force-billable when the user explicitly asks for a live AWS fetch (~$0.01/page):
burnrate refresh <aws-id> --force-billable --json
```

### Manage Accounts, Ordering, Alerts & Settings
```bash
burnrate accounts detect --json
burnrate accounts enable <id-or-label> --json
burnrate accounts disable <id-or-label> --json

# Add accounts (API keys / long-lived Claude setup-tokens via --secret-env or --secret-stdin)
burnrate accounts add claude-code --label "Claude Work" --secret-env CLAUDE_CODE_OAUTH_TOKEN_WORK --json
burnrate accounts add openrouter --label "OpenRouter" --secret-env OPENROUTER_API_KEY --json
burnrate accounts add aws \
  --label "AWS Work" \
  --aws-profile work \
  --budget 250 \
  --refresh daily \
  --copy-aws-categories-from "AWS" \
  --json
# Or add AWS SERVICE categories directly (zero extra Cost Explorer calls):
#   --aws-category "All AWS=*" --aws-category "Bedrock=Amazon Bedrock" --aws-category "S3=Amazon Simple Storage Service"

# Update labels, budgets, schedules, AWS categories, and per-quota alert rules
burnrate accounts update <id-or-label> \
  --label "New Label" \
  --budget 250 \
  --refresh daily \
  --notify on \
  --notify-threshold 80 \
  --notify-errors on \
  --bucket-rule session-5h:85 \
  --bucket-rule weekly:75 \
  --json
# Silence or clear a specific quota window rule (AWS supports `aws-mtd` and `aws-projected`, defaulting to 100% of budget):
#   --bucket-rule session-5h:off   |   --bucket-rule aws-projected:100   |   --clear-bucket-rule session-5h

# Reorder accounts in the Dashboard & Quick HUD (accepts IDs, labels, or unambiguous provider slugs)
burnrate accounts reorder "Antigravity" "Claude Code" "AWS" --json

burnrate accounts remove <id-or-label> --json

# Update global settings, thresholds, notifications, appearance, updates & autostart
burnrate settings set \
  --default-refresh 5m \
  --aws-cap 60 \
  --aws-default-policy daily \
  --warning-threshold 20 \
  --critical-threshold 5 \
  --notifications on \
  --notify-threshold 80 \
  --notify-errors on \
  --theme system \
  --menubar status-badge \
  --open-at-login on \
  --json
```

Supported providers: `claude-code`, `codex`, `antigravity`, `copilot`, `nous`, `openrouter`, `runpod`, `deepseek`, `anthropic-api`, `openai-api`, `aws`, `gemini-cli`, `pi`, `omp`, `opencode`, `cline`, `roo-code`, `openclaw`.

Supported refresh policies: `inherit`, `manual`, `daily`, `weekly`, or durations like `5m`, `30m`, `1h`, `12h`, `7d` (minimum `5m` for AWS).

Common `--bucket-rule` keys (shorthands `5h`/`7d` also accepted): `claude-code`: `session-5h`, `weekly`; `codex`: `codex-primary`, `codex-secondary`; `antigravity`: `gemini-5h`, `gemini-weekly`, `3p-weekly`; `copilot`: `copilot-premium-mtd`; `aws`: `aws-mtd`, `aws-projected`; `openrouter`: `credits`; APIs: `anthropic-mtd`, `openai-mtd`; local harnesses: `local-mtd`.

## Safety Rules

1. **AWS Cost Safety:** Never pass `--force-billable` unless the user explicitly asks to make a live billable AWS Cost Explorer API call (`$0.01`/page). Prefer `burnrate status --cached --json` or `burnrate status --json` first.
2. **Secret Hygiene:** Never pass raw API keys or OAuth tokens on the command line. Use `--secret-env VAR_NAME` (or `--secret-stdin` in a secure shell pipe). Interactive OAuth logins (`claude-code`, `codex`, `antigravity`) should be completed by the user in Burnrate's UI.
3. **Destructive Actions:** Confirm with the user before running `burnrate accounts remove <id>`.
4. **Deep Transcript Search:** For searching past coding-agent transcripts, PR links, or session logs, prefer the `scriber` CLI/skill directly; use Burnrate for live quotas, balances, budgets, and alerts.
5. **Mobile Web View:** It has no login. Default to `--web-bind 127.0.0.1`, and confirm with the user before binding `0.0.0.0` (for example on Tailscale). Stop the server (`--web-server off`, or end the `burnrate serve` process) when the user is done. The MCP server cannot enable or reconfigure it; use the CLI.
