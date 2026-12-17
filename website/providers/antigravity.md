# Antigravity

Burnrate reads Gemini and third-party model quotas from the active Antigravity CLI login.

1. Install the `agy` CLI and sign in with `agy login`.
2. Run `agy login --status` to confirm the active account.
3. In Burnrate, open **Accounts → Detect Local** and select Antigravity.

If a quota is missing, check which windows `agy usage --json` reports. The preview checks the active account’s plan on an explicit quota refresh. If the CLI cannot confirm the identity or tier, the plan stays unavailable.
