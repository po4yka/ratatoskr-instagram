# Social source publishing

Which source facts the service publishes, what they contain, and how the outbox delivers them. Knowledge and Platform consume these events.

## When a fact is written

| Event | Trigger |
|---|---|
| `social.source.captured.v1` | A source is preserved for the first time |
| `social.source.updated.v1` | The content of a published source changed, or the source was observed deleted upstream, or available again |
| `social.source.removed.v1` | A user or a retention policy removed the last local holding |
| `platform.operation.reported.v1` | An operation report. See [public-resolution.md](public-resolution.md) |

- The fact commits in the transaction that writes the state change. If that transaction rolls back, no fact exists.
- A capture gets exactly one captured fact. A replay, a repeated own-media run and a repeated reconciliation add none.
- A refresh of a capture that finds the post again publishes nothing, unless the newest fact of the capture said that the post was deleted. Then it publishes an update that says `available`. A changed title in the oEmbed answer is not a change of the post.
- An update carries the whole current snapshot. A consumer needs no earlier event.
- A failed resolution publishes no source fact. The one exception is a deletion observed for a source that was already preserved: it publishes an update with `upstream_availability = deleted_upstream`, and the rest of the snapshot stays.
- Absence from a Data Export publishes nothing. It removes nothing and changes no upstream availability.

## Identity

- `event_id` is a UUIDv7 that is made when the fact is recorded. It never comes from `captured_at` or from the command, and a new capture never uses an old id again. Knowledge orders a removal against a capture by the time inside it.
- `social_source_id` is a lowercase UUID that stays the same for every fact about one source of one owner.
- For a capture it comes from the owner and the canonical permalink. For own media and Data Export it comes from the owner and the provider media identity, whatever the permalink, the caption, the username, the checkpoint or the generation.
- Two owners of the same post have different ids. Their `external_post_id` is the same.

## Snapshot

- It carries the permalink, the provider identity as `external_post_id` (the shortcode for a capture), the owner, the text, a content digest, the raw evidence as a `BlobRef` in `raw_blob`, the acquisition method, the saved authority and the upstream availability.
- The acquisition method comes from the stored record. A value outside the contract vocabulary fails construction, and nothing is published.

| Lane | Acquisition | Authority |
|---|---|---|
| Capture | `share_extension`, `browser_extension` or `sent_link` | `explicit_user_capture` |
| Own media | `official_api` | `authoritative_platform_state` |
| Data Export | `data_export` | `export_observation` |

- No fact carries an `operation_id`. That member asks Knowledge to end the operation of the user, and a capture without a text gives it nothing to analyse, so this service ends the operation itself.
- No field claims membership of the native Saved list or a complete account history.
- The author is never set today. The publication time is set only when the provider gave one, which is own media. It is never inferred from the capture time.
- Media bytes are not archived, so the media list is empty. The snapshot is `partial` with a warning that names the gap, `social.source.media_not_archived`, or `social.source.export_observation_partial` for Data Export. A provider URL never becomes a `BlobRef`, and no bytes are embedded.
- An own-media snapshot also carries the sync checkpoint of its run.
- A captured fact keeps the capture's own time in `captured_at`. An update has the newest of the capture time, the `resolved_at` of the current revision and the time of the last observation.
- The capture note and other private capture data never appear in a payload, a header or a log line.

## Content digest

The digest of a capture snapshot is the SHA-256 of the canonical JSON of this object:

```text
{"domain":"instagram.snapshot-content","permalink":<canonical permalink>,
 "external_post_id":<shortcode>,"caption":<text or null>,
 "upstream":"available"|"deleted"|"unavailable","media":[]}
```

- One function computes it from the snapshot. A capture has no text, so its `caption` is `null`. An observed deletion gives another digest, and so would another text. Two builds from the same rows give the same one.
- An own-media digest covers the provider media id, the permalink, the caption, the publication time and the media. A Data Export digest covers the normalized record.

## Removals

- Only library functions write a removal today. Planned: a route or a command that starts one.
- A tombstone and its removal fact commit together, and a second tombstone of the same capture adds nothing.
- When the owner captures a removed post again, the service forgets the facts of the first capture and publishes a captured fact with the new time. Knowledge accepts it, because its `event_id` is later than the one of the removal.
- The fact holds only the source identity, the owner, the reason and the removal time. It says nothing about a deletion on Instagram or about the native Saved list.
- [privacy-deletion.md](privacy-deletion.md) says when a remaining holding suppresses the fact.
- The service reports local erasure, blob deletion and the delivery of the removal separately. It never reports data in Knowledge as deleted without evidence from Knowledge.

## Delivery

- The relay publishes through JetStream to `evt.<event_type>`, with the event id as `Nats-Msg-Id`. A row counts as published only after the JetStream acknowledgement.
- Only the four event types above can be published. The schema refuses to store another subject. The service takes the subject and the message id of a row from its envelope.
- Delivery is at least once. A crash between delivery and marking sends the same bytes again, so consumers deduplicate by `event_id`.
- A transient failure leaves the row unpublished with an attempt count and a backoff of 2 to 300 seconds. The relay never gives up on the row. A row in backoff is not selected, so it cannot hold back the rows after it.
- An envelope larger than the server's `max_payload` minus 1 KiB is undeliverable. The row gets `undeliverable_at` and a `last_error`, and is never selected again. The gauge `instagram_outbox_undeliverable` counts such rows. The relay continues with the next rows.
- A published captured or updated fact stays in the outbox. A published operation report is deleted after 7 days. [service-runtime.md](service-runtime.md) gives the reason.
- Without a bus there is no publisher and the rows stay unpublished. The configuration requires a bus.

## Completions from Knowledge

The library can handle `knowledge.analysis.completed.v1` through the inbox. Planned: a broker consumer for it. The service subscribes to no such event today. The rules are:

- A completion links to a capture only when the owner, the `social_source_id` and the `content_digest` match one live resolved capture and its current snapshot. A completion for an older digest is recorded as skipped.
- The link holds the capture id, the digest and the completion time. The analysis stays in Knowledge.
- The same envelope id never creates a second link.
- A completion after a tombstone is recorded as skipped and creates no link.

Tests: `crates/instagram-archive/tests/publishing.rs`, `crates/instagram-archive/tests/publishing/item9.rs`, `crates/instagram-archive/tests/snapshot_digest.rs`, `crates/instagram-archive/tests/messaging_tables.rs`, `crates/instagram-archive/tests/removal_ack.rs`, `services/instagram-archive/tests/nats_transport.rs`.
