---
applyTo: "src/ui/**/*.rs"
---

# Native egui UI review

Pure-Rust `egui 0.38` + `eframe 0.38` + `wgpu` interface under `src/ui/`. Review changes with these priorities.

## Layout, contrast & ergonomics

- All views must render with zero overlapping text and zero horizontal overflow across narrow (`460px`–`640px`), standard (`820px`–`1040px`), dark, and light viewports (enforced by `src/ui/layout_tests.rs`).
- All semantic colors and pills must pass `src/ui/theme.rs::tests::dark_and_light_palettes_meet_wcag_aa_contrast`.
- Remember that `egui::containers::Sides::new().shrink_left()` lays out its right slot in right-to-left order: add right-slot controls rightmost-first so buttons read naturally left-to-right (e.g., Apple HIG dialog footers: `[Remove]` left, `[Cancel] [Save]` right).
- Bounded quota progress bars must follow the unified **usage consumed** direction (`0%` empty → `100%` full/exhausted) via `format::bucket_bar_fraction`.
- Keep concise user-facing error summaries on Dashboard/HUD/Accounts rows (`format::concise_error`), reserving raw technical diagnostics for expanded HUD drawers, Account Detail, and Edit Account.

## Async & multi-viewport hygiene

- Never call `runtime.block_on(...)` inside `BurnrateApp::ui` or `logic` — spawn async work on `self.runtime` and send `BackendEvent` back through `event_tx` + `wake_ui()`.
- Keep `BurnrateApp::clear_color` transparent so borderless rounded viewports (`hud.rs`) never show opaque black backing corners.
- Keep `HudAction`, `DashboardAction`, `AccountsAction`, `DetailAction`, and `SettingsAction` pure action enums returned by stateless view functions.
