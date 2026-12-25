# Instagram connector data model

## Owned schema: `instagram_archive.*`

- `accounts` stores the owner, the stable provider account ID, the user name, the account type, the
  connection state (`connected`, `reauthorization_required`, `disconnected`), the time of the next pass
  and the time of the newest post of the last complete walk.
- `credentials` has at most one row for each account, with the sealed token, its key version, its end and
  the time of the next refresh. It never holds plaintext.
- `account_credential_audit` is the content-free history of the connection.
- `own_posts` has one row for each post that Meta stated, with the exact answer about it and a mark that
  its fact is due.
- `captures`, canonical URLs, acquisition, saved authority, captured time, notes/collection references.
- `capture_texts` keeps each different text that the browser extension sent for a capture, with its
  hash and its `captured_at`; the newest one is current.
- `library_posts` lists each captured, own or imported source of an owner once, under its
  `social_source_id`, with the immutable time that orders the read routes.
- posts/reels, authors, media, relations and upstream status of exports.
- `export_snapshots` owns immutable owner/digest receipts and the archive BlobRef;
  `import_runs` plus `import_run_transitions` enforce `received -> inspected -> parsed -> reconciled`
  or terminal `failed`; `export_records` retains deterministic normalized, unknown, warning, and
  conflict staging evidence; `export_completeness_reports` stores sorted exact gap sets/counts and
  the non-authority disclaimer.
- `deletion_operations` / `deletion_effects` retain content-free owner audit; local source removals
  prevent resurrection.
- `export_reprocessing_runs` / `export_reprocessing_items` retain owner-scoped parser plan/state
  fingerprints, checkpoints, omissions, and replay state.
- write audits if supported, outbox/inbox.

## Constraints

Owner scope is mandatory. Provider IDs/canonical URLs are unique within relevant account/context. Raw blobs are immutable/content-addressed. Acquisition and authority are required and cannot be silently upgraded. Missing records do not become deletion without explicit evidence. Credentials/private media are excluded from events/logs. Cross-schema writes/foreign keys are forbidden.

A new token and the row of its history share one transaction after the answers of Meta, and so do the
state `reauthorization_required` and its notification. A disconnect deletes the token and keeps the posts.
Each page of own posts commits alone, and each fact commits with the mark that it is not due any more.
Data Export reconciliation likewise commits revisions, idempotent outbox facts, the completeness
report, and its terminal transition together. A missing export identity never updates captures,
local removals, upstream availability, or stronger official/explicit provenance. Privacy deletion
commits owned SQL erasure, local removal guards, content-free audit/effects, and canonical
Knowledge deletion requests atomically. Archive bytes live only
under the configured protected blob root; referenced media remains metadata inside that ZIP.
