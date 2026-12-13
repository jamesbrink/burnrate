# Repository Guidance

> This file is the canonical agent guide. `CLAUDE.md` is a symlink to it — edit
> `AGENTS.md`, never replace the symlink.

## Overview

Burnrate is a native **pure-Rust egui** (`eframe 0.38` + `egui 0.38` + `wgpu`)
desktop and system-tray usage monitor for macOS and Linux. It tracks live
quotas, credits, and spend across modern AI coding harnesses, direct APIs, and
cloud billing, paired with `scriber 0.18`-powered local usage insights across
all 21 local agent session sources.

## Architecture

All application code lives under `src/` (Rust, edition 2024, MSRV 1.95). There
is no Tauri, Node.js, or web frontend in the app (only `website/` holds an
independent VitePress documentation site).

### Core Backend (`src/`)

- `main.rs` — Entrypoint. Dispatches CLI/agent/MCP/debug subcommands via `cli::maybe_run` (preserving macOS LaunchServices `-psn_*`/`-NS*` GUI launches) or launches the Tokio runtime + `eframe::run_native` with `BurnrateApp`. Surfaces startup failures via native macOS `NSAlert` when detached from a terminal.
- `agent_api.rs` — Unified, GUI-independent JSON request/response layer (`AgentRequest`) shared by the CLI, local IPC server, and optional MCP server, enforcing `AccountView` redaction and AWS cost safety across every surface.
- `ipc.rs` — Local Unix-domain-socket IPC bridge (`<config_dir>/burnrate.sock`, `0600`, mutual peer-UID verified, bounded concurrency) hosted by the running GUI app so CLI/MCP commands read live state and immediately repaint the UI, falling back to `AppState::open_direct()` only on pre-connect unavailability.
- `agent_skill.rs` + `assets/SKILL.md` — Cross-agent `agentskills.io` `SKILL.md` installer (`~/.agents/skills/burnrate/SKILL.md` + smart per-harness symlinks with version-drift detection), `~/.local/bin/burnrate` CLI symlink helper, and `burnrate mcp` JSON snippet generator.
- `cli.rs` — First-class headless CLI (`status`, `alerts`, `refresh`, `accounts`, `insights`, `aws-budget`, `settings`, `skill`, `cli-link`, `mcp`, `debug`) supporting `--json` and `--flag=value`.
- `mcp.rs` — Optional stdio Model Context Protocol (MCP `2025-03-26`) server (`burnrate mcp`) over `agent_api` + local IPC, with strict argument typing and a hardened boundary (disabling `endpointOverride`, arbitrary `secretEnv`, and `awsMonthlyRequestCap: 0`).
- `models.rs` — All domain, settings, account, snapshot, refresh-policy, and
  insights types. `ProviderKind` covers all 18 providers across three categories:
  - **Quota Harnesses**: `ClaudeCode`, `Codex`, `Antigravity`, `Copilot`, `Nous`
  - **Cloud & APIs**: `OpenRouter`, `Runpod`, `Aws`, `DeepSeek`, `AnthropicApi`, `OpenAiApi`
  - **Local Harnesses**: `GeminiCli`, `Pi`, `Omp`, `OpenCode`, `Cline`, `RooCode`, `OpenClaw`
- `config.rs` — In-memory `AppConfig`, account ordering (`order_index`),
  `merge_detected`, and isolated managed CLI directories (`<config_dir>/cli/<provider>/<id>`).
- `storage.rs` — SQLite persistence (`rusqlite =0.39.0`, WAL, foreign keys,
  `0600` file hardening, schema v7 with seamless migrations from v1–v6 and legacy
  `accounts.json`). Stores:
  - `app_settings` (refresh intervals, theme, menu-bar display mode, auto-update check & auto-install toggles, thresholds, desktop notification defaults, AWS defaults & monthly cap)
  - `accounts` (including per-account `notifications_json`) & `aws_categories`
  - `snapshot_cache` (persisted snapshots so app restarts never re-poll billable AWS Cost Explorer!)
  - `aws_api_usage` (per-month `YYYY-MM` count of billable AWS Cost Explorer API requests)
- `notifications.rs` — Deduplicating usage-threshold & error desktop notification engine (per-bucket rules, 5% hysteresis, reset-window re-arming, 6h error cooldown, startup cache seeding). Uses native `UNUserNotificationCenter` + click-to-open delegate on macOS `.app` bundles (with `osascript` fallback when unbundled) and `notify-send --icon` on Linux.
- `autostart.rs` — Cross-platform "Open at Login" helper (macOS `~/Library/LaunchAgents/com.jamesbrink.burnrate.plist` and Linux `~/.config/autostart/burnrate.desktop`).
- `key_store.rs` — OS keyring secret storage by default, explicit plaintext
  fallback, migration between modes, and an in-process read cache.
- `state.rs` — `AppState` async controller (zero GUI coupling). Coordinates
  account CRUD, auto-detection, parallel snapshot fan-out, per-account forced
  fetch, interactive login/device-auth orchestration, desktop notification
  evaluation, and detached `scriber` insights collection.
- `insights.rs` — `scriber 0.18` local usage analytics across all 21 local
  session sources (`Claude`, `Codex`, `Antigravity`, `Copilot` + `CopilotVscode`,
  `Gemini`, `Pi`, `Omp`, `OpenCode`, `Cline`, `Roo`, `OpenClaw`, plus `Cursor`,
  `Goose`, `Zed`, `Kilo`, `Droid`, `Kiro`, `Vibe`, `Crush`, `OpenHands`),
  producing aggregate KPIs, prompt-cache hit rate, outlier-resistant `p50` turn
  duration, canonical git-first worktree project rollups, normalized tool
  capabilities, a combined 14-day daily series, per-provider timelines, and
  model distributions. Local history is strictly provider-level (never per-account).
- `tray.rs` — Native system tray (`tray-icon 0.28` + `muda 0.22`; uses pure-Rust
  `ksni` on Linux so no GTK3 dep is needed), live menu-bar status title
  (`IconOnly`, `StatusBadge`, `WorstQuota`), macOS Dock/Accessory activation
  policy switching & unbundled Dock icon setup, transparent HUD window config,
  and `summarize_with_display()`.
- `updater.rs` — Pure-Rust GitHub Releases update checker & in-app self-updater
  (Stable & Nightly channels, semver + build-SHA/marker deduplication, HTTPS
  host allowlist, SHA-256 verification, macOS `.app.tar.gz` + `.dmg` fallback +
  `codesign`/TeamIdentifier validation, Linux ELF arch validation, atomic swap
  with rollback, and detached PID-waiting relauncher).
- `debug.rs` — Headless diagnostics CLI:
  `burnrate debug <env|detect|load|snapshot|insights|aws-budget|update-status>`.

### Providers (`src/providers/`)

- `mod.rs` — `ProviderClient`, `FetchMode` (`Scheduled`, `ManualAll`, `ForceAccount`),
  `RefreshPolicy` enforcement (`Inherit`, `ManualOnly`, `Interval`), persistent
  SQLite cache lookup, hard monthly AWS Cost Explorer request cap enforcement,
  configurable Warning/Critical threshold application, CLI binary resolution across
  macOS/Linux package managers, and cross-platform auto-detection.
- `antigravity.rs` — Google Antigravity (`agy usage --json`, `agy login --status`).
- `claude.rs` — Claude Code OAuth (macOS Keychain / `.credentials.json` +
  managed-dir auto-refresh), manual long-lived `claude setup-token` (`sk-ant-oat01-...`),
  and `CLAUDE_CODE_OAUTH_TOKEN`.
- `codex.rs` — Codex app-server JSON stdio + HTTP override + JWT email decode.
- `copilot.rs` — GitHub Copilot monthly premium requests via GitHub billing API
  or scriber local estimate fallback.
- `nous.rs` — Read-only Nous Portal credit balances from Hermes auth files.
- `openrouter.rs`, `runpod.rs`, `deepseek.rs`, `anthropic_api.rs`, `openai_api.rs` —
  Direct API balance/cost providers with keyring storage and optional env-var discovery.
- `aws.rs` — AWS Cost Explorer MTD spend, local `SERVICE` category derivation,
  `~/.aws/config` & `~/.aws/credentials` profile discovery, request estimator,
  and exact billable page counting.
- `local_harness.rs` — Auto-detection and scriber-backed MTD/7d/today/projected
  budget cards for Gemini CLI, Pi, OMP, OpenCode, Cline, Roo Code, and OpenClaw.
- `login.rs` — Interactive CLI sign-in for Claude Code (browser + code paste),
  Codex (browser + `--device-auth` device token flow), and Antigravity (`agy login`),
  with allowlist output redaction.

### Native egui UI (`src/ui/`)

- `mod.rs` — `BurnrateApp` (`eframe::App` with transparent `clear_color()`,
  `logic()` for background/hidden tray & event wakeups, and `ui()` for rendering).
  Manages the main Dashboard window (sidebar with vector icons & alert badges,
  `Cmd/Ctrl+1–4`, `Cmd/Ctrl+N`, `Cmd/Ctrl+F`, `Cmd/Ctrl+R`, `Cmd/Ctrl+,`,
  close-to-tray), the separate borderless transparent Tray HUD popover viewport,
  and native OS dialog viewports for Add/Edit Account and Interactive Login.
- `theme.rs` — Obsidian Ember Dark & Clean Slate Light themes, native OS font
  loading (`SFNS.ttf` on macOS, `Inter`/`DejaVuSans` on Linux), strict WCAG
  AAA/AA contrast-tested semantic palette, and per-provider accent colors.
- `provider_icons.rs` — Real embedded 64×64 PNG brand icons for all 18 providers.
- `widgets.rs` — Custom-painted provider badges, status pills, quota progress
  bars, macOS-style pill toggle switches, inline sparklines, interactive 14-day
  daily bar charts with Y-axis scale/gridlines, and KPI cards.
- `format.rs` — Pure currency, token, unified usage-consumed progress fractions,
  bucket value/reset formatters, and concise error distillation.
- `hud.rs` — Compact 456px transparent menu-bar HUD popover with auto-fit height,
  expandable account drawers, and amber cost-aware AWS Fetch buttons.
- `dashboard.rs` — Main Dashboard with conditional KPI strip, category/status
  filters with counts, search, deterministic row-major 2-column drag-reorderable
  quota cards, and safe per-account AWS Fetch controls.
- `account_detail_view.rs` — Dedicated per-account detail & `scriber` insights
  page with dynamic breadcrumbs, full error diagnostics, and configuration summary.
- `insights_view.rs` — Cross-harness Local Insights dashboard & daily bar chart.
- `accounts_view.rs` — Drag-reorderable accounts list with inline usage bars &
  error badges, Apple HIG Add/Edit Account dialog (categorized 18-provider picker,
  AWS cost estimator & category editor, per-quota notification sliders), and
  Interactive Login / Device-Auth window.
- `settings_view.rs` — Appearance, Menu Bar Indicator, Open at Login, Hide Dock
  icon, Refresh & AWS Cost Safety defaults/cap, unified Alerts & Desktop
  Notifications card with live Send Test delivery feedback, Agent Integration
  (1-click `SKILL.md` installer, `~/.local/bin/burnrate` CLI link, and Copy MCP
  Config), and Updates checker.
- `layout_tests.rs` — Headless multi-viewport egui geometry regression tests
  asserting zero text overlap, zero horizontal overflow, disjoint card geometry,
  HIG button ordering, and truthful stale/loading states.

## Cross-Cutting Invariants

- **AWS Cost Safety**: AWS Cost Explorer defaults to Daily (`24h`, `RefreshPolicy::Interval { seconds: 86_400 }`) with a persistent SQLite snapshot cache across restarts, optional `ManualOnly` or custom schedules, and a hard monthly request cap (default 60 requests = `$0.60`/mo). Global "Refresh" never polls billable AWS accounts; only an explicit single-account Fetch or the configured schedule does.
- **HUD resize stability**: `hud.rs` computes `ScrollArea::max_height` solely from the fixed screen ceiling (`max_hud_height`) and measures natural height from `scroll_out.content_size.y` — never from `ui.available_height()` — so expand/collapse converges in one step with zero resize oscillation (guarded by `layout_tests::hud_expand_and_collapse_converge_instantly_without_oscillation`).
- **`scriber` / `rusqlite` lockstep**: `scriber 0.18` pins `rusqlite 0.39`; keep
  `rusqlite = "=0.39.0"` aligned to prevent `libsqlite3-sys` link conflicts.
- **Credential env stripping**: Spawned provider CLIs strip `CREDENTIAL_ENV_OVERRIDES`
  so inherited agent tokens never hijack CLI auth status or sign-in flows.
- **Atomic cross-process config & IPC safety**: `ConfigStore::update_config_atomic` runs inside SQLite `BEGIN IMMEDIATE` transactions (never holding the DB write lock during OS Keychain I/O or CLI auto-detection), and `AppState` syncs external writes via `PRAGMA data_version` under `self.config`. The IPC bridge (`ipc.rs`) verifies peer UID on both sides and never re-executes requests locally after a post-connect timeout/I/O error.
- **Hardened MCP boundary**: `burnrate mcp` rejects `endpointOverride`, `secretEnv`, and `awsMonthlyRequestCap: 0` to prevent prompt-injected clients from exfiltrating credentials or disabling AWS cost guardrails.
- **Packaged `.cargo/config.toml`**: Pins `/usr/bin/cc` on Apple Darwin targets
  for `cargo install --path/--git`; Nix builds override via `CARGO_TARGET_*_LINKER`.

## Commands

```sh
./scripts/dev          # build & launch debug dev app + system tray
./scripts/run-release  # build (signed) & launch optimized release app
./scripts/check        # cargo fmt --check + cargo clippy --all-targets -- -D warnings
./scripts/test         # cargo test
./scripts/fmt          # cargo fmt --all
./scripts/build-app    # cargo build --release (signed on macOS)
./scripts/package-dmg  # macOS .app + .dmg bundle
cargo package --allow-dirty
nix flake check
./target/debug/burnrate status --cached --json
./target/debug/burnrate skill status
./target/debug/burnrate debug <env|detect|load|snapshot|insights|aws-budget|update-status>
```

## Git

- Always work from a topic branch (`feat/*`, `fix/*`, `chore/*`, `docs/*`), not `main`.
- Use conventional commits (`feat(scope): ...`, `fix(scope): ...`, etc.).
- Keep `AGENTS.md` canonical and `CLAUDE.md` as a symlink to it.
