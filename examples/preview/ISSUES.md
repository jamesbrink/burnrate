# Burnrate preview issue log

| Area | Finding | Status |
| --- | --- | --- |
| Scriber 0.18 | An absent cache-write counter and an explicit zero both become zero in the index. | [Scriber PR #116](https://github.com/utensils/scriber/pull/116) adds `cache_write_coverage`. Preserve presence on new records and treat legacy data as unknown where necessary. |
| Codex | The investigated token-count stream explicitly recorded zero writes. Deduplicated totals agree with Scriber. The separate usage stream can have different totals. | Verified. Keep the streams separate and label recorded values. Server-side cache creation cannot be inferred. |
| Antigravity | The sampled records contain reads without writes. | Show an unavailable state for a zero Antigravity-only total pending upstream presence metadata. Preserve positive counts. |
| Claude | The sampled records contain both reads and writes and match Scriber after deduplication. | Verified. |
| Accounts | Clearing an AWS profile or budget could silently retain it across IPC. Adding the singleton Nous account could reset its settings. | Fixed in the preview and bundled CLI. |
| Account edits | A failed status reload after a successful mutation could prompt a duplicate submission. | Fixed. Only the read is retried. |
| Preferences | An in-flight history load could restore insights after disabling them. | Fixed. |
| Subscription | An unverified login could inherit a cached Antigravity tier. | Fixed. Require the current CLI identity. |
| Insights | Crossing between projects and models changed the scope without showing the path. | Keep the selected project or model by default. Use the scope switch to see all, and clickable ancestors to return. |
