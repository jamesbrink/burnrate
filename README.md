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
  Native <strong>pure-Rust egui</strong> desktop and system-tray usage monitor for 18 modern AI coding harnesses, direct APIs, and cloud billing — zero WebView, zero Node.js runtime — paired with local usage insights across macOS and Linux.
</p>

<p align="center">
  <a href="https://jamesbrink.online/burnrate/">
    <img src="website/public/og-card.png" alt="Burnrate menu-bar Quick HUD and multi-provider overview" width="760" />
  </a>
</p>

## Supported Harnesses & Providers

### Coding Harnesses (Auto-Discovered on macOS & Linux)
- **Claude Code** — OAuth subscription quotas (5-hour, weekly, model-specific), multi-account isolated CLI sign-in, managed-account OAuth token rotation, **long-lived `claude setup-token` (`sk-ant-oat01-...`)**, and `CLAUDE_CODE_OAUTH_TOKEN`.
- **OpenAI Codex** — app-server JSON rate limits, JWT email extraction, multi-account browser sign-in, **device token auth (`codex login --device-auth`)**, and manual access tokens.
- **Google Antigravity (`agy`)** — auto-discovered from `agy` CLI & `~/.gemini/antigravity*`; live Gemini & 3P (Claude/GPT) weekly and 5-hour quota buckets via `agy usage --json` + `agy login --status`.
- **GitHub Copilot** — monthly premium requests against plan allowances via GitHub enhanced-billing PAT or local Copilot CLI session estimate.
- **Nous Portal (Hermes)** — read-only total, subscription, and purchased credit balances from Hermes shared/profile credentials.

### Cloud & Direct API Providers
- **AWS Cost Explorer** — SDK credential chain / named profiles discovered locally from `~/.aws/config` & `~/.aws/credentials`, month-to-date USD spend, zero-extra-request `SERVICE`-derived categories, optional monthly budget, **Daily (24h) default** (or Manual-only / custom schedule), **persistent SQLite snapshot cache across restarts**, and a **hard monthly Cost Explorer API request cap** (default 60 req/mo = `$0.60` max).
- **OpenRouter** — prepaid credit balance (`OPENROUTER_API_KEY` auto-discovery or OS keyring).
- **Runpod** — GraphQL balance, hourly burn runway, active pods/endpoints, and 24h billing breakdown (`RUNPOD_API_KEY` or OS keyring).
- **DeepSeek** — prepaid granted + topped-up balance via `/user/balance` (`DEEPSEEK_API_KEY` or OS keyring).
- **Anthropic API** — organization MTD USD cost via Admin API `/v1/organizations/cost_report` + optional monthly budget (`ANTHROPIC_ADMIN_KEY` or OS keyring).
- **OpenAI API** — organization MTD USD cost via Admin API `/v1/organization/costs` + optional monthly budget (`OPENAI_ADMIN_KEY` or OS keyring).

### Local Agent Harnesses (Powered by `scriber 0.18`)
- Auto-discovered from standard macOS & Linux paths and tracked in both **Dashboard** (with optional monthly USD budgets) and **Local Insights**:
  - **Gemini CLI**, **Pi**, **OMP (Oh My Pi)**, **OpenCode**, **Cline**, **Roo Code**, and **OpenClaw** — plus local session insights for **Claude Code**, **Codex**, **Antigravity**, **Copilot (CLI & VS Code)**, and **9 additional Tier-A harnesses** (**Cursor**, **Goose**, **Zed**, **Kilo Code**, **Factory Droid**, **Kiro**, **Mistral Vibe**, **Crush**, and **OpenHands**) via `~/.scriber/index.db` (21 local harnesses total, with canonical git worktree rollups, prompt-cache hit rates, median `p50` turn duration, and cross-harness tool capabilities).

## Features

- **Pure Rust + egui (`eframe` + `wgpu`)**: fast startup, native OS typography (SF Pro on macOS), WCAG-verified Obsidian Ember Dark & Clean Slate Light themes, real brand icons for all 18 providers, unified usage-consumed quota meters, and interactive 14-day bar charts.
- **Menu Bar Live Readout + Transparent Quick HUD + Full Dashboard**: configurable menu-bar indicator (`Icon Only`, `Status Badge`, or `Worst Quota %`); left-click toggles a crisp non-activating HUD popover; clicking any account opens its dedicated **Account Detail & Insights** page; drag-and-drop reordering in both Dashboard and Accounts; optional **Hide Dock icon** (menu-bar only) and **Open at Login**.
- **Desktop Threshold & Error Notifications**: global master switch plus per-account, per-quota sliders (`5-hour`, `Weekly`, `Credits`, `Monthly Budget`, etc.) and session-expired alerts with reset-window deduplication. Uses native macOS `UNUserNotificationCenter` (Burnrate app icon + click-to-open exact account) and Linux `notify-send --icon`.
- **Cost-Safe AWS Controls**: Manual-only default, custom per-account schedule picker (`30m`..`7d`) with **live monthly API cost estimator**, persistent SQLite snapshot cache across restarts, and a **hard per-page monthly Cost Explorer request cap** (default 60 req/mo = `$0.60` max).
- **Zero-Config Auto-Discovery**: automatically discovers installed harnesses and environment API keys across macOS and Linux (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.copilot`, `~/.hermes`, `~/.pi`, `~/.omp`, `~/.local/share/opencode`, `$XDG_CONFIG_HOME`, etc.), with first-run Dashboard launch.
- **OS Keyring Secret Storage**: stores API keys and manual tokens in the OS keyring by default, with an explicit plaintext fallback.
- **Keyboard Shortcuts**: `⌘/Ctrl+1–4` switch views, `⌘/Ctrl+N` Add Account, `⌘/Ctrl+F` search Dashboard, `⌘/Ctrl+R` refresh, `⌘/Ctrl+,` Settings, `⌘/Ctrl+W`/`Q` hide to menu bar.
- **Optional GitHub Releases Update Checker**: checks Stable or Nightly releases with inline changelog preview; disable background checks via **Settings → Automatically check for updates on launch** or `BURNRATE_NO_UPDATE_CHECK=1`, or compile out the updater completely with `cargo install burnrate --no-default-features`.
- **Optional Agent Integration, JSON CLI & MCP**: 1-click `agentskills.io` `SKILL.md` installer in **Settings → Agent Integration** (or `burnrate skill install`) for Claude Code, Codex, Gemini CLI, Antigravity, Cursor, OpenCode, Pi, OMP, and Copilot; full JSON-first CLI (`burnrate status|alerts|refresh|accounts|insights|aws-budget|settings`) with live Unix-socket IPC sync to the running desktop app; `~/.local/bin/burnrate` CLI symlink helper; and an optional `burnrate mcp` stdio server for Claude Desktop or sandboxed agents.
- **Headless Diagnostics CLI**: `burnrate debug <env|detect|load|snapshot|insights|aws-budget|update-status>`.

## Install & Run

```sh
cargo install burnrate
```

Or run from source:

```sh
./scripts/dev          # build & launch debug dev app + system tray
./scripts/run-release  # build signed Burnrate.app (macOS) / release binary & launch
./scripts/check        # cargo fmt --check + clippy -D warnings
./scripts/test         # cargo test (153 unit + WCAG contrast + headless egui layout tests)
./scripts/build-app    # cargo build --release (+ signed Burnrate.app on macOS)
./scripts/package-dmg  # macOS .app + .dmg bundle
```

A Nix devshell is also provided (`nix develop` or `nix build .#burnrate`).

## License

[MIT](LICENSE)
