# Burnrate issue log

| Area | Finding | Status |
| --- | --- | --- |
| Scriber 0.18.1 | An absent cache-write counter and an explicit zero both become zero in the index. | Fixed in [Scriber 0.18.2](https://github.com/utensils/scriber/pull/116). Burnrate reads coverage from the index and marks partial and legacy totals. |
| Scriber legacy usage | Earlier indexes can retain duplicate counts. A reparse with lower totals fails the compatibility check and used to be retried on every sync. | Fixed in [Scriber 0.18.3](https://github.com/utensils/scriber/pull/119) ([#118](https://github.com/utensils/scriber/issues/118)): each unchanged transcript is backfilled at most once. Keep history intact and show unknown coverage. Avoid rebuilding. |
| Codex | The investigated token-count stream explicitly recorded zero writes. Deduplicated totals agree with Scriber. The separate usage stream can have different totals. | Verified. Keep the streams separate and label recorded values. Server-side cache creation cannot be inferred. |
| Antigravity | The sampled records contain reads without writes. | Use the same coverage checks as every other provider. Omitted counters show “Not reported”. |
| Claude | The sampled records contain both reads and writes and match Scriber after deduplication. | Verified. |
| Accounts | Clearing an AWS profile or budget could silently retain it across IPC. Adding the singleton Nous account could reset its settings. | Fixed in the native editor and shared state layer. |
| Account edits | A new account draft could overwrite an existing Nous account. | Fixed. Check the singleton inside the configuration transaction. |
| Preferences | An in-flight history load could restore insights after disabling them. | Fixed. |
| Subscription | An unverified login could inherit a cached Antigravity tier. | Fixed. Require the current CLI identity. |
| Insights | Crossing between projects and models changed the scope without showing the path. | Keep the selected project or model by default. Use the scope switch to see all, and clickable ancestors to return. |
| Insights startup | The chart said history was unavailable until the first sync finished. | Fixed. Read saved history immediately, indicate sync, and preserve the last chart on a failed read. |
