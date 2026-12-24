# Archive schema

The PostgreSQL schema `instagram_archive`, which only `ratatoskr-instagram` owns. It is visible to this service, to its tests and to whoever operates the database.

## Definition

- `schema.sql` is the only schema definition. There is no migration directory, ledger or runner, no later schema version, and no negotiation or compatibility path. A schema change edits the file in place.
- A fresh database gets exactly the tables that the file declares, all of them in `instagram_archive`:

| Group | Tables |
|---|---|
| Accounts | `accounts`, `credentials`, `oauth_flows`, `account_permission_observations`, `account_capabilities`, `account_credential_audit`, `provider_api_usage` |
| Media | `profiles`, `media`, `media_relations`, `media_revisions`, `raw_records`, `availability_observations` |
| Own media | `own_media_sync_runs`, `own_media_sync_state`, `own_media_sync_items`, `own_media_authority` |
| Captures | `captures`, `capture_operations`, `capture_analysis_links`, `capture_notes` |
| Reading | `library_posts` |
| Data Export | `export_snapshots`, `import_runs`, `import_run_transitions`, `export_records`, `export_completeness_reports`, `export_reprocessing_runs`, `export_reprocessing_items` |
| Events | `outbox_events`, `inbox_events` |
| Lifecycle | `deletion_operations`, `deletion_effects`, `local_source_removals`, `blob_deletion_tasks`, `reresolution_runs`, `reresolution_items` |

## Applying it

- The service applies the embedded file at startup, in one transaction and under an advisory lock.
- On a database that already has the schema, applying it changes nothing. Two processes that apply it at the same time both succeed, and the file runs once.
- A failure part-way leaves none of the schema objects behind.

## What the database enforces

- **Acquisition method.** The media and capture tables accept only `official_api`, `share_extension`, `browser_extension`, `public_resolution`, `data_export` and `legacy_import`.
- **Saved authority.** The same tables accept only `explicit_user_capture`, `export_observation`, `authoritative_platform_state` and `legacy_observation`.
- **Import state.** A run is `received`, `inspected`, `parsed`, `reconciled` or `failed`.
- **Lifecycle state.** The state columns of retention, deletion, blob tasks, re-resolution and reprocessing are closed too. Checkpoint and effect constraints stop a second completion of the same item.
- Each of these rules is a named CHECK constraint. The database refuses any other value.
- An export receipt is unique per owner and archive digest. An operation identity is unique per owner. Normalized export records and reports belong to an owner through their run.
- Provider identity columns that must be unique are unique in the database.
- A row of `library_posts` names exactly one origin: a capture or an import run.
- No foreign key crosses the schema boundary, in either direction. An identifier that another service owns is a plain column.

## Acknowledgement columns of the outbox

`outbox_events` has four columns that only `social.source.removed.v1` rows can use. A named constraint refuses them on any other event type.

| Column | Rule |
|---|---|
| `acknowledged_at` | Set when Knowledge acknowledged the removal |
| `ack_outcome` | `applied` or `refused`, present exactly when `acknowledged_at` is |
| `resend_count` | Not negative, default 0 |
| `next_resend_at` | When the removal is due for a resend |

[removal-acknowledgement.md](removal-acknowledgement.md) describes how they are used.

## Test databases

- The test harness creates a uniquely named database for each test from the same embedded file, and drops it afterwards.
- `INSTAGRAM_ARCHIVE_TEST_DATABASE_URL` names the server. The default is the local compose endpoint from `DEVELOPMENT.md`.
- A missing database server fails the test. It is never a skip.

Tests: `crates/instagram-archive/tests/schema.rs`.
