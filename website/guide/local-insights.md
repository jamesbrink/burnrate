# Local insights

Use **Insights** to see which projects and models account for your usage. Burnrate reads 21 local session sources through [Scriber](https://utensils.io/scriber/). The dollar amounts estimate what the tokens would cost at API rates. Your subscription bill can be different.

Local history is grouped by provider. If you use two accounts with the same provider, they share one history.

## Explore the design preview

1. Choose **7 days**, **14 days** or **All time**. Drag across the chart to zoom in on a date range.
2. Select a provider to narrow the results. Open a **project** to see its models and worktrees, or a **model** to find the projects that used it.
3. Follow the path at the top to go back. When you open a model within a project, choose **All projects** to broaden the comparison.

<AppScreen name="insights" alt="Preview showing sample provider trends, a range selector and project rankings." />

<AppScreen name="project" alt="Preview showing sample daily project usage and the share attributed to each model." />

**Input**, **output**, **cache reads** and **cache writes** come from local session records. The preview uses Scriber’s coverage data to distinguish cache writes.

| Display | Meaning |
| --- | --- |
| `0` | The selected records explicitly report zero writes. |
| **Not reported** | The source omitted the counter. |
| **Unknown** | Older records lack coverage data. |
| `≥` or **0 (partial)** | Only part of the selection has a known count. |

A recorded zero alone cannot tell you whether the provider created a cache entry.

## How it works

The release shows a 14-day chart, top projects and models, cache hit rate and median turn duration. Scriber maintains a local SQLite index at `~/.scriber/index.db`. Set `SCRIBER_DIR` to use a different directory. The [Scriber CLI](https://github.com/utensils/scriber) shares the index, pricing overrides and project rules.

Indexing runs in the background. The first scan can take several minutes for a large history. Later scans pick up changes.

## Turning it off

Disable **Enable Local Insights** in Settings to stop background scans and hide local analytics. Local accounts and Copilot accounts using the local fallback still read their own logs. Disable those separately in **Accounts** if needed.
