# Social source publishing

Which source facts the service publishes, what they contain, and how the outbox delivers them. Knowledge and Platform consume these events.

## When a fact is written

| Event | Trigger |
|---|---|
| `social.source.captured.v1` | A source is preserved for the first time |
| `social.source.updated.v1` | The content of a published source changed, or an operation waits for the analysis of a captured text |
| `social.source.removed.v1` | A user removed the last local holding |
| `platform.operation.reported.v1` | An operation report. See [capture-intake.md](capture-intake.md) |
| `platform.notification.raised.v1` | An account needs a new token. See [official-account-connection.md](official-account-connection.md) |

- The fact commits in the transaction that writes the state change. If that transaction rolls back, no fact exists.
- A capture gets exactly one captured fact, in the transaction that creates it, also when it has no text. A capture of an own post that has a fact already gets an updated one instead.
- An own post waits for its fact, because a pass publishes only a few. See [own-media-sync.md](own-media-sync.md).
- A replay, a repeated pass over the own posts and a repeated reconciliation add none.
- Another capture of the same post publishes an update when a text of the post is known, also when that text did not change, because the update carries the operation that waits for Knowledge. Without a known text it publishes nothing.
- An update carries the whole current snapshot. A consumer needs no earlier event.
- Absence from a Data Export publishes nothing. It removes nothing and changes no upstream availability.

## Identity

- `event_id` is a UUIDv7 that is made when the fact is recorded. It never comes from `captured_at` or from the command, and a new capture never uses an old id again. Knowledge orders a removal against a capture by the time inside it.
- `social_source_id` is a lowercase UUID that stays the same for every fact about one source of one owner.
- For a capture and an own post it comes from the owner and the shortcode of the permalink, so both are one source, and `/p/X/` and `/reel/X/` are one too. For Data Export it comes from the owner and the provider media identity, whatever the permalink.
- Two owners of the same post have different ids. Their `external_post_id` is the same.

## Snapshot

- It carries the permalink, the provider identity as `external_post_id` (the shortcode for a capture and an own post), the owner, the text, a content digest, the raw evidence as a `BlobRef` in `raw_blob` (only for Data Export), the acquisition method, the saved authority and the upstream availability.
- The acquisition method comes from the stored record. A value outside the contract vocabulary fails construction, and nothing is published.

| Lane | Acquisition | Authority |
|---|---|---|
| Capture | `browser_extension` when the text is known. Without one `share_extension`, `browser_extension` or `sent_link`, as the user first sent the post | `explicit_user_capture` |
| Own post, also a captured one, unless only the capture has a text | `official_api` | `authoritative_platform_state` |
| Data Export | `data_export` | `export_observation` |

- A fact of a capture carries an `operation_id` exactly when the command that caused it waits for the analysis of a text. That member asks Knowledge to end the operation. Without a text there is nothing to analyse, so the service ends the operation itself. A fact of the other lanes carries none.
- No field claims membership of the native Saved list or a complete account history.
- The author is never set today. The publication time is set only when the provider gave one, which is an own post. It is never inferred from the capture time.
- Media bytes are not archived, so the media list is empty. The snapshot is `partial` with a warning that names the gap, `social.source.media_not_archived`, or `social.source.export_observation_partial` for Data Export. A provider URL never becomes a `BlobRef`, and no bytes are embedded.
- A capture without a text also has the warning `social.source.text_not_captured`, unless Meta stated the post.
- The upstream availability is always `available`. It means that Meta stated the post, or that the user had it in front of them or its link in hand, at `captured_at`. Nobody asks Instagram about a captured post of another account, so it is not a statement about the post after that time. The contract has no value for "not known".
- `captured_at` is the newest of the time of the capture, the time of its current text and the time when Meta last stated the post.
- The capture note and other private capture data never appear in a payload, a header or a log line.

## Content digest

The digest of the snapshot of a capture or an own post is the SHA-256 of the canonical JSON of this object:

```text
{"domain":"instagram.snapshot-content","permalink":<canonical permalink>,
 "external_post_id":<shortcode>,"caption":<text or null>,
 "upstream":"available","media":[]}
```

- One function computes it from the snapshot. The digest depends on the post and the text, not on the time or the operation. A capture without a text has the `caption` `null`. Another text gives another digest, and the same text gives the same one.
- A Data Export digest covers the normalized record.

## Removals

- Only library functions write a removal today. Planned: a route or a command that starts one.
- A tombstone and its removal fact commit together, and a second tombstone of the same capture adds nothing.
- When the owner captures a removed post again, the service publishes a captured fact with the new time. Knowledge accepts it, because its `event_id` is later than the one of the removal.
- A removal deletes the texts of the capture and its captured and updated facts from the outbox, also a fact that no relay published yet. The archive then holds no copy of the text.
- The fact holds only the source identity, the owner, the reason and the removal time. It says nothing about a deletion on Instagram or about the native Saved list.
- [privacy-deletion.md](privacy-deletion.md) says when a remaining holding suppresses the fact.
- The service reports local erasure and the delivery of the removal separately. It never reports data in Knowledge as deleted without evidence from Knowledge.

## Delivery

- The relay publishes through JetStream to `evt.<event_type>`, with the event id as `Nats-Msg-Id`. A row counts as published only after the JetStream acknowledgement.
- Only the five event types above can be published. The schema refuses to store another subject. The service takes the subject and the message id of a row from its envelope.
- Delivery is at least once. A crash between delivery and marking sends the same bytes again, so consumers deduplicate by `event_id`.
- A transient failure leaves the row unpublished with an attempt count and a backoff of 2 to 300 seconds. The relay never gives up on the row. A row in backoff is not selected, so it cannot hold back the rows after it.
- An envelope larger than the server's `max_payload` minus 1 KiB is undeliverable. The row gets `undeliverable_at` and a `last_error`, and is never selected again. The gauge `instagram_outbox_undeliverable` counts such rows. The relay continues with the next rows.
- A published captured or updated fact stays in the outbox. A published operation report and a published notification are deleted after 7 days. [service-runtime.md](service-runtime.md) gives the reason.
- Without a bus there is no publisher and the rows stay unpublished. The configuration requires a bus.

## Completions from Knowledge

The library can handle `knowledge.analysis.completed.v1` through the inbox. Planned: a broker consumer for it. The service subscribes to no such event today. The rules are:

- A completion links to a capture only when the owner, the `social_source_id` and the `content_digest` match one live capture and its current snapshot. A completion for an older digest is recorded as skipped.
- The link holds the capture id, the digest and the completion time. The analysis stays in Knowledge.
- The same envelope id never creates a second link.
- A completion after a tombstone is recorded as skipped and creates no link.

Tests: `crates/instagram-archive/tests/publishing.rs`, `crates/instagram-archive/tests/publishing/item9.rs`, `crates/instagram-archive/tests/capture_text.rs`, `crates/instagram-archive/tests/snapshot_digest.rs`, `crates/instagram-archive/tests/messaging_tables.rs`, `crates/instagram-archive/tests/removal_ack.rs`, `services/instagram-archive/tests/nats_transport.rs`.
