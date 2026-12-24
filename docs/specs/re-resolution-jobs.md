# Re-resolution jobs

Which captures can be refreshed after their first resolution, and the limits of such a run. These rules are library functions. Planned: a scheduled worker and an operator command that run them. Today the service refreshes nothing by itself, and `RATATOSKR__RE_RESOLUTION__*` is disabled by default.

## Selection

- Candidates are taken in the order `(next_resolution_at, capture_id)`.
- A capture is admitted when it is inside the recency window, its `next_resolution_at` has passed, it is not removed, and its last outcome is resolved, temporarily unavailable or resolver failed.
- Every other capture is skipped with one closed reason: `NotDue`, `TooOld`, `LocallyRemoved`, `PrivacyTerminal` (private or deleted) or `Unsupported` (unsupported or permanently unavailable).

## Admission

- A run has a finite limit above zero for items, requests, response bytes, duration, concurrency and provider calls. A limit that is zero, used up or unknown stops the request. The library counts in memory.
- Right before each request, the claim reads the capture again. It checks the owner, a local removal, the age, the due time, the capture status and every limit. It does not check the last outcome again, so only the selection excludes a private or deleted source. Being selected gives no right to a request.
- A refused request makes no call, uses no capacity, and writes no evidence and no source fact. It records the exact reason: `ItemBudget`, `RequestBudget`, `ByteBudget`, `Deadline`, `Concurrency` or `ProviderBudget`.
- A capture that was deleted after its selection makes no request. It cannot return as a capture, media, revision or source fact.
- No database connection is held during the request.

## Result

- A refresh goes through the same surface, limits, checks and append-only storage as the first resolution. The same bad answer gets the same refusal in both. See [public-resolution.md](public-resolution.md).
- A refresh never uses browser session state, private page data, a hidden API or a looser redirect policy.
- A post that is still there appends evidence but no second `social.source.updated.v1`. A capture has no text, so a changed title is not a change. A post observed deleted appends one full update, and so does a deleted post that is back.
- A timeout and a malformed, unavailable or too large answer keep the last good content. Only the observed outcome is recorded, and no deletion or unsave is inferred from it.

Tests: `crates/instagram-archive/tests/re_resolution_jobs.rs`, `crates/instagram-archive/tests/resolution.rs`.
