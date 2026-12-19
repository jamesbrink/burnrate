# Agent Integration & CLI

Burnrate includes an optional, opt-in interface for AI coding agents and terminal workflows built on a single shared backend:

- **Standard Agent Skill (`SKILL.md`)** — follows the open [`agentskills.io`](https://agentskills.io) specification so one canonical skill works across **Claude Code**, **OpenAI Codex**, **Gemini CLI**, **Google Antigravity**, **Cursor**, **OpenCode**, **Pi**, **OMP**, and **GitHub Copilot**.
- **JSON-first CLI (`burnrate ...`)** — inspect quotas, balances, spend, alerts, and local insights, or manage accounts and settings from any shell or agent.
- **Live GUI IPC Bridge** — when the Burnrate desktop/menu-bar app is running, CLI and MCP commands automatically route through `<config_dir>/burnrate.sock` (`0600`, peer-UID verified) so reads are instant and edits immediately update the Dashboard, Quick HUD, and menu-bar indicator. When the GUI is closed, commands fall back directly to SQLite using atomic `IMMEDIATE` transactions.
- **Optional MCP Server (`burnrate mcp`)** — a lightweight stdio Model Context Protocol server for no-shell clients (such as Claude Desktop) or strictly sandboxed agents.

## 1-Click Setup in Burnrate Settings

Open **Settings (`⌘,` / `Ctrl+,`) → Agents**:

1. **CLI command (`~/.local/bin/burnrate`)** — click **Install CLI Link** to symlink the active Burnrate binary (including signed macOS `Burnrate.app` installs, sharing the same Keychain ACL) into `~/.local/bin/burnrate`.
2. **Agent Skill (`SKILL.md`)** — Burnrate auto-detects installed coding agents, writes a single canonical copy to `~/.agents/skills/burnrate/SKILL.md`, and creates per-skill symlinks into each selected harness directory (skipping harnesses whose `skills/` folder already resolves to `~/.agents/skills`). Click **Install Skill** (or **Update Skill** after a Burnrate upgrade) or **Uninstall** at any time.
3. **MCP Server (optional)** — click **Copy MCP Config** to copy a ready-to-paste `mcpServers` JSON snippet pointing to your Burnrate binary.

You can also perform the same setup from the terminal:

```bash
burnrate cli-link install
burnrate skill install          # installs into ~/.agents/skills + all detected harnesses
burnrate skill status           # inspect detected harnesses & installed skill version
burnrate skill uninstall        # cleanly removes Burnrate-managed skill links/files
```

## CLI Reference

Every command prints concise human-readable output by default and structured JSON with `--json`. Both `--flag value` and `--flag=value` syntax are supported.

### Inspect usage, alerts & local insights

```bash
burnrate status --json                        # Scheduled status (respects AWS cache & cap)
burnrate status --cached --json               # Instant persisted cache (zero network calls)
burnrate status --provider claude-code --json
burnrate alerts --json                        # Active Warning, Critical, Stale, or Error accounts
burnrate alerts test --json                   # Deliver a test desktop notification
burnrate accounts list --json                 # Configured accounts (secrets are never returned)
burnrate accounts get <id-or-label> --json
burnrate insights --json                      # Cross-harness scriber local usage (21 harnesses)
burnrate aws-budget --json                    # Monthly Cost Explorer request count & cap
burnrate aws-profiles --json                  # Discover local AWS CLI profiles
burnrate settings get --json
burnrate update check --json                  # Check for newer releases & self-update support
burnrate update install --json                # Download, verify signature/SHA-256, install & relaunch
```

### Refresh usage

```bash
burnrate refresh --json                       # Refresh all free providers (NEVER polls billable AWS)
burnrate refresh <id-or-label> --json         # Refresh one non-billable account
burnrate refresh <aws-id> --force-billable --json  # Explicit opt-in live AWS fetch (~$0.01/page)
```

### Manage accounts & settings

```bash
burnrate accounts detect --json
burnrate accounts enable <id-or-label> --json
burnrate accounts disable <id-or-label> --json
burnrate accounts add openrouter --label "OpenRouter" --secret-env OPENROUTER_API_KEY --json
burnrate accounts add claude-code --label "Claude Work" --secret-env CLAUDE_CODE_OAUTH_TOKEN_WORK --json
burnrate accounts add aws --label "AWS Prod" --aws-profile prod --budget 250 --refresh daily --copy-aws-categories-from "AWS" --json
burnrate accounts update <id-or-label> --budget 500 --refresh 1h --notify-threshold 80 --bucket-rule session-5h:85 --bucket-rule weekly:off --json
burnrate accounts remove <id-or-label> --json
burnrate accounts reorder "Antigravity" "Claude Code" "AWS Prod" --json

burnrate settings set \
  --default-refresh 5m \
  --aws-default-policy daily \
  --aws-cap 60 \
  --notifications on \
  --notify-threshold 80 \
  --open-at-login on \
  --json

# Start or stop the optional mobile web view (no login: prefer 127.0.0.1)
burnrate settings set --web-server on --web-bind 127.0.0.1 --web-port 8765 --json
burnrate settings set --web-server off --json
burnrate serve --bind 127.0.0.1 --port 8765     # standalone, without the desktop app
```

## Optional MCP Server (`burnrate mcp`)

For clients without shell access (such as Claude Desktop) or strictly sandboxed agents, register Burnrate as a stdio MCP server:

```json
{
  "mcpServers": {
    "burnrate": {
      "command": "burnrate",
      "args": ["mcp"]
    }
  }
}
```

On macOS `.app` installs without `~/.local/bin/burnrate` on `PATH`, set `"command"` to `"/Applications/Burnrate.app/Contents/MacOS/burnrate"` (the **Copy MCP Config** button in Settings fills this in automatically).

### Exposed MCP Tools & Resources

- **Read-only tools** (`readOnlyHint: true`): `burnrate_status`, `burnrate_alerts`, `burnrate_list_accounts`, `burnrate_get_account`, `burnrate_insights`, `burnrate_aws_budget`, `burnrate_aws_profiles`, `burnrate_get_settings`, `burnrate_update_check`
- **Action / management tools**: `burnrate_refresh`, `burnrate_detect_accounts`, `burnrate_toggle_account`, `burnrate_add_account`, `burnrate_update_account`, `burnrate_reorder_accounts`, `burnrate_remove_account` (`destructiveHint: true`), `burnrate_update_settings`, `burnrate_test_notification`
- **JSON resources**: `burnrate://status`, `burnrate://accounts`, `burnrate://settings`, `burnrate://aws-budget`

## Security & Cost Safety Guarantees

- **Zero secret disclosure:** `AccountView` responses only report `hasSecret: bool`; raw API keys and OAuth tokens are never printed or returned.
- **No CLI-argv secrets:** Adding or updating API-key accounts via CLI uses `--secret-env VAR_NAME` or `--secret-stdin` so keys stay out of shell history and process listings.
- **Hardened MCP boundary:** To prevent prompt-injected MCP clients from exfiltrating credentials, modifying host persistence/auto-updates, or amplifying AWS spend, `burnrate mcp` intentionally restricts `endpointOverride`, `secretEnv`, `openAtLogin`, `updateChannel`/`autoCheckUpdates`/`autoInstallUpdates`, billable non-`SERVICE` AWS categories, and `awsMonthlyRequestCap` outside `1..=500` to the Burnrate GUI and CLI.
- **AWS Cost Safety:** Global `burnrate refresh` never polls billable AWS accounts; forcing a single AWS account requires explicit `--force-billable` / `forceBillable: true` and still enforces the hard monthly Cost Explorer request cap.
- **Peer-authenticated IPC:** Both sides of `<config_dir>/burnrate.sock` verify matching process UID before exchanging payloads, and post-connect timeouts never silently re-execute requests locally.
