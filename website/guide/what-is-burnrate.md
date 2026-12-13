# What is Burnrate?

Burnrate is a native desktop and menu-bar usage monitor for AI coding harnesses, direct APIs, and cloud spend across **18 providers**:

- **Quota Harnesses** — **Claude Code** (5-hour, weekly, model-specific OAuth buckets + long-lived `claude setup-token`), **Codex** (app-server rate limits + `--device-auth`), **Google Antigravity (`agy`)**, **GitHub Copilot**, and **Nous Portal (Hermes)**.
- **Cloud & Direct APIs** — **AWS Cost Explorer** (Daily default, persistent cache, hard monthly request cap), **OpenRouter**, **Runpod**, **DeepSeek**, **Anthropic Admin API**, and **OpenAI Admin API**.
- **Local Agent Harnesses (`scriber 0.18`)** — **Gemini CLI**, **Pi**, **OMP**, **OpenCode**, **Cline**, **Roo Code**, and **OpenClaw** (plus local session insights for **Claude Code**, **Codex**, **Antigravity**, **Copilot**, and 9 additional Tier-A harnesses including **Cursor**, **Goose**, **Zed**, **Kilo Code**, **Factory Droid**, **Kiro**, **Mistral Vibe**, **Crush**, and **OpenHands** — 21 harnesses total).

Built 100% in **pure Rust with egui (`eframe 0.38` + `wgpu`)** — zero WebView, zero Node.js runtime — and shipped as native macOS `.dmg` bundles, Linux binaries/Nix packages, and a `cargo install`-able crate.

## How it works

- Left-click the menu-bar / tray icon to toggle a crisp, non-activating **Quick HUD** popover with live meters, reset countdowns, and expandable account drawers; right-click for Dashboard, Refresh, Check for Updates, and Quit.
- Optional **Menu Bar Indicator** (`Icon Only`, `Status Badge`, or `Worst Quota %`) keeps your worst quota or alert count visible directly in the macOS menu bar.
- Free providers refresh on your configurable schedule (default 5 minutes); **AWS Cost Explorer** accounts default to **Daily (24h)**, persist cached snapshots in SQLite across restarts, and never re-poll on global Refresh.
- Installed local harnesses and environment API keys are auto-discovered across macOS and Linux. Additional accounts sign in via browser OAuth, Codex device auth, long-lived tokens, or OS-keyring-stored API keys.
- **Desktop Notifications** alert you per account and per quota type (e.g. 80% of 5-hour or Weekly) or on session expiry — using native macOS `UNUserNotificationCenter` (click any alert to jump straight to that account) and Linux `notify-send`.
- **Agent Integration & CLI**: Optional 1-click [`agentskills.io`](https://agentskills.io) `SKILL.md` installer for Claude Code, Codex, Gemini CLI, Antigravity, Cursor, OpenCode, Pi, OMP, and Copilot, a JSON-first `burnrate` CLI synced live with the running GUI over local IPC, and an optional `burnrate mcp` stdio server.
- Runs cleanly in menu-bar-only mode (**Hide Dock icon** on macOS) and supports **Open at Login**.

## Next steps

- [Install Burnrate](/guide/installation)
- [Add your accounts](/guide/getting-started)
- [Expose Burnrate to AI agents & CLI](/guide/agent-integration)
- [Provider specifics](/providers/claude-code)
