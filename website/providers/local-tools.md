# Local tools

Burnrate uses [Scriber](/guide/local-insights) to read local session history and estimate usage at API rates. Run a session, then choose **Accounts → Detect Local**. Select the account to check usage or set a monthly budget. These accounts share history by provider and need no billing API key.

## Gemini CLI

Use Gemini CLI once to create its local settings or session history. Burnrate looks under `~/.gemini/` for `tmp`, `settings.json` or `google_accounts.json`.

## Pi

Save a Pi session under `~/.pi/agent/sessions`. Detection skips empty session directories.

## OMP

Oh My Pi keeps its own history in `~/.omp/agent/sessions`. Save a session there before running detection.

## OpenCode

Burnrate checks for `opencode.db` or the `storage` directory under `$XDG_DATA_HOME/opencode` and `~/.local/share/opencode`.

## Cline

Look for the session directory at `~/.cline/data/sessions`. Start a task in Cline if it is missing.

## Roo Code

Open a task in the editor with Roo Code installed. Burnrate looks for `rooveterinaryinc.roo-cline/tasks` in the editor’s global storage.

## OpenClaw

Burnrate looks for agents under `~/.openclaw/agents`. If you moved the state directory, make sure Burnrate can see `OPENCLAW_STATE_DIR`.
