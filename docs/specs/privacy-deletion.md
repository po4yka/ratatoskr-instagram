# Privacy deletion

How the service erases one capture or one connected account for its owner, without touching what other records still hold. These are library functions. Planned: a command or a route that starts them. No route or worker calls them today.

## Inventory

- The deletion inventory is a closed list. It holds every table of `instagram_archive` and the four blob classes: Data Export archives, provider media, raw responses and user uploads.
- Deletion of a capture and deletion of a connection each give every class one action: `delete`, `detach`, `retain_audit`, `retain_shared` or `not_applicable`.
- A test compares the inventory with the schema and fails with the name of a missing, unknown or duplicate class. A new table cannot escape the policy unnoticed. Planning itself does not repeat this check.

## An operation

- An operation has a stable id, an owner and a target. A target that does not exist and one of another owner get the same refusal, and nothing changes.
- The preview lists the classes with their actions and changes nothing. Apply builds the same list. The count is 1 for the class of the target and 0 for every other class.
- Apply locks the target and commits everything in one transaction: the removed rows, the detached references, the content-free audit rows, the removal guard, the blob tasks and the outbox facts.
- A repeated operation returns its stored result and adds nothing. The same id for another owner or target is refused. Planned: apply also refuses a target that changed after the preview.
- The operation is `complete` at once, or `pending_blob_deletion` until its blob tasks finish. [media-retention.md](media-retention.md) describes those tasks.

## Removal facts

- When a deletion removes the last holding of a source, it appends exactly one `social.source.removed.v1` with the reason `user_requested`. The erasure, the removal guard and the outbox row commit together.
- For a capture, another capture of the same source by the same owner suppresses the fact. For the media of a connection, any capture that uses it suppresses the fact and keeps its provenance.
- Planned: a remaining own-media or Data Export holding suppresses the fact too. Today the fact is written although such a holding remains.
- After the deletion of a capture, the media and its evidence stay when another capture uses them, when they belong to a connected account, or when the media came from a Data Export. After the deletion of a connection, only a capture keeps them.
- The capture leaves the read routes in the same transaction. A post that a data export named stays, because it is a source of its own.
- An earlier outbox row of the erased record is deleted too, except a removal that is not acknowledged yet.
- The fact holds no URL, caption, note, raw body, credential or private path. It never involves another owner.
- A completed operation proves that the removal is recorded, not that Knowledge consumed it. [removal-acknowledgement.md](removal-acknowledgement.md) covers that part.

## Late completions

After a removal guard exists, a Knowledge completion for the same source creates no analysis link and does not make the source live again. A repeated completion adds nothing. A capture that Platform issued after the removal ends the guard. An older one that arrives late is refused. When the same source is removed more than once, the guard holds the time of the latest removal.

Tests: `crates/instagram-archive/tests/privacy_deletion.rs`, `crates/instagram-archive/tests/publishing/item9.rs`.
