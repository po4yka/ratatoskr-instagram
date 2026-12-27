# Social source publishing

Which source facts the service publishes, what they contain, and how the outbox delivers them. Knowledge and Platform consume these events.

## When a fact is written

| Event | Trigger |
|---|---|
| `social.source.captured.v1` | A source is preserved for the first time |
| `social.source.updated.v1` | The content of a published source changed, an operation waits for the analysis of a captured text, or Edge asked for a [restatement](#restatement) |
| `social.source.removed.v1` | A user removed the capture |
| `platform.operation.reported.v1` | An operation report. See [capture-intake.md](capture-intake.md) |

- The fact commits in the transaction that writes the state change. If that transaction rolls back, no fact exists.
- A capture gets exactly one captured fact, in the transaction that creates it, also when it has no text. A replay and a repeated reconciliation add none.
- An import publishes nothing itself. The facts of its posts follow in portions, at most 20 an hour for one owner ([data-export-import.md](data-export-import.md)).
- Another capture of the same post publishes an update when a text of the post is known, also when that text did not change, because the update carries the operation that waits for Knowledge. Without a known text it publishes nothing.
- An update carries the whole current snapshot. A consumer needs no earlier event.
- Absence from a Data Export publishes nothing. It removes nothing and changes no upstream availability.

## Identity

- `event_id` is a UUIDv7 that is made when the fact is recorded. It never comes from `captured_at` or from the command, and a new capture never uses an old id again. Knowledge orders a removal against a capture by the time inside it.
- `social_source_id` is a lowercase UUID that stays the same for every fact about one source of one owner.
- For a capture it comes from the owner and the canonical permalink. For Data Export it comes from the owner and the provider media identity, whatever the permalink.
- Two owners of the same post have different ids. Their `external_post_id` is the same.

## Snapshot

- It carries the permalink, the provider identity as `external_post_id` (the shortcode for a capture), the owner, the text, a content digest, the raw evidence as a `BlobRef` in `raw_blob` (never for a capture), the acquisition method, the saved authority and the upstream availability.
- The acquisition method comes from the stored record. A value outside the contract vocabulary fails construction, and nothing is published.

| Lane | Acquisition | Authority |
|---|---|---|
| Capture | `browser_extension` when the text is known. Without one `share_extension`, `browser_extension` or `sent_link`, as the user first sent the post | `explicit_user_capture` |
| Data Export | `data_export` | `export_observation` |

- A fact of a capture carries an `operation_id` exactly when the command that caused it waits for the analysis of a text. That member asks Knowledge to end the operation. Without a text there is nothing to analyse, so the service ends the operation itself. A fact of a Data Export carries none.
- No field claims membership of the native Saved list or a complete account history.
- The author and the publication time are never set today. No time is inferred from the capture time.
- Media bytes are not archived, so the media list is empty. The snapshot is `partial` with a warning that names the gap, `social.source.media_not_archived`, or `social.source.export_observation_partial` for Data Export. A provider URL never becomes a `BlobRef`, and no bytes are embedded.
- A capture without a text also has the warning `social.source.text_not_captured`.
- The text of a Data Export fact is the caption that the export holds, or nothing.
- The upstream availability of a capture is always `available`. It means that the user had the post in front of them or its link in hand at `captured_at`. The service sends no request to Instagram or Meta, so it is not a statement about the post after that time. The contract has no value for "not known".
- `captured_at` of a capture fact is the time of its current text, or the time of the capture when no text is known. It can be the clock of a browser, so it can be earlier than the one of an older fact. The order of the facts is the one of their `event_id`. In a fact of a Data Export it is the time at which the service received the newest archive that names the post, not the time at which the user saved it on Instagram.
- The capture note and other private capture data never appear in a payload, a header or a log line.

## Content digest

The digest of a snapshot, of a capture and of a Data Export, is the SHA-256 of the canonical JSON of this object:

```text
{"domain":"instagram.snapshot-content","permalink":<canonical permalink>,
 "external_post_id":<shortcode>,"caption":<text or null>,
 "upstream":"available","media":[]}
```

- One function computes it from the snapshot. The digest depends on the post and the text, not on the time or the operation. A capture without a text has the `caption` `null`. Another text gives another digest, and the same text gives the same one.
- A new observation with the same content therefore gives the same digest and publishes nothing.

## Restatement

`POST /internal/library/restatements` on the product listener states one unchanged source again. Edge calls it on the same host when the owner brings a deleted item back to the library, after `POST /internal/library/returns` of Knowledge. Knowledge kept nothing of the item and only consumes the fact. The body is `{"owner": "<user id>", "family": "social", "source_id": "<social_source_id>"}`, and an unknown member is refused.

| Answer | Meaning |
|---|---|
| `200` `{"state":"stated"}` | One `social.source.updated.v1` with the present snapshot is in the outbox |
| `200` `{"state":"unavailable"}` | The post of a data export waits for its first portion, so Knowledge never had it. The portion states it |
| `404` `instagram.library.source_not_found` | The source is unknown, of another owner, or was removed. The three look the same |
| `400` `instagram.library.invalid_request` | The body, or the family |
| `503` `instagram.archive.unavailable` | The database failed. The caller tries again |

- The fact is the ordinary one with a new event id. It names no operation. A capture without a text is stated too, because its ordinary fact goes out without one.
- A second call states the source a second time. No source changes, and nothing becomes due or stops being due for a portion. A restatement does not count against the portion of the hour.
- The route answers only a peer on this host. Any other peer gets the answer of an unknown route, and Edge does not proxy the path.

## Removals

- Only library functions write a removal today. Planned: a route or a command that starts one.
- A tombstone and its removal fact commit together, and a second tombstone of the same capture adds nothing.
- When the owner captures a removed post again, the service publishes a captured fact with the new time. Knowledge accepts it, because its `event_id` is later than the one of the removal.
- A removal deletes the texts of the capture and its captured and updated facts from the outbox, also a fact that no relay published yet. The archive then holds no copy of the text.
- Knowledge ends the operation of a fact that it receives. When the removal deletes a fact that no relay published yet and that fact carries an operation, the same transaction reports the operation `failed` with `social.source.unavailable`, not retryable. It is the end that a late command for a removed post gets too.
- The fact holds only the source identity, the owner, the reason and the removal time. It says nothing about a deletion on Instagram or about the native Saved list.
- The service reports local erasure and the delivery of the removal separately. It never reports data in Knowledge as deleted without evidence from Knowledge.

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

- A completion links to a capture only when the owner, the `social_source_id` and the `content_digest` match one live capture and its current snapshot. A completion for an older digest is recorded as skipped.
- The link holds the capture id, the digest and the completion time. The analysis stays in Knowledge.
- The same envelope id never creates a second link.
- A completion after a tombstone is recorded as skipped and creates no link.

Tests: `crates/instagram-archive/tests/publishing.rs`, `crates/instagram-archive/tests/publishing/item9.rs`, `crates/instagram-archive/tests/capture_text.rs`, `crates/instagram-archive/tests/snapshot_digest.rs`, `crates/instagram-archive/tests/messaging_tables.rs`, `crates/instagram-archive/tests/removal_ack.rs`, `services/instagram-archive/tests/nats_transport.rs`, `services/instagram-archive/tests/library_restatements.rs`.
