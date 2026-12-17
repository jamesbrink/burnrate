# Codex

Burnrate reads your plan and available quota windows from the Codex app server. Each window has its own limit and reset time. Some accounts also report separate limits for Spark.

In the **design preview**, open a Codex account to see any banked resets the provider reports. A missing count means Burnrate has no confirmed balance.

<AppScreen name="quota" alt="Preview with sample Codex plan, quota windows and banked resets." />

## Requirements

- The `codex` CLI installed and signed in.

Accounts are auto-detected from `CODEX_HOME` / `~/.codex`. The account
email comes from the local `auth.json` identity token.

## Multiple accounts & device auth

Additional accounts can be added from **Accounts → + Add Account → Codex**:

- **Sign in with browser** — runs `codex login` under an isolated per-account `CODEX_HOME`, keeping your terminal `~/.codex` untouched.
- **Device Auth (`--device-auth`)** — runs `codex login --device-auth` and presents a one-click copyable device code and verification URL inside Burnrate's native Sign-in dialog.
- **Manual access token** — paste an existing token stored in the OS keyring.

## Notes

- If the `codex` binary lives somewhere unusual, set `BURNRATE_CODEX_BIN`.
- Inherited credential env vars (e.g. `OPENAI_API_KEY`) are stripped from
  spawned CLIs so they can't shadow the signed-in account.
