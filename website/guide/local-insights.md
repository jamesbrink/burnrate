# Local insights

Quota buckets tell you what a vendor says **remains**; local insights show
what your local coding agents actually **consumed**. Burnrate embeds
[scriber 0.18](https://utensils.io/scriber/) to index all **21 local session sources** —
Claude Code, Codex, Antigravity, GitHub Copilot (CLI & VS Code), Gemini CLI,
Pi, OMP, OpenCode, Cline, Roo Code, OpenClaw, Cursor, Goose, Zed, Kilo Code,
Factory Droid, Kiro, Mistral Vibe, Crush, and OpenHands — and surfaces
API-equivalent spend and efficiency metrics across the app:

- **Quick HUD** — a compact 3-column Local Burn strip (`Today`, `This Month`, `Projected / mo`) plus per-provider summaries in expanded account drawers.
- **Local Insights tab (`⌘2`)** — aggregate KPIs, an interactive 14-day daily burn bar chart with Y-axis scale and hover tooltips, prompt-cache hit rate, outlier-resistant median turn duration (`p50`), modified files & linked PR counts, cross-harness canonical tool capabilities (`shell`, `read`, `edit`, `search`, `mcp`), canonical git-first project & worktree rollups across harnesses, and per-provider cards showing Top Models and Top Projects.
- **Account Detail page** — per-provider local burn, 14-day chart, efficiency highlights, top models, and canonical worktree-rolled-up top projects right alongside live quota meters (including Antigravity).

## How it works

scriber maintains a zstd-compressed Schema v10 SQLite index at `~/.scriber/index.db`
(`SCRIBER_DIR` overrides it; legacy `~/.claudex` directories migrate automatically
with a symlink bridge), shared safely with the
[scriber CLI](https://github.com/utensils/scriber) if you use it. Custom model
pricing overrides and project rules in `~/.scriber/config.json` apply
automatically. Collection always runs off the dashboard path: quota cards render
immediately and insights hydrate when ready. The **first** collection on a
machine with a large session history builds the entire index and can take a few
minutes; after that it's incremental and fast.

Costs are **API-equivalent estimates** computed from token counts — useful for
trends and proportions, not your invoice (subscription plans don't bill
per token). Local history can't be split between multiple accounts of the
same provider, so insights are per **provider**, and the UI labels them as
shared when several accounts exist.

## Turning it off

Disable **Settings → Enable Local Insights** (or toggle it directly on the **Local Insights** tab) and Burnrate immediately hides the HUD local burn strip, clears cached local analytics, and stops background cross-harness insight scans (any explicitly enabled Local Harness or local-fallback Copilot account cards still read their own local logs until disabled in **Accounts**). Headless inspection is available via:

```sh
burnrate debug insights
```
