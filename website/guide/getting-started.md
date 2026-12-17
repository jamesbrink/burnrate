# Getting started

## First launch

Burnrate opens the dashboard and looks for supported tools and credentials on your machine. On later launches, look for the flame in your menu bar or system tray. Click it to check your limits, then click it again to dismiss the menu. You can change startup behavior in **Settings**.

<AppScreen name="tray" alt="Design preview of the menu with sample accounts, alerts and reset times." />

## Adding accounts

Open **Accounts** and choose **Add account** or **Detect local**. Press `⌘N` on macOS or `Ctrl+N` on Linux to add an account directly.

<AppScreen name="picker" alt="Design preview of the provider picker with sample accounts." />

- **Sign in with browser** (Claude Code, Codex) — launches the official CLI in an isolated per-account config directory and reads back your email and live quota windows.
- **Antigravity (`agy login`)** — monitors your active `agy` CLI login directly (no separate isolated directory) and refreshes via `agy login` when needed.
- **Device Auth** (Codex) — runs `codex login --device-auth` with one-click code copy for headless or secondary sign-in.
- **Long-lived token / Manual token** — supports `claude setup-token` (`sk-ant-oat01-...`) and manual OAuth tokens.
- **API keys** (OpenRouter, Runpod, DeepSeek, Anthropic Admin API, OpenAI Admin API) — stored in the OS keyring by default.
- **Hermes-backed** (Nous Portal) — auto-detected read-only from Hermes auth files. See [Nous Portal](/providers/nous-portal).
- **AWS Cost Explorer** — pick from locally discovered `~/.aws` profiles with a Daily (24h) default and live monthly API cost preview. See [AWS](/providers/aws).

### Multiple accounts

Extra Claude Code and Codex accounts are isolated in their own CLI config dirs under `<config-dir>/cli/<provider>/<id>`, so your primary auto-detected account keeps using `~/.claude` / `~/.codex` while secondary accounts remain separate.

### Re-authenticating & removing

- **Re-auth** (on errored cards, Account Detail, HUD drawers, or Accounts rows) refreshes that account's sign-in in place.
- **Edit** opens a native dialog window where you can configure refresh schedule, monthly budget, per-quota notification sliders, or **Remove Account** / **Sign Out & Remove**.

## Keyboard shortcuts

Use Command on macOS and Ctrl on Linux. In the release, drag the grip on a dashboard card or account row to change the order across views.

| Keys on macOS | Release | Design preview |
| --- | --- | --- |
| `⌘1` – `⌘4` | Dashboard, Insights, Accounts, Settings | Overview, Resets, Insights, Accounts |
| `⌘,` | Settings | Settings (also `⌘5`) |
| `⌘N` | Add account | Add account |
| `⌘F` | Search the dashboard | Find accounts |
| `⌘R` | Refresh providers or local insights | Reload the snapshot and local history |
| `⌘W` or `⌘Q` | Hide the dashboard | Hide the dashboard |

In the preview, press **F1** for the full shortcut list. Use **Tab** to move between controls, the arrow keys to navigate lists and **Esc** to step back in Insights.
