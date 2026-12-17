# Burnrate contributor guide

Edit `AGENTS.md` directly. Keep `CLAUDE.md` as a symlink to it.

- Work on a topic branch such as `feat/…`, `fix/…`, `chore/…` or `docs/…`. Keep `main` clean.
- Use conventional commits with a meaningful scope, such as `fix(tray): dismiss the menu on a second click`.
- Keep the [README](README.md) focused on getting started. Put detailed instructions in `website/guide/` and provider notes in `website/providers/`.

## Choose the right surface

| Path | Purpose | Run |
| --- | --- | --- |
| `src/` | Native macOS and Linux app, tray, CLI and MCP server | `./scripts/dev` |
| `examples/preview/` | Separate design preview using the bundled CLI and local history | `./scripts/preview --show` |
| `website/` | VitePress and Vue documentation site | `cd website && npm ci && npm run dev` |

The desktop app uses Rust 2024 (MSRV 1.95), egui/eframe 0.38 and wgpu. Node is only needed for the website. Use `nix develop` for the optional dev shell.

## Native app

Paths below are relative to `src/`.

| Area | Where to work |
| --- | --- |
| Startup | `main.rs` dispatches CLI commands before starting Tokio and eframe. Preserve LaunchServices arguments and native startup errors. |
| Automation | `agent_api.rs` serves `cli.rs`, `ipc.rs` and `mcp.rs`. See `debug.rs` for diagnostics and `agent_skill.rs` for the CLI link and skill installer. |
| State | `models.rs` defines settings, policies and snapshots. `state.rs` coordinates detection, account changes, refreshes, sign-in and insights independently of the UI. |
| Providers | `providers/mod.rs` manages 18 providers, discovery, schedules and caching. Keep parsing in each provider module, interactive auth in `providers/login.rs` and secrets in `key_store.rs`. |
| Insights | `insights.rs` aggregates 21 local sources in the background. Group by provider and canonical project across worktrees. Label costs as estimated API equivalents. Never attribute shared history to one account. |
| Views | `ui/mod.rs` owns the dashboard, HUD and native dialogs. Reuse the theme, icons, formatters and widgets under `ui/`. |
| OS integration | `tray.rs` handles the menu bar, Dock policy and Linux ksni tray. `autostart.rs` manages login items. Preserve startup seeding, hysteresis, reset deduplication and error cooldowns in `notifications.rs`. |
| Updates | Preserve the download allowlist, checksums, macOS signature and team checks, Linux ELF architecture validation and rollback in `updater.rs`. |

## Design preview

The preview requires an existing schema v7 database. It reads `status --cached` and updates Scriber history. Account and settings edits go through the bundled CLI and **change the shared installation**. Use isolated `BURNRATE_CONFIG_DIR` and `SCRIBER_DIR` fixtures for testing. Pass secrets through stdin.

- `main.rs`, `dropdown.rs`, `accounts.rs` and `manage.rs` handle navigation, tray, quotas, account edits and settings. Keep the title bar opaque and use the Burnrate app and tray icons. On macOS, preserve the preview bundle ID and stable signing identity across builds to reduce repeated folder prompts.
- `history.rs`, `chart.rs` and `brush.rs` own date ranges and provider colors. Keep daily totals, deduplication and undated sessions consistent with `explore_data.rs`. In `explore.rs` and `breakdown.rs`, preserve filters and the return path when crossing between projects and models. See the [issue log](examples/preview/ISSUES.md) for cache-write coverage.
- Keep `keyboard.rs`, its F1 help and the [shortcut guide](website/guide/getting-started.md) aligned. Use Command/Ctrl+1–4 in the release and Command/Ctrl+1–5 in the preview. Verify Tab, arrows, activation, Escape and text editing. Command-W and Command-Q hide the dashboard while the tray stays available. A second tray click dismisses the dropdown.

## Invariants

- **AWS** · Default to a 24-hour interval. Cache snapshots across restarts. Global refresh skips billable Cost Explorer calls. Only a scheduled fetch or explicit account fetch may poll. Enforce the monthly cap (default 60) before each page, including pagination.
- **Storage** · `config.rs` and `storage.rs` use private SQLite files, WAL and schema v7. Preserve migrations and legacy import. Use `ConfigStore::update_config_atomic` with `BEGIN IMMEDIATE`. Keep keyring I/O and discovery outside write locks. Synchronize external changes via `PRAGMA data_version` under the config lock.
- **Dependencies** · Move Scriber and the exact `rusqlite` pin together. Scriber 0.18.1 uses `rusqlite =0.39.0`. Conflicting versions cannot link `libsqlite3-sys`. Keep the packaged Darwin linker at `/usr/bin/cc` in `.cargo/config.toml` and let Nix override it.
- **Credentials** · Use the OS keyring by default, plaintext only by explicit opt-in. Preserve isolated managed CLI directories, strip `CREDENTIAL_ENV_OVERRIDES` from provider subprocesses and redact data through `AccountView`. Never log credentials.
- **IPC and MCP** · Keep the Unix socket at mode `0600`, verify peer UIDs on both sides and bound concurrency. Fall back to direct state only before connection. Never replay a request after a connected failure. Reject MCP `endpointOverride`, arbitrary `secretEnv` and a zero `awsMonthlyRequestCap`.
- **HUD sizing** · Derive the scroll ceiling from `max_hud_height` and natural height from `scroll_out.content_size.y`. Using available height creates resize feedback. Keep the expand/collapse regression in `src/ui/layout_tests.rs` passing.

## Verification

| Scope | Checks |
| --- | --- |
| Rust | `./scripts/check` and `cargo test --locked --all-targets` |
| Without updater | `cargo clippy --all-targets --no-default-features -- -D warnings` and `cargo test --no-default-features` |
| UI | Check dark and light themes, minimum window size, tray toggling, keyboard navigation and detail dismissal |
| Packaging | `cargo package --allow-dirty`, `nix flake check`, `./scripts/build-app` and macOS `./scripts/package-dmg` as applicable |
| Website | From `website/` run `npm ci`, `npm audit` and `npm run build`. CI uses Node 22. Test navigation, search and the screenshot tour on desktop and mobile. |

The site lives at `/burnrate/`. Use `withBase` for public assets in Vue. Keep paired dark and light WebP captures in `website/public/screens/`, use sample data and identify preview screenshots clearly. Refresh the README and social card with the tour. Preserve the Vite override in `package.json` until VitePress resolves to a patched version on its own.
