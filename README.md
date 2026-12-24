# Ratatoskr Instagram

`ratatoskr-instagram` is the Instagram account and capture bounded context for Ratatoskr. The product offers two things: capture of a public post or reel by its link, resolved through public oEmbed, and import of an Instagram Data Export. The code also holds a connection to an official account and a sync of its own media. The product does not offer them, and both are disabled by default. No route of Platform leads to the upload of a Data Export yet, so a user cannot import one today.

> **Status:** implementation plan items 1–9 are complete. Media-byte retention, blob cleanup, privacy deletion and recent-capture re-resolution are tested library capabilities that the service does not start yet; their configuration sections, and parser reprocessing mutation through the operator CLI, are disabled by default and require finite reviewed budgets. Data Export accepts owner-authenticated ZIP uploads, preserves the exact archive through a BlobRef, advances a durable bounded import worker, and returns an owner-scoped completeness report. Its first parser and reprocessing reports are proved against synthetic/redacted fixtures only; compatibility with a real owner export is not yet verified.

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

The product does not offer this lane: no client starts it, and it is disabled by default. For supported professional accounts, the code covers:

- Instagram account identity;
- own-media metadata, captions and publication metadata;
- token lifecycle, scopes, reauthorization, and audit.

### Explicit capture lane

For public posts and reels the primary archival workflow is:

```text
Instagram
  -> Share
  -> Ratatoskr mobile Share Extension
  -> canonical URL
  -> ratatoskr-instagram
  -> official public representation / oEmbed
  -> normalized SocialSource
```

Desktop users can perform the same explicit action through `ratatoskr-browser-extension`.

A captured item represents **"the user saved this to Ratatoskr"**, not proof that the item currently exists in Instagram's native Saved list.

## Core responsibilities

- explicit URL capture resolution;
- public post/reel oEmbed normalization;
- user notes and capture provenance;
- imported Instagram Data Export snapshots;
- media and attachment blob references;
- upstream availability state;
- normalized social-source events;
- provider-specific raw evidence and parser versioning;
- official account connection, credentials and own-media sync, which exist in code and are not offered.

It does not run hidden browser login automation, scrape a user's private Saved feed, store passwords or session cookies, or perform LLM analysis.

## Authority model

Every normalized source records acquisition method and saved-state authority:

```text
acquisition = OfficialApi | ShareExtension | BrowserExtension | PublicResolution | DataExport | LegacyImport
saved_authority = AuthoritativePlatformState | ExplicitUserCapture | ExportObservation | LegacyObservation
```

Typical public capture:

```text
platform = Instagram
acquisition = ShareExtension
saved_authority = ExplicitUserCapture
native_saved_state = Unknown
```

This distinction is load-bearing. Absence from a future export or failed public resolution does not prove the user removed the item from Instagram or Ratatoskr. The full matrix of acquisition modes, support statuses, and authority ceilings lives in `docs/CAPABILITY_MATRIX.md`.

## Data model

The service owns an `instagram_archive.*` PostgreSQL schema. The first-version definition in `schema.sql` declares:

```text
accounts
credentials
oauth_flows
raw_records
account_permission_observations
account_capabilities
account_credential_audit
provider_api_usage
profiles
media
media_relations
media_revisions
own_media_sync_runs
own_media_sync_state
own_media_sync_items
own_media_authority
captures
capture_operations
capture_analysis_links
capture_notes
library_posts
export_snapshots
import_runs
import_run_transitions
export_records
export_completeness_reports
availability_observations
outbox
inbox
deletion_operations
deletion_effects
local_source_removals
blob_deletion_tasks
reresolution_runs
reresolution_items
export_reprocessing_runs
export_reprocessing_items
```

Large export archives, media files, screenshots, raw API/oEmbed payloads, and unknown provider records are stored in the content-addressed BlobStore.

## Browser command consumer

The service requires `RATATOSKR__BUS__URL` and runs durable consumer
`ratatoskr_instagram_browser_capture` on only
`cmd.instagram.capture.requested.v1`. It validates the canonical command envelope and closed
Instagram provenance before writing the owned inbox and capture record. While the broker
cannot authenticate, connect, or expose the preprovisioned
`ratatoskr_instagram_browser_capture` durable on `ratatoskr_commands`, or the preprovisioned
`ratatoskr_instagram_deletion_acks` durable on `ratatoskr_events`, the process serves its product
API, is not ready and tries again. Platform
provisions those fixed consumers; the deployment identity needs subscribe permission for that
command subject and must not hold broad `$JS.API.>` permission.

### Operation lifecycle (XR-021 CONTRACTS.md S10 CD1, CD2, CD7)

Platform's `accepted` operation reaches a terminal state through three steps, all owned here:

1. **Intake.** In the transaction that holds the inbox claim the service stores the capture, one
   `capture_operations` row per Platform operation (a capture dedupes on `(user_ref,
   canonical_url)`, so one capture can carry several operations), and a `queued`
   `platform.operation.reported.v1` in the outbox. A permalink the service cannot map still gets
   a terminal `failed` / `social.source.unavailable` (not retryable) report instead of a silent
   acknowledgement. A new explicit capture of a capture that concluded as `unavailable` reopens
   it with zero attempts, because a deleted or private post needs a new acquisition.
2. **Resolution.** A separate worker claims captures that carry an unreported operation and fetch
   them over Meta's `instagram_oembed`. A transient failure (HTTP 401, 429, 5xx, timeout,
   connection error) reschedules the capture after 30 s, 2 min, 8 min and 30 min; the fifth
   transient failure concludes it as `temporarily_unavailable`. Permanent answers conclude
   immediately: 404 is `deleted`, 403 `private`, 400 `unsupported`.
3. **Terminal report.** Every operation of a concluded capture gets exactly one terminal report:
   `succeeded` with a `social.post` result pointing at the preserved source, or `failed` with
   `social.source.deleted` (deleted), `social.source.unavailable` not retryable (private,
   unsupported, unparseable payload) or `social.source.unavailable` retryable (retries spent).
   `capture_operations.reported_at` is set in the same statement that inserts the report, so a
   redelivery or a crash between resolution and reporting only reports and never fetches again.

The outbox relay publishes the stored envelopes to JetStream (`evt.platform.operation.reported.v1`,
`evt.social.source.captured.v1`, `.updated.v1`, `.removed.v1`) under the event id as
`Nats-Msg-Id`, and marks a row published only after the broker acknowledged it. A denied publish
is invisible to the client and surfaces as a missing acknowledgement: check the NATS server log
for a `Publish Violation`. If the relay, a consumer or the resolver stops, readiness fails and names
it, and the task starts again after 1 to 30 seconds. The process does not exit
([`service-runtime`](docs/specs/service-runtime.md)).

### Removal acknowledgement (XR-021 CONTRACTS.md R5-11)

The events stream drops its oldest messages after 7 days or at 1 GiB, so a `social.source.removed.v1` fact that Knowledge has not consumed in time would be lost silently. The service therefore keeps such a row and queues it again whenever it is due and unacknowledged. The relay publishes the stored bytes, with the same event id and the same `Nats-Msg-Id`, and the delay doubles after each repeat up to a cap. The delay starts at `RATATOSKR__TOMBSTONE__RESEND_AFTER_SECONDS` (default 600, 30 to 86400) and is capped at `RATATOSKR__TOMBSTONE__RESEND_CAP_SECONDS` (default 21600, at most 604800). The events stream collapses a repeated message id inside its 120 second duplicate window, so a resend sooner than that changes nothing at the broker; a native smoke that wants to see a second stream copy sets at least 150. The resend stops only when `acknowledged_at` is set.

The service consumes the Edge-provisioned durable `ratatoskr_instagram_deletion_acks` (events stream, filter `evt.knowledge.deletion.acknowledged.v1`, explicit acknowledgement, 30 second ack wait), verifies it before the process can report ready and never creates it. A valid acknowledgement from `ratatoskr-knowledge` sets `acknowledged_at` and `ack_outcome` on the removal with the same id and tenant. An outcome of `refused` also ends the resend, raises an ERROR log line with ids only and increments `instagram_tombstone_refused_total`: the data stays in Knowledge and an operator must look. An acknowledgement that names no removal of this service is acknowledged and ignored, and a message that is not a valid acknowledgement from Knowledge is rejected. The gauges `instagram_unacknowledged_tombstones` and `instagram_oldest_unacknowledged_tombstone_age_seconds` are served on the operator listener, and readiness does not depend on them: a Knowledge outage must not make this service unready. The owner's privacy deletion keeps a removal that Knowledge has not acknowledged.

The deployed ACL for the Instagram identity is the single reviewed stanza in `platform/deploy/nats/ratatoskr.conf`; `deploy/nats/identity.conf` is this service's copy of it, which `services/instagram-archive/tests/inbox_prefix.rs` runs on a private broker. The stanza lets the identity subscribe only to `_INBOX_instagram.>`, so `bus::connect_bus`, the one function that opens the broker connection, sets the inbox prefix `_INBOX_instagram`. A build without the prefix cannot complete a JetStream request under that ACL (the call times out), so reload NATS and deploy the services of one snapshot together.

### Public resolution configuration

The service refuses to start (exit 78) with a bus and no resolution surface, because it would
report ready while captures can never complete.

| Variable | Default | Meaning |
| --- | --- | --- |
| `RATATOSKR__PUBLIC_RESOLUTION__ACCESS_TOKEN_PATH` | required with the bus | absolute path of the file holding the Meta app access token; read once at startup, never logged |
| `RATATOSKR__PUBLIC_RESOLUTION__ENDPOINT` | `https://graph.facebook.com/v25.0/instagram_oembed` | https only, host `graph.facebook.com` or `graph.instagram.com`, no credentials or query |
| `RATATOSKR__PUBLIC_RESOLUTION__MAX_ATTEMPTS` | `5` | attempts before a transient failure is terminal (1 to 10) |
| `RATATOSKR__PUBLIC_RESOLUTION__BATCH_SIZE` | `8` | captures claimed per pass (1 to 100) |
| `RATATOSKR__PUBLIC_RESOLUTION__POLL_INTERVAL_MS` | `2000` | pause between passes (100 to 60000) |

The request is `GET <endpoint>?url=<canonical permalink>&access_token=<token>` with redirects
disabled, a 3 s connect and 10 s total timeout and a 256 KiB body cap. The status table lives in
one function, `public_surface::classify_response`, and is a starting point taken from Meta's
documentation (which lists no error codes for this endpoint); correct it against recorded live
responses.

## Capture API flow

Clients submit captures through `ratatoskr-platform`:

```http
POST /v1/captures
Idempotency-Key: 018f...
```

```json
{
  "user_ref": "018f...",
  "platform": "instagram",
  "canonical_url": "https://www.instagram.com/reel/...",
  "captured_at": "2026-08-17T10:30:00+04:00",
  "source": "ios_share_extension",
  "note": "Save for composition analysis",
  "collection_ids": ["..."]
}
```

The intake surface is implemented on this service's product listener (`POST /v1/captures`); `ratatoskr-platform` is its caller, and `collection_ids` stay platform/client data this service never owns. Instagram:

1. validates and canonicalizes the supported URL shape into one stable permalink (`https://www.instagram.com/{p|reel|tv}/{shortcode}/`);
2. deduplicates on `(user_ref, canonical_url)`: a repeated delivery of the same share reuses the original capture untouched, whatever the new timestamp, note, client source, or idempotency key;
3. stores the capture with provenance fixed at `explicit_user_capture` and the acquisition method implied by the client source; the platform `Idempotency-Key` is kept for correlation only;
4. when public resolution fails, appends an availability observation and marks the capture `unavailable`, preserving the URL, save time, and note truthfully instead of fabricating content;
5. publishes `social.source.captured.v1` at first preservation and `social.source.updated.v1` when the stored normalized record changes. The `content_digest` of a fact is the SHA-256 of the canonical JSON of what the snapshot states (domain `instagram.snapshot-content`, permalink, shortcode, text, upstream availability, media), so a post deleted upstream is a new digest. A capture is a saved link: it has no text, because Meta allows the oEmbed answer only for showing the post; an updated fact carries the instant the change was observed as `captured_at`, and a captured fact carries the capture time (XR-021 CONTRACTS.md R5-09);
6. provides those preserved facts as Knowledge's analysis request flow, records its typed completion linkage locally, and publishes `social.source.removed.v1` if the local capture is tombstoned.

Step 4's resolver exists as of plan item 4: a successful answer stores the raw payload as an immutable parser-versioned revision, normalizes it deterministically into `media`, links the capture, and appends an `available` observation; a failed answer records its kind verbatim. The fallback record shape both paths write is tested today.

## Public media normalization

The normalized representation may contain:

- stable local source ID;
- provider external ID when available;
- canonical URL;
- profile/author identity and display name;
- the text, only for own media through the official API;
- publication timestamp;
- media type and dimensions;
- thumbnail and media references where storage is permitted;
- related post/reel/profile references;
- capture timestamp, source client, user note, and provenance;
- raw provider payload reference;
- upstream availability status.

Unknown fields are preserved in raw records so future parser versions can recover information without re-acquiring the source.

## Private and unavailable content

Ratatoskr never attempts to bypass Instagram privacy or access controls.

For private, removed, region-limited, login-only, or otherwise unavailable content the service may retain:

- canonical URL;
- explicit capture timestamp;
- user note and local collections;
- client-supplied selected text when explicitly provided;
- user-uploaded screenshot or file as a separate artifact;
- an `unavailable` reason and observation time.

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

The product does not offer the connection or the own-media sync. This section describes the code.

Provider credentials are owned only by this service. Requirements:

- OAuth state and callback binding;
- minimum necessary scopes;
- explicit account-type and capability detection;
- encrypted token storage and key rotation;
- expiry, refresh, and reauthorization status;
- separate consent for publishing or other mutations;
- no tokens in events, logs, traces, or client responses.

A connected professional account does not expand the authority of captures from unrelated public or private accounts.

The implemented provider profile uses Graph `v26.0` and requests exactly the read-only
`instagram_business_basic` permission. It discovers account type and permission status after connect
and refresh; it never infers capabilities from the requested scope. Publishing, comment management,
messaging, insights, and native Saved access remain unsupported or outside reviewed scope. Item 7
uses the observed `own_media_read` capability only for the connected account's media edge.

Own-media scheduling remains off unless `RATATOSKR__OWN_MEDIA__ENABLED=true`. A run advances its
stable media-id watermark and visible authority together only after reaching the prior watermark
(or the end of an initial listing). Accepted pages and provider cursors are durable, retryable runs
resume them, and bounded-prefix absence never deletes old authority. Personal/unknown accounts and
permission downgrades record explicit no-op outcomes before credentials are opened. Stories are not
requested, foreign owners are refused, and media bytes are not downloaded by this item.

Tokens are AES-256-GCM envelopes with a versioned keyring, fresh nonce, and authenticated binding to
the account/flow and token kind. Plaintext is never stored, logged, returned, or published. Revocation
always removes local credentials and live owner flows and replaces capabilities with revoked state,
even though this provider profile exposes no documented remote revoke operation.

Every provider attempt is durably reserved before network I/O. Discovery retries are transient-only
and consume another ordinal from the same finite operation budget. Usage records contain a closed
request class/outcome and bounded numeric percentages only—never request URLs, payloads, headers, or
tokens.

The product listener exposes loopback commands under `/v1/accounts/instagram`: OAuth `begin` and
`complete`, account `refresh`, `capabilities`, and `revoke`. Completion accepts a one-time Platform
`relay_id`, never an authorization code. OAuth remains disabled by default. Enabling it also requires
a separate Platform rollout that registers the Instagram callback/provider, grants the audience-bound
relay claim, and routes the Meta callback; this repository does not supply that cross-service change.

## Read routes

The product listener serves `/v1/instagram` for Platform's Edge, which names the user. A user reads their
captured and imported posts and their data exports there. The Edge route itself belongs to Platform. [`docs/specs/read-routes.md`](docs/specs/read-routes.md) describes the routes,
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
publishes  social.source.captured.v1
publishes  social.source.updated.v1
publishes  social.source.removed.v1
```

The library links `knowledge.analysis.completed.v1` to a capture, but the service binary does not consume it yet.

All handlers are idempotent under at-least-once delivery. Replaying a capture or import converges on the same source and snapshot records.

## Security invariants

1. No Instagram password or browser session cookie is stored or requested.
2. The service uses official OAuth and officially supported public resolution surfaces.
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
instagram_blob_deletion_attempts_total
instagram_blob_deletion_pending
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
instagram_media_admission_total
instagram_oauth_operations_total
instagram_oldest_unacknowledged_tombstone_age_seconds
instagram_outbox_undeliverable
instagram_outbox_unpublished_depth
instagram_provider_api_attempts_total
instagram_public_resolution_credential_rejected_total
instagram_reresolution_attempts_total
instagram_reresolution_duration_seconds
instagram_tombstone_refused_total
instagram_tombstone_resent_total
instagram_unacknowledged_tombstones
```

Every capture and import records acquisition method, parser or resolver version, result authority, warnings, and operation correlation.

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

Captures retain media references by default. Provider bytes are stored only after an explicit
owner action and finite rights, HTTPS lifetime, MIME, object-size, and owner-budget checks; a
metadata-only capture is never presented as a media backup. Blob deletion is durable and verifies
the exact digest and length after every database reference has been detached.

Owner-authorized deletion supports one capture or one official account connection. Its SQL erasure,
content-free audit/effect rows, local resurrection guard, BlobStore work, and one canonical
`social.source.removed.v1` request per final source commit atomically. The event is a request for
Knowledge to erase its own projection; local commit and downstream consumption are distinct facts.
Shared explicit-capture or Data Export evidence is preserved when a connection is removed.

Recent eligible captures can be re-resolved through the same supported public resolver under
finite item, request, byte, deadline, concurrency, and provider budgets. Private, deleted,
unsupported, old, not-due, and locally removed captures do not start requests. Equal normalized
content appends evidence without emitting a duplicate update.

`reprocess-export dry-run|apply` operates only on an owner-matching immutable Data Export receipt
and an exactly registered parser. Dry-run is read-only; apply is checkpointed and replay-safe, and
parser omissions retain prior projections and raw evidence. This is parser-version reprocessing,
not a database migration or legacy import.

## Initial milestones

1. Define account, capture, media, import, and provenance schemas. **Complete.**
2. Implement canonical Instagram URL recognition. **Complete.**
3. Add the explicit capture command and public resolver/oEmbed adapter. **Complete.**
4. Publish normalized social-source events. **Complete.**
5. Integrate Android/iOS Share Extensions and the browser extension.
6. Add safe versioned Data Export import. **Complete for the admitted synthetic fixture grammar.**
7. Add supported professional-account OAuth and own-media synchronization. **Code complete, not offered.**
8. Integrate linked documents with Extractor and analysis with Knowledge.
9. Add bounded media policy, privacy deletion, recent-capture re-resolution, and restartable parser reprocessing. **Library complete; only parser reprocessing has an operator command.**

## Workspace integration

`ratatoskr-workspace` pins this service (`workspace.toml` entry `instagram` in the `social` profile, with the commit in `workspace.lock`) and its harness checks it against the rest of the fleet: the operator listener `9082` and the product API in the port allocation table of `docs/DEPLOYMENT_TARGET.md`, the Instagram stanza and the Edge-provisioned durables `ratatoskr_instagram_browser_capture` and `ratatoskr_instagram_deletion_acks` in the bus ACL and durable checks. No composed Compose profile starts this service, and the cross-service evidence, the native smoke of changeset XR-021, has not run the social-capture flow for Instagram, so no end-to-end claim is made. The success path of public resolution against Meta needs a Meta app access token with `instagram_oembed` access, which this repository cannot provision. The connector stays independently testable with recorded public-resolution fixtures, synthetic exports, and mock OAuth/API servers.

### Deployment

The host runs one PostgreSQL database, `ratatoskr`, and every service connects to it as its own role. Provision this service in this order: Platform's `01-database-and-roles.sql`, the first Edge start, Platform's `02-grants.sql`, then `deploy/postgres/role.sql` of this repository as a PostgreSQL administrator (it creates `ratatoskr_instagram` without a password, with `connect` and `create` on `ratatoskr`; set the password with `\password ratatoskr_instagram`), then the nkey seed at `/etc/ratatoskr/instagram.nkey`, the Meta access token file, `/etc/ratatoskr/instagram.conf` from `deploy/systemd/instagram.conf.example`, and the public key of the Instagram stanza in the NATS `authorization.users` list. The service creates its `instagram_archive` schema from `schema.sql` at start. `compose.yaml` keeps its own development database, which is a development convenience.

## Project status

Offered: capture by link. Data Export import is built, but no route of Platform leads to the upload yet. Not offered: the official account connection and the own-media sync, which stay in code, disabled by default.

The process foundation, explicit capture, public resolution, SocialSource outbox, official account connection/capability lifecycle, supported own-media synchronization, synthetic-fixture-backed Data Export intake, and the item-9 lifecycle controls are implemented and gated locally. The service binary runs the browser-command consumer, the outbox relay, the deletion-acknowledgement consumer and the capture resolver, and optionally the OAuth runtime, the own-media scheduler and the Data Export worker. Nothing in it starts media retention, blob deletion, privacy deletion, scheduled re-resolution or Knowledge completion linkage yet. Real-export parser compatibility, live provider validation, legacy monolith cutover, and separately approved provider writes remain future work. `DEVELOPMENT.md` records the exact local and CI gate commands.
