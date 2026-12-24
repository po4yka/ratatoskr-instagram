# Data Export import

How an owner uploads an Instagram Data Export archive, how the service inspects and parses it, and what the completeness report says. The lane is disabled by default. Only the owner of an upload can see its run and its report.

## Upload

- `POST /v1/data-exports` takes a body of type `application/zip` and a bearer credential.
- The credential maps to exactly one `user_ref`, and the service checks it before it reads any byte of the body. A missing, a malformed and an unknown credential get the same refusal, which reveals nothing.
- The request has no owner field. The archive and every record derived from it belong to the owner of the credential.
- The body streams through a byte limit while the service computes its SHA-256. The exact bytes are stored under a content address before inspection starts, and the run records a `BlobRef` whose digest and length verify them.
- A stored object is private to the service and is never overwritten. If an object exists with other content, the upload fails.
- A receipt is unique per `(user_ref, archive_digest)`. The same owner gets the existing run back, however the stream was cut into chunks. Another owner who uploads the same bytes gets a separate run.

| Status | Code | Meaning |
|---|---|---|
| `202` | | A new run |
| `200` | | A replay by the same owner |
| `400` | `archive_stream_failed` | The body stream broke |
| `401` | `invalid_data_export_credential` | No usable credential |
| `409` | `immutable_blob_conflict` | The stored object disagrees with its evidence |
| `413` | `archive_too_large` | More bytes than the limit. No object and no run are created |
| `415` | `archive_type_refused` | Not `application/zip` |
| `500` | `internal_error` | Any other failure |
| `503` | `data_export_unavailable`, `archive_storage_failed` | The lane is disabled, or storage failed |

## Run status

`GET /v1/data-exports/{run_id}` returns the state and the report to the owner. [read-routes.md](read-routes.md) describes the routes that Edge proxies for a user. An unknown run and a run of another owner both get the same `404` `data_export_not_found`, with no count, identifier, URL, warning or digest. Answers carry `Cache-Control: no-store`.

## States

- A run goes `received`, `inspected`, `parsed`, `reconciled`, in that order. Every step is recorded as a transition.
- `reconciled` is terminal. It holds the parser identifier and the completeness report.
- A refused archive or a parser failure ends in the terminal state `failed` with a closed failure class. The run does not say which limit was exceeded. The archive stays and can still be verified, and the run leaves no normalized record and no source fact.
- A storage or database failure does not fail the run. The worker tries again on a later pass.
- Every transition checks the current state, so a retry or a second worker cannot skip, reverse or repeat a step.

## Inspection

The service reads the ZIP metadata before any parser sees an entry. It refuses:

- an absolute path, a drive prefix, a `.` or `..` component, an empty component, a backslash or a NUL byte in a path, and a path that is not UTF-8;
- two entries with the same path;
- anything that is not a regular file, such as a link;
- encryption, and any compression except stored and deflate;
- a multi-disk archive, a ZIP64 directory, and local headers that disagree with the central directory;
- an archive over one of the limits below.

| Limit | Default |
|---|---|
| Received body | 5 GiB |
| Entries | 20000 |
| Path length | 1024 bytes |
| Path depth | 12 components |
| Compressed total | 5 GiB |
| Decompressed total | 20 GiB |
| Decompressed size of one entry | 64 MiB |
| Decompressed to compressed ratio | 200 |

- The size and ratio limits apply to the declared metadata and also to the bytes that decompression emits.
- An entry whose real size differs from its declared size is refused.
- The failure classes are `archive_malformed`, `archive_unsafe_path`, `archive_duplicate_entry`, `archive_unsupported_entry_type`, `archive_unsupported_encoding` and `archive_resource_limit`.
- Nothing is extracted to disk. The parser reads the one entry it needs into memory.

## Parsing

- One layout is supported: `instagram-json-saved-posts`, the file `your_instagram_activity/saved/saved_posts.json`. Its parser is `instagram-saved-posts-json-v1`, and the run records both names.
- The service never executes or renders an entry.
- Every normalized record has acquisition `data_export` and authority `export_observation`.
- Equivalent archives give the same ordered records, warnings, categories and digests, whatever the order of ZIP entries or JSON fields.
- An unknown section, record or field stays as raw evidence with a warning. The parser never guesses, and never presents it as native Saved authority.
- An archive without the supported layout fails with `parser_unsupported_layout`. Broken JSON fails with `parser_invalid_json`.

## Reconciliation

- A record matches existing media by provider identity or by canonical permalink. If the two point at different media, the record stays separate as a conflict. The media table is shared, so the match is not limited to the media of the owner. The published fact and the report belong to the owner only.
- Reconciling the same run again adds no record, raw record, relation, report or source fact.
- A record that came from a stronger source keeps its acquisition method and its authority.
- Each record that publishes a fact is also listed by the read routes. The first run that names a post sets its author and its time there, and a later run changes neither. [read-routes.md](read-routes.md) describes the routes.
- Absence from an export changes nothing. A capture, a source or a relation that the export lacks stays as it is, and no tombstone, unsave, deletion, unavailable or removal fact is written.

## Completeness report

Every reconciled run has one deterministic report:

- the parsed and unknown categories, and the warning codes;
- four sorted lists with a count each: `matched`, `export_only`, `capture_only` and `non_comparable`. The last one holds captures without a comparable identity;
- a fixed disclaimer: the export is one observation. It does not prove a complete account history or native Saved membership, and absence does not prove an unsave or a deletion.

The lists are sets, and each count equals the length of its list. The service never fills or hides a gap.

## Media in an export

A media path or URL in the export is only a reference. The import fetches no provider URL, does not store media as separate objects and runs no media helper. A media file gets a `media_bytes_reference_only` warning, and the record is never reported as a complete media backup.

[data-export-reprocessing.md](data-export-reprocessing.md) describes a later run over a stored archive.

Tests: `crates/instagram-archive/tests/data_export.rs`, `crates/instagram-archive/tests/data_export/reconciliation.rs`, `crates/instagram-archive/tests/archive_filenames.rs`, `services/instagram-archive/tests/data_export_api.rs`.
