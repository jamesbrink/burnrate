---
applyTo: "src/**/*.rs"
---

# Rust backend review

Rust 2024 edition (MSRV 1.95), pure-Rust egui + Tokio + rusqlite. Review changes under `src/` with these priorities.

## Robustness

- Provider `fetch()` paths must never panic on external input. Map errors to an error snapshot (`error_snapshot`) instead. Avoid `.unwrap()`/`.expect()` on parsed JSON, HTTP responses, timestamps, or env vars; reserve them for lock acquisition and documented invariants.
- Parse provider JSON defensively through the shared helpers in `providers/mod.rs`. Normalize provider quirks explicitly (e.g., Codex reset timestamps in seconds or milliseconds).
- On macOS, guard `UNUserNotificationCenter` calls behind `is_macos_app_bundle()` so unbundled CLI invocations and tests never trigger an Objective-C exception.

## Security, AWS safety & persistence

- Never log, serialize into SQLite unencrypted unless opted in, or embed in an error/snapshot any secret. Keyring is the default; plaintext is opt-in per account only.
- Preserve SQLite `0600` file / `0700` dir permissions on Unix and forward schema migrations in `src/storage.rs`. Keep `rusqlite = "=0.39.0"` aligned with `claudex 0.16`.
- Endpoint validation must remain HTTPS-only except for localhost.
- Preserve AWS Cost Safety invariants: `RefreshPolicy::ManualOnly` default, persisted snapshot cache across restarts, free-only global refresh, and per-page monthly request cap enforcement.

## Concurrency & tests

- `dashboard()` fans out per-account fetches concurrently; keep result ordering stable and isolate one account's failure from the others.
- Add or update focused tests using `wiremock` for HTTP, `tempfile` for filesystem fixtures, and `src/ui/layout_tests.rs` for UI layout regressions.
