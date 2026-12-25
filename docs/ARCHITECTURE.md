# Ratatoskr Instagram Architecture

> Status: target architecture. Much of it is implemented; `README.md` (Project status) says what runs today. Sections 3, 4, 13 and 17 give target crate, table, message and metric names. The names that exist are the members in `Cargo.toml`, the tables in `schema.sql`, and the messages and metrics in `README.md`.

## 1. Purpose

`ratatoskr-instagram` archives Instagram-related content through supported, consented acquisition paths while preserving honest provenance.

The service has two distinct lanes:

1. **Explicit capture lane** — user-initiated saves from mobile Share Extensions, browser extension, or a link sent through Platform.
2. **Data Export lane** — safe, versioned imports of official user Data Export archives.

It connects no Instagram account and sends no request to Instagram or Meta. A user saves an own post like any other, with the browser extension.

It does not claim that a Ratatoskr capture is a mirror of Instagram's native Saved list. It does not store user passwords, browser cookies, or use hidden website APIs or stealth browser automation.

## 2. Architectural position

```mermaid
flowchart LR
    Mobile[Mobile Share Extension]
    Extension[Browser Extension]
    Telegram[Telegram]
    Platform[ratatoskr-platform]
    Bus[(NATS JetStream)]
    Instagram[ratatoskr-instagram]
    DB[(instagram_archive schema)]
    Blob[(BlobStore)]
    Knowledge[ratatoskr-knowledge]

    Mobile --> Platform
    Extension --> Platform
    Telegram --> Platform
    Platform --> Bus
    Bus --> Instagram
    Instagram --> DB
    Instagram --> Blob
    Instagram --> Bus
    Bus --> Knowledge
```

Platform authenticates Ratatoskr users and accepts capture commands. Instagram owns the captured links and texts, import parsing, and provider provenance.

## 3. Repository structure

```text
ratatoskr-instagram/
├── crates/
│   ├── instagram-domain/
│   ├── captures/
│   ├── media/
│   ├── data-export/
│   ├── persistence/
│   ├── eventing/
│   ├── telemetry/
│   └── test-support/
├── services/
│   └── instagram/
├── schema/
├── fixtures/
│   ├── captures/
│   └── data-exports/
├── tests/
└── docs/
```

Captures and Data Export parsing are separate adapters because their data shapes and authority differ.

## 4. Bounded context and data ownership

Recommended schema:

```text
instagram_archive.media
instagram_archive.media_revisions
instagram_archive.captures
instagram_archive.capture_texts
instagram_archive.export_snapshots
instagram_archive.import_runs
instagram_archive.import_run_transitions
instagram_archive.export_records
instagram_archive.export_completeness_reports
instagram_archive.export_posts
instagram_archive.export_operations
instagram_archive.outbox
instagram_archive.inbox
```

The service owns Instagram-specific provider records and acquisition evidence. It does not own global user identity, local collections, article documents, summaries, embeddings, or client queues.

## 5. Provenance model

Every stored item records how it entered Ratatoskr and what that proves.

```text
acquisition:
  OfficialApi
  ShareExtension
  BrowserExtension
  SentLink
  PublicResolution
  DataExport
  LegacyImport

saved_authority:
  ExplicitUserCapture
  ExportObservation
  AuthoritativePlatformState
  LegacyObservation
```

No lane produces `OfficialApi` or `AuthoritativePlatformState`. The contract vocabulary has them.

### 5.1. Capture evidence

A capture proves:

- a Ratatoskr user explicitly requested preservation;
- the URL, timestamp, client, note, and requested collection/tag metadata;
- the text of the post at that time, when the browser extension sent it.

It does not prove:

- that the item was or remains in native Instagram Saved;
- that the item remains public;
- that the user owns or is authorized to redistribute the media;
- that a later missing item was intentionally deleted by the author.

## 6. Explicit capture lane

### 6.1. Capture command

A normalized command includes:

```text
owner_user_id
canonical_url_candidate
captured_at
capture_source
client_id
idempotency_key
optional note
optional local collection/tag intents
optional text of the post, from the browser extension only
optional user-supplied attachment references
```

The service validates that the URL belongs to supported Instagram URL families.

### 6.2. Capture flow

```mermaid
flowchart TD
    Receive[Receive explicit capture]
    Normalize[Normalize Instagram URL]
    Dedupe[Reserve idempotency and capture record]
    Text{Text known?}
    Hand[Publish the fact with the text; Knowledge ends the operation]
    End[Publish the link; end the operation]

    Receive --> Normalize --> Dedupe --> Text
    Text -- yes --> Hand
    Text -- no --> End
```

No step asks the provider. Platform operation events communicate progress.

### 6.3. Canonical URL handling

The normalized URL is the identity of a capture. The service never fetches it.

## 7. The text of a post

The browser extension reads the text from the page when the user clicks, and sends it with the
capture. It is evidence of that owner. A link without a text is saved as it is, and its text can come
later. The service is not a scraper and has no oEmbed client: Meta allows the answer of oEmbed only for
showing the post.

## 8. Private and unavailable content

State examples:

```text
available_public
private
login_required
removed
expired
unsupported
access_lost
unknown
```

Rules:

- do not bypass privacy or login barriers;
- preserve capture URL, captured text, user note, and timestamps;
- do not expose cached private content to users who lack ownership;
- treat access loss separately from deletion;
- user-supplied screenshots/files are separate artifacts with `UserProvided` provenance;
- nobody revalidates a post with the provider.

## 9. Media architecture

Provider metadata and media bytes have separate policies.

Metadata may include:

```text
media type
provider media ID
caption
alt/accessibility text
width and height
duration
thumbnail observation
carousel children
publication time
```

Media download/storage occurs only when:

- officially supported or explicitly user-supplied;
- policy permits local preservation;
- size and MIME limits pass;
- ownership/access is validated;
- BlobStore retention is configured.

The service stores no media bytes today.

Remote URLs are observations and may expire. They are never treated as durable backups.

## 10. Data Export architecture

### 10.1. Raw-first import

Official user exports are stored immutably before parsing.

```text
receive archive
-> streaming hash
-> immutable raw BlobStore object
-> safe archive inspection
-> provider/schema detection
-> bounded metadata inspection and entry reads (no path materialization)
-> versioned parser
-> staging validation
-> reconcile provider records
-> completeness report
-> publish import events
```

### 10.2. Safe archive handling

- reject path traversal and absolute paths;
- cap file count and decompressed size;
- detect archive bombs;
- MIME sniff rather than trust extension;
- do not execute or render active HTML;
- preserve unknown files and JSON sections as raw evidence;
- derive storage keys from hashes, not archive paths.

### 10.3. Versioned parsers

Parsers are selected by detected export structure and version. Unknown record variants are retained and reported; they are not silently ignored.

The first registry entry is `instagram-saved-posts-json-v1`. It reads the file that ends with
`saved/saved_posts.json`, in its older and its newer shape. A change of its grammar does not
reinterpret an existing run. Current compatibility evidence is synthetic/redacted only.

### 10.4. Completeness

An import report distinguishes:

```text
parsed known categories
unknown categories
referenced media present/missing
relationships resolved/unresolved
saved-like export observations found/not found
schema confidence
warnings
```

Absence of a category in one export is not proof that provider data was deleted.

Runs advance with compare-and-swap transitions `received -> inspected -> parsed -> reconciled`;
`failed` is terminal. Reconciliation commits normalized revisions, the owner-scoped posts that are due,
the sorted set report, the end of the waiting operations, and the terminal transition atomically.
The facts follow in portions. The report compares distinct stable
export identities to owner captures as `matched`, `export_only`, `capture_only`, and
`non_comparable`; counts are the exact list cardinalities. No gap mutates a capture, tombstone, or
availability.

## 11. Normalized social source

The service publishes a shared `SocialSource` with Instagram-specific provenance.

```text
platform = Instagram
external_id = provider object ID when known
canonical_url
acquisition
saved_authority
author
published_at
captured_at
text/caption
media descriptors
relations
raw_blob_ref
content_hash
upstream_status
```

Local collections are referenced by Platform-owned commands/projections and are not represented as native Instagram collections.

## 12. Duplicate and revision semantics

Potential duplicate keys:

1. stable provider object ID;
2. verified canonical URL;
3. content hash plus author/time evidence;
4. capture idempotency key.

Two captures by the same user may share one provider object but retain separate capture intent, note, and timestamp.

Changed captions or metadata create provider observations/revisions rather than destructive overwrite.

## 13. Commands and events

### 13.1. Commands consumed

```text
instagram.capture.requested.v1
instagram.data_export.import_requested.v1
```

### 13.2. Events emitted

```text
instagram.media.observed.v1
instagram.data_export.ingested.v1
instagram.data_export.partial.v1
social.source.captured.v1
social.source.updated.v1
social.source.removed.v1
knowledge.analysis.completed.v1
```

Events contain references and bounded metadata, not large media payloads.

## 14. Persistence and transactions

Transactions group:

- capture reservation/idempotency;
- provider-record observations;
- import staging/reconciliation state;
- current projections;
- outbox insertion.

BlobStore uploads occur outside database transactions. Durable intermediate states make retries safe.

Inbox deduplication handles at-least-once command delivery.

## 15. Failure model

### Transient

- BlobStore, database, or event-bus outage.

### Permanent for a specific capture

- unsupported URL family;
- malformed URL;
- user-provided file violates limits.

A saved link without a text is a valid archived outcome, not a failure.

## 16. Security boundaries

- No server-side provider password, cookie, session, or hidden API storage.
- No stealth browser automation or anti-bot bypass.
- No provider credential exists in the service.
- Capture URLs and archives are hostile input.
- Private content is never exposed across users.
- Active HTML is not rendered during archive import.
- Media MIME, size, and hash are verified.
- Events/logs exclude private captions/media, raw exports, and signed URLs.
- User-provided artifacts are labelled separately from provider-derived content.

## 17. Observability

Required telemetry:

```text
instagram_capture_requests_total
instagram_data_export_stage_total
instagram_data_export_stage_duration_seconds
instagram_data_export_failure_total
instagram_data_export_category_records_total
instagram_data_export_warnings_total
instagram_data_export_completeness_gap_count
instagram_data_export_waiting_posts
queue_lag_seconds
```

Metrics avoid raw URLs, handles, captions, or media identifiers as unbounded labels.

## 18. Testing architecture

### Unit

- URL recognition and normalization;
- provenance and authority classification;
- capture idempotency;
- provider record deduplication/revision;
- captured text revisions;
- Data Export schema detection.

### Integration

- SQL schema initialization and transactions;
- BlobStore raw exports/media;
- outbox/inbox replay;
- interrupted import resume.

### Adversarial

- malformed and deceptive URLs;
- archive path traversal and bombs;
- oversized media;
- HTML/script payloads;
- export records with unknown variants.

### Planned workspace end-to-end

- mobile/browser explicit capture;
- capture with a text and SocialSource analysis;
- saved link without a text displayed truthfully;
- Data Export import and completeness report;
- search in Knowledge.

## 19. Deployment architecture

Runtime roles may include:

```text
explicit capture consumer
Data Export import worker
```

Roles use bounded concurrency and may share one image.

Dependencies:

- PostgreSQL `instagram_archive` role;
- NATS JetStream;
- BlobStore.

No browser profile, Chromium dependency, Git CLI, or direct Knowledge database access is required.

## 20. Lifecycle policy and parser reprocessing

The deletion of a capture uses a closed inventory of every owned relation and protected
blob class. Target ownership, deterministic planning, erasure, content-free audit/effects, local
removal guards, and canonical downstream deletion requests share one transaction.
Data Export holdings survive it. Downstream Knowledge
consumption is asynchronous and is never inferred from local commit: a removal fact is published
again, unchanged, until Knowledge's `knowledge.deletion.acknowledged.v1` sets `acknowledged_at` on its
outbox row, and no deletion path removes an unacknowledged removal (XR-021 CONTRACTS.md R5-11).

Parser-version reprocessing accepts only owner-matching immutable Data Export receipts and an exact
registered layout/parser. Dry-run is read-only; apply shares its deterministic plan/report, commits
bounded checkpoints, resumes idempotently, and retains old evidence for omissions. It is not schema
migration. Development still uses one in-place `schema.sql` and disposable databases.

Legacy monolith import remains outside this repository item and belongs to fleet cutover. No legacy
reader, database scanner, compatibility path, or import command is added here.

## 21. Architectural invariants

1. Explicit capture and Data Export import are separate lanes.
2. A Ratatoskr capture is not authoritative native Saved state.
3. Acquisition method and saved authority are mandatory.
4. The service holds no provider credential.
5. No password, cookie, hidden API, or stealth browser synchronization is used.
6. The service sends no request to the provider.
7. Private content is not bypassed.
8. User-supplied artifacts are distinct from provider-derived media.
9. Raw Data Export archives are stored before parsing.
10. Unknown export records are preserved.
11. Missing export categories do not prove deletion.
12. Analysis is delegated to Knowledge.
13. Delivery is at-least-once and handlers are idempotent.
14. Media remains reference-only.
15. Privacy deletion cannot erase another owner or an independent holding.
16. Local deletion requests Knowledge erasure but never claims downstream completion.
17. Reprocessing is bounded, owner-scoped, and replay-safe.

## 22. Evolution

Initial milestones:

1. URL/provenance model and explicit capture command.
2. The text of a post from the browser extension.
3. SocialSource event and Knowledge integration.
4. Raw-first Data Export intake and first versioned parser.
5. Completeness reports and unknown-record preservation.
6. User-supplied media path and privacy controls.
7. Complete privacy deletion and parser reprocessing. **Complete.**
8. Migration of legacy captures through the separate fleet cutover plan.

Changes to acquisition authority, provider-session policy, or private-content handling require ADRs and coordinated workspace changesets.
