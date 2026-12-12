# Local insights

Quota buckets tell you what a vendor says **remains**; local insights show
what your local coding agents actually **consumed**. Burnrate embeds
[claudex 0.16](https://utensils.io/claudex/) to index all **11 local session sources** —
Claude Code, Codex, GitHub Copilot (CLI & VS Code), Gemini CLI, Pi, OMP, OpenCode,
Cline, Roo Code, and OpenClaw — and surfaces API-equivalent spend across the app:

- **Quick HUD** — a compact 3-column Local Burn strip (`Today`, `This Month`, `Projected / mo`) plus per-provider summaries in expanded account drawers.
- **Local Insights tab (`⌘2`)** — aggregate KPIs, an interactive 14-day daily burn bar chart with Y-axis scale and hover tooltips, and per-provider cards showing Top Models and Top Projects.
- **Account Detail page** — per-provider local burn, 14-day chart, top models, and top projects right alongside live quota meters.

## How it works

claudex maintains a SQLite index at `~/.claudex/index.db` (`CLAUDEX_DIR`
overrides it), shared safely with the [claudex
CLI](https://github.com/utensils/claudex) if you use it. Collection always
runs off the dashboard path: quota cards render immediately and insights
hydrate when ready. The **first** collection on a machine with a large
session history builds the entire index and can take a few minutes; after
that it's incremental and cheap.

Costs are **API-equivalent estimates** computed from token counts — useful for
trends and proportions, not your invoice (subscription plans don't bill
per token). Local history can't be split between multiple accounts of the
same provider, so insights are per **provider**, and the UI labels them as
shared when several accounts exist.

## Turning it off

Disable **Settings → Enable Local Insights** (or toggle it directly on the **Local Insights** tab) and Burnrate immediately clears cached local burn metrics and stops reading session logs. Headless inspection is available via:

```sh
burnrate debug insights
```
