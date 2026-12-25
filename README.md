# Ratatoskr Instagram

`ratatoskr-instagram` is the Instagram account and capture bounded context for Ratatoskr. The product offers three things: capture of a post or reel, by its link or with the text that the browser extension reads from the page; the own posts of a connected professional account, read from the official API; and import of an Instagram Data Export. No route of Platform leads to the upload of a Data Export yet, so a user cannot import one today.

> **Status:** implementation plan items 1–9 are complete. Privacy deletion is a tested library capability that the service does not start yet. Parser reprocessing mutation through the operator CLI is disabled by default and requires a finite reviewed budget. Data Export accepts owner-authenticated ZIP uploads, preserves the exact archive through a BlobRef, advances a durable bounded import worker, and returns an owner-scoped completeness report. Its first parser and reprocessing reports are proved against synthetic/redacted fixtures only; compatibility with a real owner export is not yet verified.

> [!IMPORTANT]
> **Ratatoskr is in development.** No database holds data that has to survive a schema change.
> While this status holds, these two rules replace what the documents below plan:
>
> - the API and the database keep their first version. There is no `v2` and no later major
>   version.
> - the database has no migrations. One schema definition exists, and a schema change edits it in
>   place.
>
> Only the repository owner changes this status.

## Role in Ratatoskr

Instagram does not provide Ratatoskr with an authoritative API for a personal user's native Saved feed. This service therefore keeps two ingestion lanes separate and records the authority of every item honestly.

### Official account lane

An operator connects a professional account with one command. The service then covers:

- Instagram account identity;
- the own posts with their captions and times, published in small portions;
- the life of the token: encryption, refresh, one notification when a new one is needed, and a history.

### Explicit capture lane

For posts and reels the primary archival workflow is:

```text
Instagram
  -> open post
  -> click in ratatoskr-browser-extension
  -> canonical URL and the text of the post
  -> ratatoskr-instagram
  -> normalized SocialSource
```

A link sent from a phone, the web or the bot is saved without a text. The user can add the text later with the extension. The service sends no request to Instagram or Meta for a capture.

A captured item represents **"the user saved this to Ratatoskr"**, not proof that the item currently exists in Instagram's native Saved list.

## Core responsibilities

- explicit capture of a link, with or without the text of the post;
- user notes and capture provenance;
- imported Instagram Data Export snapshots;
- media and attachment blob references;
- normalized social-source events;
- provider-specific raw evidence and parser versioning;
- the connection of a professional account, its token and its own posts.

It does not run hidden browser login automation, scrape a user's private Saved feed, store passwords or session cookies, or perform LLM analysis.

## Authority model

Every normalized source records acquisition method and saved-state authority:

```text
acquisition = OfficialApi | ShareExtension | BrowserExtension | SentLink | PublicResolution | DataExport | LegacyImport
saved_authority = AuthoritativePlatformState | ExplicitUserCapture | ExportObservation | LegacyObservation
```

Typical public capture:

```text
platform = Instagram
acquisition = ShareExtension
saved_authority = ExplicitUserCapture
native_saved_state = Unknown
```

This distinction is load-bearing. Absence from a future export does not prove the user removed the item from Instagram or Ratatoskr. The full matrix of acquisition modes, support statuses, and authority ceilings lives in `docs/CAPABILITY_MATRIX.md`.

## Data model

The service owns an `instagram_archive.*` PostgreSQL schema. The first-version definition in `schema.sql` declares:

```text
accounts
credentials
raw_records
account_credential_audit
profiles
media
media_relations
media_revisions
own_posts
captures
capture_texts
capture_operations
capture_analysis_links
capture_notes
library_posts
export_snapshots
import_runs
import_run_transitions
export_records
export_completeness_reports
outbox
inbox
deletion_operations
deletion_effects
local_source_removals
export_reprocessing_runs
export_reprocessing_items
```

Export archives are stored in the content-addressed BlobStore. The answer of the official API about an own post is a column of `own_posts`.

## Browser command consumer

The service requires `RATATOSKR__BUS__URL` and runs durable consumer
`ratatoskr_instagram_browser_capture` on only
`cmd.instagram.capture.requested.v1`. It accepts a capture of the browser extension and a link that the
user sent (`sent_link`). It validates the canonical command envelope and closed Instagram provenance before writing the owned inbox and capture record. While the broker
cannot authenticate, connect, or expose the preprovisioned
`ratatoskr_instagram_browser_capture` durable on `ratatoskr_commands`, or the preprovisioned
`ratatoskr_instagram_deletion_acks` durable on `ratatoskr_events`, the process serves its product
API, is not ready and tries again. Platform
provisions those fixed consumers; the deployment identity needs subscribe permission for that
command subject and must not hold broad `$JS.API.>` permission.

### Operation lifecycle (XR-021 CONTRACTS.md S10 CD1, CD2, CD7)

Platform's `accepted` operation reaches a terminal state like this:

1. **Intake.** In the transaction that holds the inbox claim the service stores the capture, its text
   if there is one, one `capture_operations` row per Platform operation (a capture dedupes on
   `(user_ref, canonical_url)`, so one capture can carry several operations), the source fact, and one
   `platform.operation.reported.v1`. A permalink the service cannot map gets a terminal `failed` /
   `social.source.unavailable` (not retryable) report instead of a silent acknowledgement.
2. **With a text**, sent now or known from before, the report is `running` with the stage `analysis`,
   and the fact carries the operation id. Knowledge ends the operation.
3. **Without a text**, the report is `succeeded` with the stage `capture_preserved`, and the operation
   has ended.

[`capture-intake`](docs/specs/capture-intake.md) states the rules.

The outbox relay publishes the stored envelopes to JetStream (`evt.platform.operation.reported.v1`,
`evt.social.source.captured.v1`, `.updated.v1`, `.removed.v1`) under the event id as
`Nats-Msg-Id`, and marks a row published only after the broker acknowledged it. A denied publish
is invisible to the client and surfaces as a missing acknowledgement: check the NATS server log
for a `Publish Violation`. If the relay or a consumer stops, readiness fails and names
it, and the task starts again after 1 to 30 seconds. The process does not exit
([`service-runtime`](docs/specs/service-runtime.md)).

### Removal acknowledgement (XR-021 CONTRACTS.md R5-11)

The events stream drops its oldest messages after 7 days or at 1 GiB, so a `social.source.removed.v1` fact that Knowledge has not consumed in time would be lost silently. The service therefore keeps such a row and queues it again whenever it is due and unacknowledged. The relay publishes the stored bytes, with the same event id and the same `Nats-Msg-Id`, and the delay doubles after each repeat up to a cap. The delay starts at `RATATOSKR__TOMBSTONE__RESEND_AFTER_SECONDS` (default 600, 30 to 86400) and is capped at `RATATOSKR__TOMBSTONE__RESEND_CAP_SECONDS` (default 21600, at most 604800). The events stream collapses a repeated message id inside its 120 second duplicate window, so a resend sooner than that changes nothing at the broker; a native smoke that wants to see a second stream copy sets at least 150. The resend stops only when `acknowledged_at` is set.

The service consumes the Edge-provisioned durable `ratatoskr_instagram_deletion_acks` (events stream, filter `evt.knowledge.deletion.acknowledged.v1`, explicit acknowledgement, 30 second ack wait), verifies it before the process can report ready and never creates it. A valid acknowledgement from `ratatoskr-knowledge` sets `acknowledged_at` and `ack_outcome` on the removal with the same id and tenant. An outcome of `refused` also ends the resend, raises an ERROR log line with ids only and increments `instagram_tombstone_refused_total`: the data stays in Knowledge and an operator must look. An acknowledgement that names no removal of this service is acknowledged and ignored, and a message that is not a valid acknowledgement from Knowledge is rejected. The gauges `instagram_unacknowledged_tombstones` and `instagram_oldest_unacknowledged_tombstone_age_seconds` are served on the operator listener, and readiness does not depend on them: a Knowledge outage must not make this service unready. The owner's privacy deletion keeps a removal that Knowledge has not acknowledged.

The deployed ACL for the Instagram identity is the single reviewed stanza in `platform/deploy/nats/ratatoskr.conf`; `deploy/nats/identity.conf` is this service's copy of it, which `services/instagram-archive/tests/inbox_prefix.rs` runs on a private broker. The stanza lets the identity subscribe only to `_INBOX_instagram.>`, so `bus::connect_bus`, the one function that opens the broker connection, sets the inbox prefix `_INBOX_instagram`. A build without the prefix cannot complete a JetStream request under that ACL (the call times out), so reload NATS and deploy the services of one snapshot together.

## Capture flow

A capture enters only as the command `social.capture.requested.v1` that Platform sends on the bus (see
[Browser command consumer](#browser-command-consumer)). There is no HTTP route for it. Instagram:

1. validates and canonicalizes the supported URL shape into one stable permalink (`https://www.instagram.com/{p|reel|tv}/{shortcode}/`);
2. deduplicates on `(user_ref, canonical_url)`: a repeated share reuses the original capture, whatever the new timestamp or idempotency key, and only a new text is added to it. A post that the owner removed comes back as a new capture;
3. stores the capture with provenance fixed at `explicit_user_capture` and the acquisition method implied by the client source; the platform `Idempotency-Key` is kept for correlation only;
4. stores the text when the browser extension sent one. The text with the newest `captured_at` is current, and the others are history;
5. publishes `social.source.captured.v1` for a new capture and `social.source.updated.v1` when a later capture finds a known text. The `content_digest` of a fact is the SHA-256 of the canonical JSON of what the snapshot states (domain `instagram.snapshot-content`, permalink, shortcode, text, upstream availability, media), so another text is another digest (XR-021 CONTRACTS.md R5-09);
6. publishes `social.source.removed.v1` if the local capture is tombstoned.

## Source normalization

The normalized representation may contain:

- stable local source ID;
- provider external ID when available;
- canonical URL;
- the text: the one that the owner captured with the browser extension, or the caption of an own post from the official API;
- publication timestamp, for an own post;
- capture timestamp, source client, user note, and provenance;
- raw provider payload reference, for a Data Export.

Unknown fields are preserved in raw records so future parser versions can recover information without re-acquiring the source.

## Private and unavailable content

Ratatoskr never attempts to bypass Instagram privacy or access controls.

For private, removed, region-limited, login-only, or otherwise unavailable content the service may retain:

- canonical URL;
- explicit capture timestamp;
- user note and local collections;
- the text that the user captured with the browser extension;
- user-uploaded screenshot or file as a separate artifact.

A screenshot supplied by the user is not labeled as provider-authoritative media. Its provenance remains `user_upload`.

## Data Export imports

Instagram Data Export is imported as a versioned snapshot, not assumed to have one permanent schema.

Import flow:

1. receive the user's archive through the local export agent or upload flow;
2. compute and preserve the archive hash;
3. store the original archive immutably;
4. detect archive structure and parser version;
5. inspect ZIP metadata and read only bounded known entries without materializing archive paths;
6. parse known sections into staging tables;
7. preserve unknown sections as archive-linked raw evidence;
8. reconcile known records without treating absence as deletion;
9. produce a completeness and warning report;
10. publish normalized source events where possible.

The importer never claims that a particular export contains a complete Saved list unless the detected provider schema explicitly supports and validates that conclusion.

The implemented upload is `POST /v1/data-exports` with `Content-Type: application/zip` and exactly
one configured bearer credential. A new immutable receipt returns `202 Accepted`; an exact
same-owner replay returns `200 OK`. `GET /v1/data-exports/{run_id}` returns only that owner's
no-store state/report, and another owner receives the same `404` as an unknown run. States are
`received -> inspected -> parsed -> reconciled`; `failed` is terminal and retains the raw archive.

Enable the lane only with `RATATOSKR__DATA_EXPORT__ENABLED=true`, absolute disjoint private
`BLOB_ROOT`/`STAGING_ROOT`, and `BEARER_TOKENS` entries formatted as
`owner-uuid:opaque-token`. Defaults cap the body/compressed archive at 5 GiB, entries at 20,000,
path bytes/depth at 1,024/12, total decompressed bytes at 20 GiB, one entry at 64 MiB, ratio at
200, and the worker at four runs per one-second pass. Every value has a finite validation ceiling.
Tokens are hashed in memory and redacted; raw archive retention/access follows the private
Instagram blob-root policy.

The only parser id is `instagram-saved-posts-json-v1`, recognizing exactly
`your_instagram_activity/saved/saved_posts.json`. Unknown entries/records remain archive-linked
evidence with warnings. The report lists sorted `matched`, `export_only`, `capture_only`, and
`non_comparable` sets whose counts equal their cardinalities. It does not auto-fill or delete gaps,
prove complete account history/native Saved membership, or archive referenced media separately.

## Official account connection

The service reads the own posts of a professional account (business or creator) through the Instagram
API with Instagram Login. Meta gives no access to a personal account. An operator connects the account
with a token of the App Dashboard, which needs only `instagram_business_basic`:

```bash
ratatoskr-instagram-archive connect USER-UUID < token     # reads the token from the standard input
ratatoskr-instagram-archive reconnect USER-UUID < token   # replaces the token
ratatoskr-instagram-archive disconnect USER-UUID          # deletes the token, the posts stay
```

- The token is stored encrypted, and it is in no event, log, trace or answer.
- The service refreshes it every 30 days. When only a new token helps, the user gets one notification and the reading stops.
- A pass runs each hour and publishes at most 20 facts, the newest posts first.
- A captured post and the same own post are one source, with the caption of Meta as its text.
- A connected account does not change what a capture of another account proves.
- Publishing, comments, messages, insights and the native Saved list are not built.

[`official-account-connection.md`](docs/specs/official-account-connection.md) and
[`own-media-sync.md`](docs/specs/own-media-sync.md) hold the rules.

## Read routes

The product listener serves `/v1/instagram` for Platform's Edge, which names the user. A user reads their
captured, own and imported posts and their data exports there. The Edge route itself belongs to Platform. [`docs/specs/read-routes.md`](docs/specs/read-routes.md) describes the routes,
and `docs/examples/read-routes/` holds one answer of each.

## Linked content and analysis

Instagram publishes normalized source data; it does not interpret it.

- Public external links belong to `ratatoskr-extractor`; this service does not send those requests yet.
- Captions, media metadata, user notes, and resolved linked documents are analysed by `ratatoskr-knowledge`.
- Local collections remain owned by the product context and are not written back to Instagram.

## Commands and events

The service exchanges these contracts today:

```text
consumes   social.capture.requested.v1
consumes   knowledge.deletion.acknowledged.v1
publishes  platform.operation.reported.v1
publishes  platform.notification.raised.v1
publishes  social.source.captured.v1
publishes  social.source.updated.v1
publishes  social.source.removed.v1
```

The library links `knowledge.analysis.completed.v1` to a capture, but the service binary does not consume it yet.

All handlers are idempotent under at-least-once delivery. Replaying a capture or import converges on the same source and snapshot records.

## Security invariants

1. No Instagram password or browser session cookie is stored or requested.
2. The service uses official APIs only, and asks the provider nothing for a capture.
3. A capture is always an explicit user action or a user-provided export observation.
4. Private-content access controls are never bypassed.
5. User-uploaded artifacts are labeled separately from provider-authoritative content.
6. Provider write scopes require separate consent.
7. Unknown export records are preserved rather than discarded.
8. Absence from an import never silently deletes an archived capture.
9. Knowledge and clients never receive provider credentials.

## Observability

The code defines these metrics:

```text
instagram_build_info
instagram_capture_accepted_total
instagram_capture_deduplicated_total
instagram_capture_rejected_total
instagram_data_export_category_records_total
instagram_data_export_completeness_gap_count
instagram_data_export_failure_total
instagram_data_export_stage_duration_seconds
instagram_data_export_stage_total
instagram_data_export_warnings_total
instagram_deletion_operations_total
instagram_export_reprocessing_duration_seconds
instagram_export_reprocessing_total
instagram_oldest_unacknowledged_tombstone_age_seconds
instagram_outbox_undeliverable
instagram_outbox_unpublished_depth
instagram_own_media_passes_total
instagram_own_posts_published_total
instagram_own_posts_unreadable_total
instagram_own_posts_waiting
instagram_token_refreshes_total
instagram_tombstone_refused_total
instagram_tombstone_resent_total
instagram_unacknowledged_tombstones
```

Every capture and import records acquisition method, parser version, result authority, warnings, and operation correlation.

## Non-goals

- Automatic mirroring of the native personal Saved feed without an official API.
- Server-side headless login or stealth browser scraping.
- Bypassing private account or media restrictions.
- LLM analysis, embeddings, or search ownership.
- Treating an explicit Ratatoskr capture as authoritative Instagram Saved state.
- Writing local tags and collections back to Instagram.
- Claiming complete export coverage without validated evidence.
- Importing the legacy monolith; that belongs to the fleet cutover plan.

## Media and privacy lifecycle

The service stores no media bytes. A capture is a link with an optional text, and the media of the
own account are references; neither is presented as a media backup.

Owner-authorized deletion supports one capture or one official account connection. Its SQL erasure,
content-free audit/effect rows, local resurrection guard, and one canonical
`social.source.removed.v1` request per final source commit atomically. The event is a request for
Knowledge to erase its own projection; local commit and downstream consumption are distinct facts.
Explicit captures and Data Export evidence are preserved when a connection is removed.

`reprocess-export dry-run|apply` operates only on an owner-matching immutable Data Export receipt
and an exactly registered parser. Dry-run is read-only; apply is checkpointed and replay-safe, and
parser omissions retain prior projections and raw evidence. This is parser-version reprocessing,
not a database migration or legacy import.

## Initial milestones

1. Define account, capture, media, import, and provenance schemas. **Complete.**
2. Implement canonical Instagram URL recognition. **Complete.**
3. Add the explicit capture command. **Complete.**
4. Publish normalized social-source events. **Complete.**
5. Integrate Android/iOS Share Extensions and the browser extension.
6. Add safe versioned Data Export import. **Complete for the admitted synthetic fixture grammar.**
7. Connect a professional account and read its own posts. **Complete against a local fake of Meta; a real account is not verified.**
8. Integrate linked documents with Extractor and analysis with Knowledge.
9. Add privacy deletion and restartable parser reprocessing. **Library complete; only parser reprocessing has an operator command.**

## Workspace integration

`ratatoskr-workspace` pins this service (`workspace.toml` entry `instagram` in the `social` profile, with the commit in `workspace.lock`) and its harness checks it against the rest of the fleet: the operator listener `9082` and the product API in the port allocation table of `docs/DEPLOYMENT_TARGET.md`, the Instagram stanza and the Edge-provisioned durables `ratatoskr_instagram_browser_capture` and `ratatoskr_instagram_deletion_acks` in the bus ACL and durable checks. No composed Compose profile starts this service, and the cross-service evidence, the native smoke of changeset XR-021, has not run the social-capture flow for Instagram, so no end-to-end claim is made. The connector stays independently testable with synthetic captures, synthetic exports, and a local fake of the API of Meta.

### Deployment

The host runs one PostgreSQL database, `ratatoskr`, and every service connects to it as its own role. Provision this service in this order: Platform's `01-database-and-roles.sql`, the first Edge start, Platform's `02-grants.sql`, then `deploy/postgres/role.sql` of this repository as a PostgreSQL administrator (it creates `ratatoskr_instagram` without a password, with `connect` and `create` on `ratatoskr`; set the password with `\password ratatoskr_instagram`), then the nkey seed at `/etc/ratatoskr/instagram.nkey`, `/etc/ratatoskr/instagram.conf` from `deploy/systemd/instagram.conf.example`, and the public key of the Instagram stanza in the NATS `authorization.users` list. The service creates its `instagram_archive` schema from `schema.sql` at start. To connect an account, set the two `RATATOSKR__CREDENTIALS__` keys, start the service again and run `connect` with the same environment, for example: `systemd-run --pipe --wait --quiet --uid=ratatoskr-instagram -p EnvironmentFile=/etc/ratatoskr/instagram.conf /usr/local/bin/ratatoskr-instagram-archive connect USER-UUID`, with the token on the standard input. The NATS stanza must permit `evt.platform.notification.raised.v1` before this version runs. `compose.yaml` keeps its own development database, which is a development convenience.

## Project status

Offered: capture by link and with the text from the browser extension, and the own posts of a connected account. Data Export import is built, but no route of Platform leads to the upload yet.

The process foundation, explicit capture, SocialSource outbox, the connection of a professional account with its own posts, synthetic-fixture-backed Data Export intake, and the item-9 lifecycle controls are implemented and gated locally. The service binary runs the browser-command consumer, the outbox relay and the deletion-acknowledgement consumer, the work for connected accounts, and optionally the Data Export worker. Nothing in it starts privacy deletion or Knowledge completion linkage yet. Real-export parser compatibility, live provider validation, legacy monolith cutover, and separately approved provider writes remain future work. `DEVELOPMENT.md` records the exact local and CI gate commands.
