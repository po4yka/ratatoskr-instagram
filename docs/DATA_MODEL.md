# Instagram connector data model

## Owned schema: `instagram_archive.*`

- `media` / immutable `media_revisions` rows hold what a Data Export stated about a post, linked to its
  row of `raw_records`; a media row is a reference, never stored bytes.
- `captures`, canonical URLs, acquisition, saved authority, captured time, notes/collection references.
- `capture_texts` keeps each different text that the browser extension sent for a capture, with its
  hash, its `captured_at` and the `issued_at` of its command; the newest `issued_at` is current.
- `library_posts` lists each captured or imported source of an owner once, under its
  `social_source_id`, with the immutable time that orders the read routes.
- `export_snapshots` owns immutable owner/digest receipts and the archive BlobRef;
  `import_runs` plus `import_run_transitions` enforce `received -> inspected -> parsed -> reconciled`
  or terminal `failed`; `export_records` retains deterministic normalized, unknown, warning, and
  conflict staging evidence; `export_completeness_reports` stores sorted exact gap sets/counts and
  the non-authority disclaimer.
- `export_posts` keeps what the exports of an owner say about a post: the text, the time of the
  observation, the content digest and the digest that was published last.
- `export_operations` binds each Platform operation to its run until its end is reported.
- `deletion_operations` / `deletion_effects` retain content-free owner audit; local source removals
  prevent resurrection.
- `export_reprocessing_runs` / `export_reprocessing_items` retain owner-scoped parser plan/state
  fingerprints, checkpoints, omissions, and replay state.
- outbox/inbox.

## Constraints

Owner scope is mandatory. Provider IDs/canonical URLs are unique within their context. Raw blobs are immutable/content-addressed. Acquisition and authority are required and cannot be silently upgraded. Missing records do not become deletion without explicit evidence. Private media is excluded from events/logs. Cross-schema writes/foreign keys are forbidden.

Data Export reconciliation commits revisions, the posts that are due, the completeness report, the
end of the waiting operations and its terminal transition together. A missing export identity never updates captures,
local removals, upstream availability, or stronger explicit provenance. Privacy deletion
commits owned SQL erasure, local removal guards, content-free audit/effects, and canonical
Knowledge deletion requests atomically. Archive bytes live only
under the configured protected blob root; referenced media remains metadata inside that ZIP.
