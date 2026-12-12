# Claude Code

Burnrate reads the same subscription windows the provider enforces: the
**5-hour** bucket, the **weekly** bucket, and model-specific buckets (e.g.
weekly Sonnet), each with remaining percentage and reset time.

## Requirements

- The `claude` CLI installed and signed in with a first-party `claude.ai`
  OAuth login.
- An active subscription — API-key (inference-only) auth has no
  subscription quota to report.

Accounts are auto-detected from `~/.claude`. Burnrate validates auth with
`claude auth status`, which also yields the account email shown in the UI.

## Multiple accounts & long-lived tokens

Additional accounts can be added from **Accounts → + Add Account → Claude Code**:

- **Sign in with browser** — runs `claude auth login` in an isolated per-account config dir (`CLAUDE_CONFIG_DIR`), opens your browser, and accepts the pasted authentication code. Managed secondary accounts automatically rotate their OAuth tokens before expiry without touching your default `~/.claude` session.
- **Long-lived token (`claude setup-token`)** — paste a `sk-ant-oat01-...` token (stored in the OS keyring by default) or configure `CLAUDE_CODE_OAUTH_TOKEN`.

## Stale auth

If the login goes stale, Burnrate shows a concise **"Session expired"** status with a **Re-auth** button on the Dashboard, HUD drawer, and Account Detail page (or run `claude auth login` in a terminal for the default account).

## Notes

- If the `claude` binary lives somewhere unusual, set
  `BURNRATE_CLAUDE_BIN`.
- Inherited credential env vars (`CLAUDE_CODE_OAUTH_TOKEN`,
  `ANTHROPIC_API_KEY`) are stripped from spawned CLIs so they can't shadow
  the signed-in account.
