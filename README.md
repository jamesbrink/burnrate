<p align="center">
  <img src="icons/128x128@2x.png" alt="Burnrate logo" width="88" height="88" />
</p>

<h1 align="center">Burnrate</h1>

<p align="center">
  <a href="https://github.com/jamesbrink/burnrate/actions/workflows/ci.yml"><img src="https://github.com/jamesbrink/burnrate/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/jamesbrink/burnrate/actions/workflows/release.yml"><img src="https://github.com/jamesbrink/burnrate/actions/workflows/release.yml/badge.svg" alt="Release" /></a>
  <a href="https://jamesbrink.online/burnrate/"><img src="https://github.com/jamesbrink/burnrate/actions/workflows/docs.yml/badge.svg" alt="Docs" /></a>
  <a href="https://crates.io/crates/burnrate"><img src="https://img.shields.io/crates/v/burnrate.svg" alt="crates.io" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT" /></a>
</p>

<p align="center">
  Track AI quotas, reset times, API credits and cloud spend from the menu bar on macOS or the system tray on Linux.
</p>

<p align="center">
  <a href="https://github.com/jamesbrink/burnrate/releases/latest">Download Burnrate</a> ·
  <a href="https://jamesbrink.online/burnrate/guide/installation">Installation</a> ·
  <a href="https://jamesbrink.online/burnrate/">Documentation</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="website/public/screens/release-light.webp" />
    <img src="website/public/screens/release-dark.webp" alt="Released Burnrate dashboard with sample quota cards, credit balances and reset countdowns" width="1050" />
  </picture>
</p>

**Design preview** · The [current release](https://github.com/jamesbrink/burnrate/releases/latest) is shown above. Explore the new interface below. All screenshots use sample data. [Try the preview from source](#development).

| Upcoming resets | Local insights |
| --- | --- |
| ![Upcoming quota resets by account and time](website/public/screens/resets-dark.webp) | ![Provider trends, project usage and token counts](website/public/screens/insights-light.webp) |

<details>
<summary>Explore the overview, menu bar, account management and project details</summary>

![Preview overview with provider trends and quota warnings](website/public/screens/overview-dark.webp)

<p align="center">
  <img src="website/public/screens/tray-dark.webp" width="340" alt="Burnrate menu bar dropdown with quota meters and credits" />
</p>

| Project breakdown | Model usage across projects |
| --- | --- |
| ![A project and its models](website/public/screens/project-light.webp) | ![A model and the projects using it](website/public/screens/model-dark.webp) |
| **Accounts** | **Add account** |
| ![Connection, refresh and account status](website/public/screens/accounts-dark.webp) | ![Provider picker grouped by account type](website/public/screens/picker-light.webp) |
| **Account limits** | **Settings** |
| ![Codex quota windows and banked resets](website/public/screens/quota-light.webp) | ![Appearance, startup and notifications](website/public/screens/settings-dark.webp) |

</details>

## Get started

[Download a native build](https://github.com/jamesbrink/burnrate/releases/latest) or run `cargo install burnrate`. For Nix and platform details, see [Installation](https://jamesbrink.online/burnrate/guide/installation).

1. Launch Burnrate. It looks for supported tools and accounts on your machine.
2. Click the flame to check quotas, reset times and balances. Click again to close the menu.
3. Open **Accounts** to add a login or API key. Use **Settings** to choose a theme, change refresh schedules and set alerts.

Use `⌘N` to add an account and `⌘,` for Settings. Use Ctrl on Linux. In the preview, press **F1** for all shortcuts.

## What Burnrate tracks

| Source | Providers |
| --- | --- |
| Quotas and plan credits | Claude Code, Codex, Antigravity, GitHub Copilot, Nous Portal |
| Cloud and APIs | AWS Cost Explorer, OpenRouter, Runpod, DeepSeek, Anthropic API, OpenAI API |
| Local tools | Gemini CLI, Pi, OMP, OpenCode, Cline, Roo Code, OpenClaw |

[Local insights](https://jamesbrink.online/burnrate/guide/local-insights) use [Scriber](https://github.com/utensils/scriber) to group sessions from 21 sources by provider, project and model. Token costs are **estimated API equivalents**. Check the provider for actual subscription charges. Accounts with the same provider share one local history.

**AWS Cost Explorer** refreshes daily by default. Global refresh skips billable requests. Burnrate caches results across restarts and counts each page toward a [monthly request cap](https://jamesbrink.online/burnrate/providers/aws) of 60 by default.

**Credentials** go into the OS keyring by default. Plaintext storage requires an explicit choice. See [Configuration](https://jamesbrink.online/burnrate/guide/configuration).

## CLI and agents

Read cached usage without polling providers, check alerts or list accounts.

```sh
burnrate status --cached --json
burnrate alerts --cached --json
burnrate accounts list --json
```

The [agent integration guide](https://jamesbrink.online/burnrate/guide/agent-integration) covers CLI setup, `burnrate skill install` and the optional `burnrate mcp` server.

## Development

The desktop app uses Rust 1.95+ and egui. Use `nix develop` for the optional development shell.

```sh
./scripts/dev                         # Build and launch the desktop app
./scripts/check                       # Check formatting and run Clippy
cargo test --locked --all-targets     # Include the design preview
```

**Try the preview** with `./scripts/preview --show` after running the desktop app once. The preview opens separately and reads cached usage. Edits to accounts and settings affect your installation.

**Run the website** with `cd website && npm ci && npm run dev`. The [repository guide](AGENTS.md) covers the source layout, tests and packaging.

[MIT License](LICENSE)
