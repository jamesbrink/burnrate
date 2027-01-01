# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.20](https://github.com/jamesbrink/burnrate/compare/v0.2.19...v0.2.20) - 2027-01-01

### Added

- *(insights)* upgrade Scriber to 0.25.0 (Schema v15) and polish schema-mismatch UX ([#106](https://github.com/jamesbrink/burnrate/pull/106))

## [0.2.19](https://github.com/jamesbrink/burnrate/compare/v0.2.18...v0.2.19) - 2027-01-01

### Fixed

- *(insights)* upgrade Scriber to 0.24.0 and preserve pricing overrides in breakdown queries ([#104](https://github.com/jamesbrink/burnrate/pull/104))

## [0.2.18](https://github.com/jamesbrink/burnrate/compare/v0.2.17...v0.2.18) - 2027-01-01

### Fixed

- *(insights)* upgrade Scriber to 0.23.0 with cost-revision guard ([#102](https://github.com/jamesbrink/burnrate/pull/102))

## [0.2.17](https://github.com/jamesbrink/burnrate/compare/v0.2.16...v0.2.17) - 2027-01-01

### Added

- *(aws)* show top AWS services, usage drivers, and Day 1–3 prior-month breakdown ([#100](https://github.com/jamesbrink/burnrate/pull/100))

## [0.2.16](https://github.com/jamesbrink/burnrate/compare/v0.2.15...v0.2.16) - 2027-01-01

### Added

- *(insights)* upgrade Scriber to 0.22.1 with 24 harnesses and Schema v14 rollups ([#99](https://github.com/jamesbrink/burnrate/pull/99))
- upgrade Scriber to 0.20.0 with multi-host insights, background sync, and usage reset alerts ([#97](https://github.com/jamesbrink/burnrate/pull/97))

## [0.2.15](https://github.com/jamesbrink/burnrate/compare/v0.2.14...v0.2.15) - 2026-12-22

### Fixed

- *(web)* prevent mobile refresh timeouts and scriber lock stalls ([#95](https://github.com/jamesbrink/burnrate/pull/95))

## [0.2.14](https://github.com/jamesbrink/burnrate/compare/v0.2.13...v0.2.14) - 2026-12-21

### Added

- *(insights)* update scriber to 0.19.0 for Claude Opus 5.6 and Sonnet 5.6 pricing ([#93](https://github.com/jamesbrink/burnrate/pull/93))

## [0.2.13](https://github.com/jamesbrink/burnrate/compare/v0.2.12...v0.2.13) - 2026-12-19

### Added

- *(web)* add optional embedded mobile web view and burnrate serve ([#91](https://github.com/jamesbrink/burnrate/pull/91))

## [0.2.12](https://github.com/jamesbrink/burnrate/compare/v0.2.11...v0.2.12) - 2026-12-19

### Fixed

- *(perf)* cut idle CPU and memory by 95%+, persist compact popover ([#89](https://github.com/jamesbrink/burnrate/pull/89))

## [0.2.11](https://github.com/jamesbrink/burnrate/compare/v0.2.10...v0.2.11) - 2026-12-17

### Added

- *(ui)* ship the redesigned dashboard, tray and unified settings ([#88](https://github.com/jamesbrink/burnrate/pull/88))
- add native Burnrate design preview, Scriber cache coverage and redesigned website ([#86](https://github.com/jamesbrink/burnrate/pull/86))

## [0.2.10](https://github.com/jamesbrink/burnrate/compare/v0.2.9...v0.2.10) - 2026-12-14

### Fixed

- *(aws)* disable SDK retries on Cost Explorer client to enforce 1:1 request cap ([#84](https://github.com/jamesbrink/burnrate/pull/84))

## [0.2.9](https://github.com/jamesbrink/burnrate/compare/v0.2.8...v0.2.9) - 2026-12-13

### Added

- *(aws)* add Cost Explorer month-end forecast and over-budget alerts ([#82](https://github.com/jamesbrink/burnrate/pull/82))

## [0.2.8](https://github.com/jamesbrink/burnrate/compare/v0.2.7...v0.2.8) - 2026-12-13

### Fixed

- *(claude)* resolve live subscription plan from /api/oauth/profile and add self-update CLI ([#80](https://github.com/jamesbrink/burnrate/pull/80))

## [0.2.7](https://github.com/jamesbrink/burnrate/compare/v0.2.6...v0.2.7) - 2026-12-13

### Added

- *(claude,cli)* support long-lived Claude setup-tokens natively and complete CLI/Skill/MCP parity ([#78](https://github.com/jamesbrink/burnrate/pull/78))

## [0.2.6](https://github.com/jamesbrink/burnrate/compare/v0.2.5...v0.2.6) - 2026-12-13

### Fixed

- *(updater,ui)* fix macOS codesign -R inline requirement and scroll Settings to Updates ([#76](https://github.com/jamesbrink/burnrate/pull/76))

## [0.2.5](https://github.com/jamesbrink/burnrate/compare/v0.2.4...v0.2.5) - 2026-12-13

### Fixed

- *(deps)* update scriber to 0.18.1 ([#74](https://github.com/jamesbrink/burnrate/pull/74))

## [0.2.4](https://github.com/jamesbrink/burnrate/compare/v0.2.3...v0.2.4) - 2026-12-13

### Added

- *(agent)* add JSON CLI, Agent Skill installer, live IPC, and optional MCP server ([#72](https://github.com/jamesbrink/burnrate/pull/72))

## [0.2.3](https://github.com/jamesbrink/burnrate/compare/v0.2.2...v0.2.3) - 2026-12-13

### Added

- *(updater)* automatic in-app self-update, atomic swap, and seamless reload ([#70](https://github.com/jamesbrink/burnrate/pull/70))

### Other

- *(ci)* speed up CI/CD by 75%+, upgrade all GitHub Actions, drop Codecov, and tighten tests ([#68](https://github.com/jamesbrink/burnrate/pull/68))

## [0.2.2](https://github.com/jamesbrink/burnrate/compare/v0.2.1...v0.2.2) - 2026-12-12

### Fixed

- *(ui)* native light/dark sliders, macOS titlebar chrome & HUD Dashboard button ([#66](https://github.com/jamesbrink/burnrate/pull/66))

## [0.2.0](https://github.com/jamesbrink/burnrate/compare/v0.1.17...v0.2.0) - 2026-12-11

> **Upgrading from `v0.1.x`:** `v0.2.0` replaces Tauri 2 + WebView with a native pure-Rust `egui` binary. Existing `v0.1.x` macOS installs should download the `v0.2.0` `.dmg` once manually; your SQLite database, accounts, and Keychain credentials migrate automatically (schema v1–v5 → v6).

### Added

- **Pure-Rust egui rewrite (`v0.2.0`)**: Replaced Tauri 2 + React WebView with native `eframe 0.38` + `egui 0.38` + `wgpu`, native OS typography (SF Pro on macOS), WCAG AAA/AA-verified Obsidian Ember Dark & Clean Slate Light themes, and real brand icons for all 18 providers.
- **11 new providers & local harnesses**: Google Antigravity (`agy`), DeepSeek, Anthropic Admin API, OpenAI Admin API, plus `scriber 0.17` local harness tracking across all 21 local coding-agent harnesses (Gemini CLI, Pi, OMP, OpenCode, Cline, Roo Code, OpenClaw, Antigravity, Cursor, Goose, Zed, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, Claude Code, Codex, and Copilot) with prompt-cache hit rates, outlier-resistant `p50` turn duration, canonical git worktree rollups, and cross-harness tool capabilities.
- **Claude long-lived token & Codex device auth**: Support for `claude setup-token` (`sk-ant-oat01-...`) and `codex login --device-auth`.
- **AWS Cost Safety controls**: `Manual Only` safe default, persistent SQLite snapshot cache across restarts (schema v6), atomic per-page monthly Cost Explorer request cap reservation (default 60 req/mo = `$0.60`), and live monthly cost estimator for custom schedules (`30m`..`7d`).
- **Desktop threshold & error notifications**: Global master toggle + per-account, per-quota threshold sliders (`5-hour`, `Weekly`, `Credits`, `Monthly Budget`) with reset-window deduplication; native macOS `UNUserNotificationCenter` with Burnrate app icon and click-to-open account routing, plus Linux `notify-send --icon`.
- **Optional updater controls (#58)**: Added `auto_check_updates` toggle in Settings, `BURNRATE_NO_UPDATE_CHECK=1` env var, and compile-time `updater` Cargo feature (`--no-default-features` strips all update-checking code).
- **Live menu-bar readout & desktop polish**: Configurable menu-bar display (`Icon Only`, `Status Badge`, `Worst Quota %`), transparent rounded non-activating HUD popover, dedicated Account Detail & Insights page, drag-and-drop card/row reordering, Open at Login, true Hide Dock icon mode on macOS, Apple HIG dialogs, keyboard shortcuts (`⌘1–4`, `⌘N`, `⌘F`, `⌘R`, `⌘,`), and headless egui layout regression tests.

## [0.1.17](https://github.com/jamesbrink/burnrate/compare/v0.1.16...v0.1.17) - 2026-09-18

### Added

- *(nous)* monitor Portal credit balances from Hermes login ([#55](https://github.com/jamesbrink/burnrate/pull/55))

### Fixed

- *(nous)* allow-list Portal host in CSP and replace credential expect ([#57](https://github.com/jamesbrink/burnrate/pull/57))

## [0.1.16](https://github.com/jamesbrink/burnrate/compare/v0.1.15...v0.1.16) - 2026-08-27

### Fixed

- *(aws)* prevent billable five-minute Cost Explorer polling ([#53](https://github.com/jamesbrink/burnrate/pull/53))

## [0.1.15](https://github.com/jamesbrink/burnrate/compare/v0.1.14...v0.1.15) - 2026-06-19

### Added

- add Linux desktop support ([#49](https://github.com/jamesbrink/burnrate/pull/49))

## [0.1.14](https://github.com/jamesbrink/burnrate/compare/v0.1.13...v0.1.14) - 2026-06-13

### Fixed

- *(prefs)* responsive layout, native scroll feel, standard button proportions ([#47](https://github.com/jamesbrink/burnrate/pull/47))

## [0.1.13](https://github.com/jamesbrink/burnrate/compare/v0.1.12...v0.1.13) - 2026-06-12

### Added

- *(prefs)* modal account wizard replacing the always-visible dual-purpose form ([#46](https://github.com/jamesbrink/burnrate/pull/46))
- *(tray)* click-to-expand card drill-down replacing the accounts list ([#45](https://github.com/jamesbrink/burnrate/pull/45))

### Fixed

- *(ui)* suppress WebKit context menu, selection polish, Esc dismisses tray ([#44](https://github.com/jamesbrink/burnrate/pull/44))
- *(startup)* surface fatal init errors in a native alert instead of dying silently ([#42](https://github.com/jamesbrink/burnrate/pull/42))

## [0.1.12](https://github.com/jamesbrink/burnrate/compare/v0.1.11...v0.1.12) - 2026-06-12

### Added

- claudex-powered local usage insights and GitHub Copilot provider ([#39](https://github.com/jamesbrink/burnrate/pull/39))

### Other

- *(install)* cover the GCC-as-cc compile failure for cargo install on macOS ([#41](https://github.com/jamesbrink/burnrate/pull/41))

## [0.1.11](https://github.com/jamesbrink/burnrate/compare/v0.1.10...v0.1.11) - 2026-06-11

### Added

- *(updater)* system notification for background-found updates and a manual-check result dialog ([#37](https://github.com/jamesbrink/burnrate/pull/37))

## [0.1.10](https://github.com/jamesbrink/burnrate/compare/v0.1.9...v0.1.10) - 2026-06-11

### Fixed

- *(claude)* auto-refresh OAuth tokens for managed secondary accounts ([#35](https://github.com/jamesbrink/burnrate/pull/35))

## [0.1.9](https://github.com/jamesbrink/burnrate/compare/v0.1.8...v0.1.9) - 2026-06-10

### Other

- *(install)* correct iconv-fix claims to match cargo's real config behavior ([#33](https://github.com/jamesbrink/burnrate/pull/33))

## [0.1.8](https://github.com/jamesbrink/burnrate/compare/v0.1.7...v0.1.8) - 2026-06-10

### Fixed

- *(install)* ship cargo config pinning Apple cc so cargo install works with non-Apple cc in PATH ([#32](https://github.com/jamesbrink/burnrate/pull/32))

### Other

- VitePress docs site on GitHub Pages, README cleanup, AGENTS.md sync ([#30](https://github.com/jamesbrink/burnrate/pull/30))

## [0.1.7](https://github.com/jamesbrink/burnrate/compare/v0.1.6...v0.1.7) - 2026-06-09

### Fixed

- *(auth)* isolate secondary sign-ins, harden credential teardown, and strip inherited credential env vars ([#28](https://github.com/jamesbrink/burnrate/pull/28))

## [0.1.6](https://github.com/jamesbrink/burnrate/compare/v0.1.5...v0.1.6) - 2026-06-05

### Added

- *(storage)* migrate config to sqlite
- *(tray)* adapt popover height to screen space

### Fixed

- *(config)* preserve valid config on schema errors

## [0.1.5](https://github.com/jamesbrink/burnrate/compare/v0.1.4...v0.1.5) - 2026-06-03

### Added

- *(aws)* add Cost Explorer usage provider

## [0.1.4](https://github.com/jamesbrink/burnrate/compare/v0.1.3...v0.1.4) - 2026-06-03

### Fixed

- *(login)* repair Claude Code sign-in flow ([#18](https://github.com/jamesbrink/burnrate/pull/18))

## [0.1.3](https://github.com/jamesbrink/burnrate/compare/v0.1.2...v0.1.3) - 2026-06-03

### Added

- in-app auto-updates (stable/nightly) + tray settings gear ([#16](https://github.com/jamesbrink/burnrate/pull/16))

## [0.1.2](https://github.com/jamesbrink/burnrate/compare/v0.1.1...v0.1.2) - 2026-06-03

### Added

- multi-account login for Claude Code & Codex (email, drag-reorder) ([#13](https://github.com/jamesbrink/burnrate/pull/13))

## [0.1.1](https://github.com/jamesbrink/burnrate/compare/v0.1.0...v0.1.1) - 2026-06-03

### Added

- *(provider)* add Runpod monitoring
- native macOS tray popover + Preferences light/dark, multi-monitor & dev fixes ([#10](https://github.com/jamesbrink/burnrate/pull/10))
