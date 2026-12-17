# Copilot review instructions

Burnrate is a native **pure-Rust egui** (`eframe 0.38` + `egui 0.38` + `wgpu`) desktop and menu-bar monitor for 18 AI coding harnesses, direct APIs, cloud billing, and `scriber 0.18.2` local session insights across 21 harnesses. The released app lives in `src/`, the native preview in `examples/preview/` and the independent VitePress site in `website/`. See `AGENTS.md` for the full architecture map.

When reviewing a pull request, prioritize the following.

## Secrets and storage

- Flag any secret (API key, OAuth token, credential) written to a tracked file, log, error message, or snapshot. Secrets belong in the OS keyring (default) or, only when explicitly selected, an account's plaintext field.
- `AccountView` must never expose a raw secret — it reports `has_secret` instead.
- SQLite persistence (`src/storage.rs`, WAL + `0600` file / `0700` dir permissions on Unix) must migrate cleanly from prior schema versions and keep `rusqlite = "=0.39.0"` aligned with `scriber 0.18.2`.

## AWS cost safety & network

- AWS Cost Explorer must default to a 24-hour interval, persist cached snapshots across restarts, never poll on global `Refresh`, and enforce the monthly API request cap before every paginated `GetCostAndUsage` request.
- Provider HTTP calls must time out and map failures to an error snapshot rather than panicking. Reserve `.expect()`/`.unwrap()` for locks and genuine invariants, never for parsed JSON or network responses.
- Endpoint overrides must stay HTTPS-only except for localhost.
- Spawned provider CLIs must strip `providers::CREDENTIAL_ENV_OVERRIDES`.

## Boundaries, UI & tests

- Respect module ownership: provider fetch/parse in `src/providers/`, SQLite in `src/storage.rs`, secrets in `src/key_store.rs`, notifications in `src/notifications.rs`, tray/macOS AppKit in `src/tray.rs`, egui views in `src/ui/`.
- UI changes must pass strict WCAG contrast checks (`src/ui/theme.rs`) and headless multi-viewport zero-overlap / zero-overflow tests (`src/ui/layout_tests.rs`).
- Never block the egui UI thread with `runtime.block_on(...)` for network or CLI subprocess work.
- Behavioral changes should add or update focused unit/layout tests and pass `./scripts/check` and `./scripts/test`.
- Use Conventional Commit style (`feat(scope):`, `fix(scope):`, `docs(scope):`).
