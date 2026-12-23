# Instagram connector engineering rules

This file holds the detailed rules that `AGENTS.md` points to. Read the section for the subsystem
you change. `AGENTS.md` (Invariants) comes first when the two seem to differ. The specs under
`openspec/specs/` state the behaviour that exists today; a rule here that no spec or code covers yet
still binds the change that adds the behaviour.

## Official account and OAuth

- Implement only what the supported API and the granted scopes allow: professional account identity,
  the account's own media catalog and metadata, and captions or comments where they are authorized.
  Publishing and messaging need separate permissions and a reviewed product scope.
- Request the minimum scopes. Record the granted scopes and the capability state of each account.
- Do not assume that a personal account has the capabilities of a professional account.
- Validate the OAuth `state`, the binding of the callback to the user, the redirect URI, and the
  PKCE or nonce requirements of the flow.
- Record the provider account ID, the granted scopes, expiry, refresh, revocation and
  reauthorization.
- Detect a lost scope or capability, and move the connection to an explicit degraded or
  reauthorization state.
- Audit permission changes and provider writes.
- Match provider objects by stable external ID. Usernames, captions, URLs and display attributes can
  change.
- Keep provider SDK and HTTP types inside adapters, and publish normalized social-source events.
- Do not turn this service into a general Instagram or social automation product.

Current behaviour:
[`official-account-connection`](../openspec/specs/official-account-connection/spec.md) and
[`own-media-sync`](../openspec/specs/own-media-sync/spec.md).

## Explicit capture

- Accept a capture only from an authenticated client action. It carries the internal user or device
  identity, the original URL, the capture time, the client source, an idempotency key and the
  operation and correlation IDs.
- An optional note and local collection references stay Platform or client data.
- Validate and canonicalize the URL without running page scripts, and keep the original URL.
- Deduplicate a repeated delivery idempotently.
- Resolve only through supported public or provider mechanisms.
- Return a truthful partial or unavailable result when resolution fails. Keep the capture record
  when the provider content becomes unavailable later, subject to the retention policy.
- Keep the provider's publication time apart from `captured_at`, which is the local capture time.
- Telegram is a declared client source, but intake refuses it (`UnsupportedClientSource`) until the
  shared contract has an acquisition method for it. Do not store it under another method.

Current behaviour: [`capture-intake`](../openspec/specs/capture-intake/spec.md) and
[`capability-model`](../openspec/specs/capability-model/spec.md).

## Public resolution and availability

- A public or oEmbed answer is an observation of public content. It is not evidence of a native
  Saved record.
- Validate the size, the MIME type, the schema, the redirects and the URLs of a response.
- Cache and revalidate according to an explicit policy.
- Keep the raw response, or a blob reference to it, within the retention policy.
- Sanitize embed HTML before a client renders it, and never execute it on the server.
- Keep provider access tokens out of request logs.
- When the official resolver is not enough, stop there. Do not parse undocumented private page data.
- Tell deleted, private or inaccessible, temporarily unavailable, unsupported, malformed and
  resolver-failed states apart when the evidence allows it.
- A user can attach a screenshot or a file. Store it as a user-uploaded artifact with its own
  provenance and access policy, and record the user's consent.

Current behaviour: [`public-resolution`](../openspec/specs/public-resolution/spec.md) and
[`re-resolution-jobs`](../openspec/specs/re-resolution-jobs/spec.md). The status vocabulary is in
[`CAPABILITY_MATRIX.md`](CAPABILITY_MATRIX.md#upstream-status-versus-preservation).

## Media

- Keeping media metadata and archiving media bytes are separate capabilities. A capture alone does
  not start a download.
- Set an explicit policy for eligibility, rights, URL expiry, object size, storage budget and
  completeness.
- Validate the redirects, the MIME type, the size, the dimensions or duration, and the content hash.
- Store bytes through the approved BlobStore interfaces. Do not trust a filename or execute a
  payload.
- Keep provider media apart from user-uploaded artifacts.
- Report whether a record holds metadata only or complete media.

Current behaviour: [`media-retention`](../openspec/specs/media-retention/spec.md) and
[`privacy-deletion`](../openspec/specs/privacy-deletion/spec.md).

## Data Export

An archive is an untrusted, versioned input. Every import does these steps in order:

1. Compute the hash of the archive.
2. Store the original archive immutably.
3. Enforce the limits on paths, file count, nesting, decompressed size and compression ratio.
4. Detect the export version, the schema version and the available categories.
5. Parse into staging state.
6. Keep unknown sections as raw blobs or references when that is safe.
7. Normalize only known structures.
8. Produce counts, warnings, conflicts and a completeness report.
9. Reconcile idempotently, and delete nothing because a category is absent.
10. Keep the parser version and the import-run evidence.

- Do not promise that an export contains native Saved items. Inspect the archive and report which
  categories it has.
- Do not execute the HTML, scripts, media helpers or other contents of an archive.
- Do not delete the original archive after an import. Limit who can read raw exports, and for how
  long they are kept.
- A parser upgrade creates a versioned reprocessing run. It does not reinterpret old data silently.

Current behaviour: [`data-export-import`](../openspec/specs/data-export-import/spec.md) and
[`data-export-reprocessing`](../openspec/specs/data-export-reprocessing/spec.md). The archive
attacks and their controls are in [`THREAT_MODEL.md`](THREAT_MODEL.md).

## Identity and deduplication

- Use this precedence: the stable provider ID, then the canonical URL. A content hash and the
  capture or import provenance are supporting evidence, not identity.
- Several captures can refer to one provider source. Keep the intent and the time of each stored
  capture. Intake keeps one capture per owner and canonical URL, so a repeated share does not change
  the first capture's time or note.
- Do not merge two objects because their captions are similar, whether they are carousels, reels or
  posts.
- A changed URL does not create a new source when the stable provider ID proves continuity.
- Keep an ambiguous match separate and record the conflict.

## Persistence and events

- `schema.sql` is the only schema definition. Unique and idempotency constraints reflect provider
  and capture identity.
- Keep raw archives and responses apart from normalized projections.
- A schema change keeps the history of acquisition and authority.
- Store secrets and large blobs through protected storage, by reference.
- Give the service the least database, network and BlobStore privilege that it needs.
- A social-source event carries the platform and external ID, the canonical URL, the acquisition
  method, the saved authority, the author, publication and capture times, text and media metadata,
  the raw reference and content hash where they apply, the upstream availability, and the operation
  and correlation IDs.
- Use the contract types of `ratatoskr-contracts`, the transactional outbox, inbox deduplication and
  correlation and causation IDs.
- Send a linked article to Extractor. Do not fetch it here.
- `connect_bus` in `services/instagram-archive/src/nats_transport.rs` is the one function that opens
  the broker connection, because the broker ACL allows only the inbox prefix that it sets.
  `deploy/nats/identity.conf` is a copy of the stanza that `ratatoskr-platform` owns, so change the
  two together.

The service consumes `social.capture.requested.v1` and `knowledge.deletion.acknowledged.v1`. It
publishes `platform.operation.reported.v1`, `social.source.captured.v1`, `social.source.updated.v1`
and `social.source.removed.v1`. Current behaviour:
[`archive-schema`](../openspec/specs/archive-schema/spec.md),
[`social-source-publishing`](../openspec/specs/social-source-publishing/spec.md) and the section
"Browser command consumer" of [`README.md`](../README.md#browser-command-consumer).

## Telemetry

Redact provider errors before a user sees them. Cover the parts of this list that a change touches:

- connection, capability and reauthorization state, without secrets;
- captures accepted, deduplicated, resolved, unavailable and failed;
- acquisition method, resolution strategy, and resolver latency and failure class;
- Data Export counts, warnings, unknown sections and completeness;
- media metadata and archive state;
- inbox and outbox lag and duplicates;
- correlation, account, source, capture and import-run IDs in a non-sensitive form.
