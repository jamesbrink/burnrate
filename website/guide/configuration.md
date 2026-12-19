# Configuration

Open **Settings** with `⌘,` on macOS or `Ctrl+,` on Linux. Choose **General** for your theme, login, menu bar and local history. **Refresh & AWS** controls polling and spending limits. **Updates** lets you choose a release channel and manage automatic checks and installation on supported builds.

<AppScreen name="settings" alt="Settings showing theme, startup and local history controls." />

## Where settings live

By default, only non-secret account configuration is stored on disk, in a SQLite
database (unless you explicitly opt into plaintext secret storage for a specific account). On macOS the default path is:

```
~/Library/Application Support/burnrate/burnrate.sqlite
```

Set `BURNRATE_CONFIG_DIR` to override the directory. Legacy `accounts.json`
files from older versions are imported once, then renamed to
`accounts.json.migrated-<timestamp>`.

## Secrets

Manual secrets (API keys, tokens) are stored in the **OS keyring** by
default. Plaintext storage in the config database is available per account,
but only when explicitly selected.

::: warning macOS keychain and code signatures
The keychain binds its "Always Allow" grant to the app's code signature.
Signed release builds remember the grant; unsigned local builds re-prompt on
every launch. See
[Troubleshooting](/guide/troubleshooting#keychain-re-prompts-on-every-launch).
:::

## Refresh cadence & AWS cost safety

- **Free providers** refresh on your global interval (configurable in **Settings → Refresh & AWS**, default 5 minutes) and can also be overridden per account (`Manual Only` or custom interval).
- **AWS Cost Explorer** defaults to **Daily (24h)** with a persistent SQLite snapshot cache across restarts, or can be switched to **Manual Only** or a custom schedule (`30m`..`7d`) with a live monthly cost preview. Global **Refresh** never polls billable AWS accounts, and a hard monthly Cost Explorer API request cap (default `60 req/mo` = `$0.60`) is enforced before every paginated request.

## Alerts & desktop notifications

Use **Settings → Alerts** to control notifications and status colors.

- **Warning / Critical status colors** (in `% used`, default 80% / 95% used).
- **Global desktop notifications toggle**, default alert threshold (`80% used`), **Send Test** with live OS delivery feedback, and error/session-expired alerts.
- Per-account and per-quota overrides (`5-hour`, `Weekly`, `Credits`, `Monthly Budget`) live inside each account's **Edit Account** dialog.
- On macOS `.app` installs, notifications use native `UNUserNotificationCenter` with Burnrate's app icon and open the exact account when clicked. On Linux, notifications use `notify-send --icon`.

## Appearance, menu bar & startup

- **Appearance**: System, Light, or Dark (Obsidian Ember / Clean Slate).
- **Menu bar indicator**: `Icon Only`, `Status Badge` (`!1` / `⚠2` / `~`), or `Worst Quota` (`71%`).
- **Open at Login**: creates a macOS LaunchAgent or Linux XDG autostart `.desktop` entry.
- **Hide Dock icon when closed (macOS)**: hides Burnrate from the Dock and app switcher while it runs in the menu bar, and shows it automatically whenever the Dashboard window is open, so Command-Tab and the Dock always bring you back. Turn it off to keep Burnrate in the Dock even after you close the window. Clicking the Dock icon reopens the Dashboard.

## Mobile web view (optional)

Burnrate can serve a small, phone-friendly page that shows the same accounts, quotas, reset countdowns and local insights as the app, in the same dark and light theme. It is **off by default**. While it is off, Burnrate opens no network port and runs no extra task.

Turn it on under **Settings → General → Mobile web view**:

- **Who can connect**: `This device` listens on `127.0.0.1` only. `Network & Tailscale` listens on every IPv4 interface (`0.0.0.0`), so a phone on your tailnet can open it.
- **Address**: the card shows the URL to open, with **Open** and **Copy** buttons. Add the page to your phone's home screen for an app-like launcher.
- **Port**: `8765` by default. Changing it restarts the web view.
- **Allow refresh from the phone**: lets the page refresh free providers. Billable AWS Cost Explorer is never polled from the page, and refreshes are limited to one every 15 seconds.

You can also run it without the desktop app, or from a script:

```sh
burnrate serve --bind 0.0.0.0 --port 8765          # all interfaces, e.g. over Tailscale
burnrate serve --bind 127.0.0.1 --no-refresh       # this device only, read-only
burnrate settings set --web-server on --web-bind 0.0.0.0 --web-port 8765
```

::: warning There is no login
Anyone who can reach the port can read your usage numbers. Only expose it on a network you trust, such as Tailscale, and prefer binding to your Tailscale address. The page hides credential paths, e-mail addresses, cloud account details and raw provider error text. It rejects requests whose `Host` is not a local or tailnet name, which blocks DNS-rebinding attacks. Agents using the MCP server cannot switch the web view on.
:::

## Agent integration & local IPC

Under **Settings → Agents**, you can optionally symlink `~/.local/bin/burnrate`, install the standard `SKILL.md` into `~/.agents/skills/burnrate/` and your detected coding agents, or copy a `burnrate mcp` config snippet. When the GUI app is running, it hosts a `0600` peer-UID-verified Unix socket at `<config_dir>/burnrate.sock` so CLI and MCP commands stay live-synced with the open app. See [Agent Integration & CLI](/guide/agent-integration).

## Environment variables

| Variable                             | Purpose                                                      |
| ------------------------------------ | ------------------------------------------------------------ |
| `BURNRATE_CONFIG_DIR`                | Override the config directory.                               |
| `BURNRATE_NO_UPDATE_CHECK`           | Set to `1` to disable automatic GitHub update checks on launch. |
| `HERMES_HOME`                        | Selected Hermes home/profile for Nous credential fallback.   |
| `HERMES_SHARED_AUTH_DIR`             | Directory containing Hermes’s shared `nous_auth.json`.       |
| `BURNRATE_CLAUDE_BIN` / `CLAUDE_BIN` | Path to the `claude` CLI if it isn't in a standard location. |
| `BURNRATE_CODEX_BIN` / `CODEX_BIN`   | Path to the `codex` CLI if it isn't in a standard location.  |
| `BURNRATE_AGY_BIN` / `AGY_BIN`       | Path to the `agy` (Antigravity) CLI if not on `PATH`.        |
| `BURNRATE_RUNPOD_REST_URL`           | Override the Runpod REST endpoint (development/proxies).     |
| `BURNRATE_RUNPOD_GRAPHQL_URL`        | Override the Runpod GraphQL endpoint (development/proxies).  |

Burnrate strips inherited credential environment variables
(`CLAUDE_CODE_OAUTH_TOKEN`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, …) from
the provider CLIs it spawns, so an agent token in your shell can't shadow
the account that's actually signed in.
