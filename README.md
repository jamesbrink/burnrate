# Burnrate

[![CI](https://github.com/jamesbrink/burnrate/actions/workflows/ci.yml/badge.svg)](https://github.com/jamesbrink/burnrate/actions/workflows/ci.yml)
[![Release](https://github.com/jamesbrink/burnrate/actions/workflows/release.yml/badge.svg)](https://github.com/jamesbrink/burnrate/actions/workflows/release.yml)
[![Docs](https://github.com/jamesbrink/burnrate/actions/workflows/docs.yml/badge.svg)](https://jamesbrink.online/burnrate/)
[![crates.io](https://img.shields.io/crates/v/burnrate.svg)](https://crates.io/crates/burnrate)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

Native **egui** desktop and system-tray usage monitor for modern AI coding harnesses, API providers, and cloud spend — built 100% in Rust (zero WebView, zero Node.js runtime), with [claudex](https://github.com/utensils/claudex)-powered local usage insights across macOS and Linux.

## Supported Harnesses & Providers

### Coding Harnesses (Auto-Discovered on macOS & Linux)
- **Claude Code** — OAuth subscription quotas (5-hour, weekly, model-specific), multi-account isolated CLI sign-in, managed-account OAuth token rotation, **long-lived `claude setup-token` (`sk-ant-oat01-...`)**, and `CLAUDE_CODE_OAUTH_TOKEN`.
- **OpenAI Codex** — app-server JSON rate limits, JWT email extraction, multi-account browser sign-in, **device token auth (`codex login --device-auth`)**, and manual access tokens.
- **Google Antigravity (`agy`)** — auto-discovered from `agy` CLI & `~/.gemini/antigravity*`; live Gemini & 3P (Claude/GPT) weekly and 5-hour quota buckets via `agy usage --json` + `agy login --status`.
- **GitHub Copilot** — monthly premium requests against plan allowances via GitHub enhanced-billing PAT or local Copilot CLI session estimate.
- **Nous Portal (Hermes)** — read-only total, subscription, and purchased credit balances from Hermes shared/profile credentials.

### Cloud & Direct API Providers
- **AWS Cost Explorer** — SDK credential chain / named profiles discovered locally from `~/.aws/config` & `~/.aws/credentials`, month-to-date USD spend, zero-extra-request `SERVICE`-derived categories, optional monthly budget, **Manual-only safe default**, **persistent SQLite snapshot cache across restarts**, and a **hard monthly Cost Explorer API request cap** (default 60 req/mo = `$0.60` max).
- **OpenRouter** — prepaid credit balance (`OPENROUTER_API_KEY` auto-discovery or OS keyring).
- **Runpod** — GraphQL balance, hourly burn runway, active pods/endpoints, and 24h billing breakdown (`RUNPOD_API_KEY` or OS keyring).
- **DeepSeek** — prepaid granted + topped-up balance via `/user/balance` (`DEEPSEEK_API_KEY` or OS keyring).
- **Anthropic API** — organization MTD USD cost via Admin API `/v1/organizations/cost_report` + optional monthly budget (`ANTHROPIC_ADMIN_KEY` or OS keyring).
- **OpenAI API** — organization MTD USD cost via Admin API `/v1/organization/costs` + optional monthly budget (`OPENAI_ADMIN_KEY` or OS keyring).

### Local Agent Harnesses (Powered by `claudex 0.16`)
- Auto-discovered from standard macOS & Linux paths and tracked in both **Dashboard** (with optional monthly USD budgets) and **Local Insights**:
  - **Gemini CLI**, **Pi**, **OMP (Oh My Pi)**, **OpenCode**, **Cline**, **Roo Code**, and **OpenClaw** (plus Claude Code, Codex, and Copilot CLI/VS Code).

## Features

- **Pure Rust + egui (`eframe` + `wgpu`)**: fast startup, low RAM footprint, native dark/light Obsidian Ember theme, custom vector quota meters, interactive 14-day sparklines & bar charts.
- **System Tray + Quick HUD Popover + Full Dashboard**: left-click tray icon toggles a compact floating HUD popover; closing the Dashboard hides to the tray (and optionally hides from the macOS Dock).
- **Cost-Safe AWS Controls**: configurable per-account refresh policies (`Manual Only` / `5m`..`7d`), global free-provider refresh interval, persistent SQLite snapshot cache, and hard monthly Cost Explorer API request cap.
- **Zero-Config Auto-Discovery**: automatically finds installed harnesses and environment API keys across macOS and Linux (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.copilot`, `~/.hermes`, `~/.pi`, `~/.omp`, `~/.local/share/opencode`, `$XDG_CONFIG_HOME`, etc.).
- **OS Keyring Secret Storage**: stores API keys and manual tokens in the OS keyring by default, with an explicit plaintext fallback.
- **Native GitHub Releases Update Checker**: checks Stable or Nightly releases with inline changelog preview.
- **Headless Diagnostics CLI**: `burnrate debug <env|detect|load|snapshot|insights|aws-budget>`.

## Install & Run

```sh
cargo install burnrate
```

Or run from source:

```sh
./scripts/dev          # build & launch debug dev app + system tray
./scripts/run-release  # build (signed) & launch optimized release app
./scripts/check        # cargo fmt --check + clippy -D warnings
./scripts/test         # cargo test
./scripts/build-app    # cargo build --release (signed on macOS)
./scripts/package-dmg  # macOS .app + .dmg bundle
```

A Nix devshell is also provided (`nix develop` or `nix build .#burnrate`).

## License

[MIT](LICENSE)
