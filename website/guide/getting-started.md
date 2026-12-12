# Getting Started

## First launch

On your very first launch, Burnrate opens the **Dashboard** automatically and auto-discovers installed harnesses and credentials across macOS and Linux (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.copilot`, `~/.hermes`, `~/.pi`, `~/.omp`, `~/.local/share/opencode`, and API key environment variables). On subsequent launches it starts silently in the menu bar / system tray (configurable in **Settings**).

Left-click the tray icon for the compact **Quick HUD** popover; click any account card (or **Details** in the HUD) to open its full **Account Detail & Insights** page.

## Adding accounts

Open **Accounts** (`⌘3` / `Ctrl+3`) and click **+ Add Account** (`⌘N` / `Ctrl+N`), or run **Detect Local**:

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

## Reordering & keyboard shortcuts

Drag account cards by their grip handle in **Dashboard** or **Accounts** to reorder them — the order persists across Dashboard, Accounts, and the Quick HUD.

| Shortcut | Action |
| --- | --- |
| `⌘/Ctrl+1` – `4` | Switch between Dashboard, Local Insights, Accounts, Settings |
| `⌘/Ctrl+N` | Open Add Account dialog |
| `⌘/Ctrl+F` | Focus Dashboard search |
| `⌘/Ctrl+R` | Refresh free providers (or Local Insights when on Insights tab) |
| `⌘/Ctrl+,` | Open Settings |
| `⌘/Ctrl+W` / `Q` | Hide Dashboard to menu bar / system tray |
