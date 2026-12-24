# Removal acknowledgement

How the service repeats a `social.source.removed.v1` event until Knowledge answers that it handled the removal. Knowledge and the operator can see it. The outbox columns are in [archive-schema.md](archive-schema.md).

## Resending

- Every 5 seconds the service looks for removals that are published, not acknowledged and due. It queues each again: it clears `published_at`, raises `resend_count` by one and starts the attempts and the age of the row again.
- The relay then publishes the stored bytes, under the same `event_id` and so the same `Nats-Msg-Id`.
- A removal is due when `delay * 2^resend_count` has passed since its last publish. The wait never exceeds the cap. With the defaults the waits are 10, 20, 40, 80, 160 and 320 minutes, and then 6 hours each.
- Only an acknowledgement ends the resends.
- A queued repeat is an unpublished row like any other until the bus takes it. If the bus refuses it, the relay tries it again, and the check `outbox` can fail because of it.
- A published removal that waits for Knowledge is not unpublished work, so the unpublished depth does not count it. The gauges `instagram_unacknowledged_tombstones` and `instagram_oldest_unacknowledged_tombstone_age_seconds` show it.

| Key | Default | Range |
|---|---|---|
| `RATATOSKR__TOMBSTONE__RESEND_AFTER_SECONDS` | 600 | 30 to 86400 |
| `RATATOSKR__TOMBSTONE__RESEND_CAP_SECONDS` | 21600 | The delay above to 604800 |

A value outside its range is refused with the name of the key and without the value.

## Acknowledging

- An acknowledgement sets `acknowledged_at` and `ack_outcome` (`applied` or `refused`) on the removal with the same event id, when the tenant of its envelope equals the owner in the acknowledgement.
- An unknown id, a row of another tenant and a row that is not a removal change nothing. The broker delivery is still acknowledged. A second acknowledgement of a row changes nothing.
- `refused` also stops the resends. It logs one ERROR line without content and raises `instagram_tombstone_refused_total`.

## The consumer

- The service consumes the durable `ratatoskr_instagram_deletion_acks` on `ratatoskr_events`. The filter is `evt.knowledge.deletion.acknowledged.v1`, with explicit acknowledgement and an ack wait of 30 seconds.
- It checks these values before it reports ready, and it never creates the durable. With another filter or ack wait, the consumer does not start and the process does not become ready.
- The inbox records each delivery in the transaction of its change, as `applied`, `skipped` or `rejected`. A database failure records nothing, and the bus delivers the message again.
- A message that is not a valid acknowledgement from `ratatoskr-knowledge` is rejected, and the bus stops delivering it.
- Readiness does not wait for Knowledge to answer.

## Privacy deletion

A privacy deletion removes the outbox rows of the erased record, but it keeps every removal that Knowledge has not acknowledged.

Apart from that, the service deletes a removal 7 days after its last publish when Knowledge answered `applied`. A refused removal stays.

Tests: `crates/instagram-archive/tests/removal_ack.rs`, `crates/instagram-archive/tests/removal_ack_gauges.rs`, `services/instagram-archive/tests/deletion_acks.rs`.
