# Privacy deletion

How the service erases one capture or one connected account for its owner, without touching what other records still hold. These are library functions. Planned: a command or a route that starts them. No route or worker calls them today.

## Inventory

- The deletion inventory is a closed list. It holds every table of `instagram_archive` and the one blob class, the Data Export archives.
- Deletion of a capture and deletion of a connection each give every class one action: `delete`, `detach`, `retain_audit`, `retain_shared` or `not_applicable`.
- A test compares the inventory with the schema and fails with the name of a missing, unknown or duplicate class. A new table cannot escape the policy unnoticed. Planning itself does not repeat this check.

## An operation

- An operation has a stable id, an owner and a target. A target that does not exist and one of another owner get the same refusal, and nothing changes.
- The preview lists the classes with their actions and changes nothing. Apply builds the same list. The count is 1 for the class of the target and 0 for every other class.
- Apply locks the target and commits everything in one transaction: the removed rows, the detached references, the content-free audit rows, the removal guard and the outbox facts.
- A repeated operation returns its stored result and adds nothing. The same id for another owner or target is refused. Planned: apply also refuses a target that changed after the preview.
- The operation is `complete` at once. No blob waits for a deletion: a capture has none, and the archive of a Data Export is not a part of either target.

## Removal facts

- When a deletion removes the last holding of a source, it appends exactly one `social.source.removed.v1` with the reason `user_requested`. The erasure, the removal guard and the outbox row commit together.
- The deletion of a capture always appends the fact, because a capture is the one holding of its source. It erases the capture, its texts, notes, operations, analysis links and earlier facts.
- The deletion of a connection erases the media of the account with its revisions, its raw answers and one source for each item. It touches no capture.
- The media that a Data Export named stays after both deletions.
- The capture leaves the read routes in the same transaction. A post that a data export named stays, because it is a source of its own.
- An earlier outbox row of the erased record is deleted too, except a removal that is not acknowledged yet.
- The fact holds no URL, caption, note, raw body, credential or private path. It never involves another owner.
- A completed operation proves that the removal is recorded, not that Knowledge consumed it. [removal-acknowledgement.md](removal-acknowledgement.md) covers that part.

## Late completions

After a removal guard exists, a Knowledge completion for the same source creates no analysis link and does not make the source live again. A repeated completion adds nothing. A capture that Platform issued after the removal ends the guard. An older one that arrives late is refused. When the same source is removed more than once, the guard holds the time of the latest removal.

Tests: `crates/instagram-archive/tests/privacy_deletion.rs`, `crates/instagram-archive/tests/publishing/item9.rs`.
