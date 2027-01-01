# Local insights

Use **Insights** to see which projects and models account for your usage. Burnrate reads 24 local session sources through [Scriber](https://utensils.io/scriber/). The dollar amounts estimate what the tokens would cost at API rates. Your subscription bill can be different.

Local history is grouped by provider. If you use two accounts with the same provider, they share one history.

## Explore usage

1. Choose **7 days**, **14 days** or **All time**. Drag across the chart to zoom in on a date range.
2. Select a provider to narrow the results. Open a **project** to see its models and worktrees, or a **model** to find the projects that used it.
3. Follow the path at the top to go back. When you open a model within a project, choose **All projects** to broaden the comparison.

<AppScreen name="insights" alt="Sample provider trends, a range selector and project rankings." />

<AppScreen name="project" alt="Sample daily project usage and the share attributed to each model." />

**Input**, **output**, **cache reads** and **cache writes** come from local session records. Burnrate uses Scriber’s coverage data to distinguish cache writes.

| Display | Meaning |
| --- | --- |
| `0` | The selected records explicitly report zero writes. |
| **Not reported** | The source omitted the counter. |
| **Unknown** | Older records lack coverage data. |
| `≥` or **0 (partial)** | Only part of the selection has a known count. |

A recorded zero alone cannot tell you whether the provider created a cache entry.

## Multi-host insights

When you configure SSH remotes in `~/.scriber/remotes.json` (Scriber 0.20+), Burnrate keeps both local transcripts and `auto_sync: true` remotes synced in the background on your configured interval (10 minutes by default).

- Switch the Insights side panel between **Providers** and **Hosts** to compare spend across machines or filter the chart, token totals, projects, models, tools and sessions to one host.
- Open any project or model to inspect its **Hosts** breakdown alongside providers and worktrees.
- Toggle **Sync remote hosts** in **Settings → General** (or pass `--sync-remotes false` via the CLI) to keep Burnrate local-only without editing `remotes.json`.

## How it works

The release shows a 14-day chart, top projects and models, cache hit rate and median turn duration. Scriber maintains a local SQLite index at `~/.scriber/index.db` (covering active and archived sessions such as `~/.codex/sessions/` and `~/.codex/archived_sessions/`). Set `SCRIBER_DIR` to use a different directory. The [Scriber CLI](https://github.com/utensils/scriber) shares the index, pricing overrides, project rules and `remotes.json`.

> **Aider sessions:** By default Scriber checks `~/.aider.chat.history.md` so it never walks your entire home directory. Because Aider writes `.aider.chat.history.md` inside each repository, add your project directories under `providers.aider.session_dirs` in `~/.scriber/config.json` to index repo-local Aider history from the desktop app.

> **Schema v15 & Scriber 0.25 compatibility:** Scriber 0.25+ upgrades `~/.scriber/index.db` in place to Schema v15 (one-way), adding reversible `config.json` `projects` overrides, non-destructive cross-host session deduplication, and `sudo_user` / `remote_home` / absolute `extra_dirs` support in `~/.scriber/remotes.json`. Scriber 0.23+ derives API-rate cost estimates for OpenCode, Kilo Code, and Continue sessions logged with `cost: 0` on recognized paid cloud models, and Scriber 0.24+ expands those cloud namespaces, repairs retained and merged OpenCode and database-backed Kilo rows, and honors custom `pricing_overrides` while keeping GitHub Copilot and self-hosted namespaces at `$0` unless overridden. Older Burnrate builds (≤0.2.19) or older `scriber` CLI releases (≤0.24) cannot open a v15 index — keep Burnrate and `scriber-cli` on `0.25+` together if you share the same database.

Indexing runs in the background on your configured interval even while Burnrate lives in the menu bar. The first scan can take several minutes for a large history. Later scans pick up changes incrementally.

## Turning it off

Disable **Enable Local Insights** in Settings to stop background scans and hide local analytics. Local accounts and Copilot accounts using the local fallback still read their own logs. Disable those separately in **Accounts** if needed.
