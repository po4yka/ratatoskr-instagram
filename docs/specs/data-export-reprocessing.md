# Data Export reprocessing

How an operator classifies the records of a finished Data Export run again under an exact parser version. It is a mode of the service binary, `reprocess-export dry-run|apply`, and it has no HTTP route. Its output is one JSON document on stdout. Diagnostics go to stderr.

## Input

- The command names the owner, the import run and the parser. `apply` also needs an operation id, and `dry-run` refuses one.
- The parser must be registered for the detected layout. Today that is only `instagram-saved-posts-json-v1` for `instagram-json-saved-posts`. An unknown parser is refused, and there is no fallback.
- The run must belong to the owner and be `reconciled`.
- Only a Data Export run of this service is accepted. The command never reads a legacy monolith, another repository or another database, and it runs no schema or data migration.
- `apply` is refused with exit code 78 unless `RATATOSKR__REPROCESSING__ENABLED=true`. A wrong command line exits with 2.

The library also has a check that compares archive bytes with the digest and the length of the receipt, and refuses before any planning. Planned: the command calls it. Today the command repeats the classification of the stored records. It does not read or parse the archive again, and the digest of every item is empty.

## Plan

- `dry-run` and `apply` build the same report: ordered items with a classification, counts, warnings, conflicts, completeness evidence, a plan fingerprint and a state fingerprint. Only the operation identity and the timestamps can differ.
- The classifications are `normalized`, `unknown_record`, `unknown_section`, `conflict`, `warning` and `omitted`.
- `dry-run` writes nothing: no row, blob, outbox event or checkpoint.
- The report never holds a raw body, a note, a credential, a private path or archive bytes.

## Apply

- An operation id belongs to one owner. One invocation applies at most `RATATOSKR__REPROCESSING__MAX_ITEMS_PER_INVOCATION` items and commits them with their checkpoint in one transaction.
- A later invocation with the same id continues after the last committed item. It is refused if the import run, the plan fingerprint or the state fingerprint changed.
- An interrupted operation ends with the same report and the same row counts as one that ran without a stop. No item runs twice.
- A completed operation returns its report again and adds nothing.
- Apply records the outcome of each item. Planned: the projection changes and the outbox facts of an item commit with its outcome. Today apply writes neither.

## What stays

- The import run, its receipt, its archive reference, its transitions, its parser identifier, its report, its raw records and its earlier revisions do not change. Reprocessing keeps its state in tables of its own.
- A record that a parser no longer emits is `omitted`. The library reports it, but the command never produces one while it repeats the stored records. An omission deletes no capture, media, revision, raw evidence or source fact, and it adds no removal or unavailable fact.
- Data Export records keep acquisition `data_export` and authority `export_observation`.

Tests: `crates/instagram-archive/tests/data_export_reprocessing.rs`, `services/instagram-archive/tests/reprocess_export.rs`.
