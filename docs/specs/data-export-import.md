# Data Export import

How the archive of an Instagram Data Export reaches the service, how the service inspects and parses it, what goes to analysis and when, and what the completeness report says. The lane is disabled by default. Only the owner of an upload can see its run and its report.

## Receipt

Platform takes the upload of a user, checks it, and lets its Edge deliver the archive to `POST /v1/data-exports` on the product listener. The headers, the media type and the ceiling come from the module `data_export_receipt` of `ratatoskr-social-contracts`. The part of Platform is in its `docs/specs/social-export-acceptance.md`.

- The listener is loopback only and trusts the claims of Edge: the user, the operation, the SHA-256 and the size of the archive. Every claim occurs exactly once. `x-correlation-id` has 1 to 200 characters. A header that this page does not name, for example `x-ratatoskr-session-kind`, is ignored.
- The route takes no credential. A request with an `Authorization` header is refused.
- The service checks the headers before it reads a byte of the body. A client that sent `Expect: 100-continue` gets the refusal in place of `100 Continue`.
- After any other refusal the service reads the rest of the body and discards it, for at most 512 MiB and 30 seconds, so that the client can read the answer.
- The body streams through a byte limit while the service computes its SHA-256. The digest and the size must be the stated ones. The exact bytes are stored under a content address before inspection starts, and the run records a `BlobRef` whose digest and length verify them.
- A stored object is private to the service and is never overwritten. If an object exists with other content, the delivery fails.
- A refused or broken delivery leaves no part of the archive in the staging folder. Only a process that is killed can leave one.
- A run is unique per owner and archive digest. The same archive again gives the existing run. Another owner who delivers the same bytes gets a separate run.
- The receipt binds the operation to the run in one transaction. An operation belongs to one run. The same archive under another operation binds that one too.

| Status | Code | Meaning |
|---|---|---|
| `202` | | The archive is stored and the operation is bound, also after a repeat. The body is empty |
| `400` | `instagram.data_export.invalid_claims` | A claim is missing, repeated or malformed, or `Content-Length` is not the stated size |
| `401` | `instagram.request.unauthenticated` | The request carries a credential |
| `408` | `instagram.data_export.incomplete` | The body broke off. Retryable |
| `409` | `instagram.data_export.operation_conflict` | The operation belongs to another run |
| `413` | `instagram.data_export.too_large` | More bytes than the limit |
| `415` | `instagram.data_export.not_a_zip` | Not exactly `application/zip` |
| `422` | `instagram.data_export.mismatch` | The body does not have the stated digest or size |
| `503` | `instagram.data_export.disabled`, `instagram.archive.unavailable` | The lane is disabled, or the service cannot store. Retryable |

Every refusal is a contract error envelope. Answers carry `Cache-Control: no-store`.

`GET /v1/capabilities` answers `{"service": "instagram", "capabilities": ["social_export.receipt"]}` while the lane is enabled, and an empty list while it is not. Platform offers the upload only after the first answer.

## End of the operation

The service reports the end of every bound operation with `platform.operation.reported.v1`, in the transaction that ends the run. An operation that is bound to a run that already ended gets its end with the receipt. Each operation gets exactly one.

- `succeeded` has one result of the kind `social_export.import` with the target `data_export:<run id>`. It says that the posts are in the archive. Their analysis comes later, in portions.
- A success has the warning `social_export.texts_not_read` when the export holds texts under a label that the parser does not know.
- `failed` has a message that says what the user can do. It is never retryable, because the same archive fails again.

| Code | Cause |
|---|---|
| `social_export.html_format` | The export has the format HTML |
| `social_export.saved_posts_missing` | No file of saved posts, for example one part of several, or an export without the category Saved |
| `social_export.several_exports` | More than one file of saved posts |
| `social_export.too_large` | A limit of the inspection |
| `social_export.damaged` | Not a complete ZIP file |
| `social_export.unsupported` | Any other archive that the service refuses or cannot read |
| `social_export.internal` | An error of the service itself |

## States

- A run goes `received`, `inspected`, `parsed`, `reconciled`, in that order. Every step is recorded as a transition.
- `reconciled` is terminal. It holds the parser identifier and the completeness report.
- A refused archive or a parser failure ends in the terminal state `failed` with a closed failure class. The run does not say which limit was exceeded. The archive stays and can still be verified, and the run leaves no normalized record and no source fact.
- A storage or database failure does not fail the run. The worker tries again on a later pass, and goes on with the other runs.
- A stored state that contradicts itself fails in every pass. The run then ends as `failed` with `import_inconsistent`.
- Every transition checks the current state, so a retry or a second worker cannot skip, reverse or repeat a step.

## Inspection

The service reads the ZIP metadata before any parser sees an entry. It refuses:

- an absolute path, a drive prefix, a `.` or `..` component, an empty component, a backslash or a NUL byte in a path, and a path that is not UTF-8;
- two entries with the same path;
- anything that is not a regular file or an empty folder entry, such as a link;
- encryption, and any compression except stored and deflate;
- a multi-disk archive, and local headers that disagree with the central directory;
- an archive over one of the limits below.

| Limit | Default |
|---|---|
| Received body | 512 MiB, which is also the highest value |
| Entries | 20000 |
| Path length | 1024 bytes |
| Path depth | 12 components |
| Compressed total | 512 MiB, which is also the highest value |
| Decompressed total | 20 GiB |
| Decompressed size of one entry | 64 MiB |
| Decompressed to compressed ratio | 200 |

- A ZIP64 directory is read, whatever the size of the archive. A folder entry is skipped after its path is checked.
- The size and ratio limits apply to the declared metadata and also to the bytes that decompression emits.
- An entry whose real size differs from its declared size is refused.
- The failure classes are `archive_malformed`, `archive_unsafe_path`, `archive_duplicate_entry`, `archive_unsupported_entry_type`, `archive_unsupported_encoding` and `archive_resource_limit`.
- Nothing is extracted to disk. The parser reads the one entry it needs into memory.

## Parsing

- One layout is supported: `instagram-json-saved-posts`. It is the one file whose path ends with `saved/saved_posts.json`, in any folder. Its parser is `instagram-saved-posts-json-v1`, and the run records both names.
- An archive without that file fails with `parser_html_format` when it holds the file as HTML, or holds HTML and no JSON. Otherwise it fails with `parser_saved_posts_missing`. Two such files fail with `parser_several_exports`.
- Broken JSON fails with `parser_invalid_json`, and another form of the file with `parser_unsupported_layout`.
- The file has two shapes, and an entry of either is read:
  - an object with the list `saved_saved_media`, whose entries have `string_map_data` or `string_list_data`. It holds no caption;
  - a bare list, whose entries have a `timestamp` and `label_values`. It holds the caption.
- The names of labels and keys follow the language of the account. So the post is found by the URL of its link, never by a label. An entry that links to two different posts stays unknown.
- The author is the user name in the one profile URL of the entry, else the value of the label `Username`. The older shape has it in `title`.
- The caption is the value of the label `Caption` and of no other. A caption, a title and a comment differ only in their label, and a wrong guess would show a text as the words of the author. A text under another label is not read, and the run gets the warning `caption_label_unknown`. So an account in another language has its posts without their texts.
- A caption that the contract refuses, because it is too long or has a control character, is left out with the warning `caption_unusable`.
- Instagram can write UTF-8 bytes as separate Latin-1 characters. A text or a key is repaired only when the whole of it decodes as UTF-8. Otherwise it stays as it is.
- A post that the file names twice is one record, with the newest time.
- The service never executes or renders an entry.
- Every normalized record has acquisition `data_export` and authority `export_observation`.
- Equivalent archives give the same ordered records, warnings, categories and digests, whatever the order of ZIP entries or JSON fields.
- An unknown section, record or field stays as raw evidence with a warning. The parser never presents it as native Saved authority. In the stored copy of an unknown record a NUL character is replaced by U+FFFD, because the database refuses it. The archive keeps the original.
- Not read are the collections (`saved_collections.json`): the archive and the report keep that file as an unknown section, but no post knows its collection. The own posts of the user in the export are not read either.

## Reconciliation

- A record matches existing media by provider identity or by canonical permalink. If the two point at different media, the record stays separate as a conflict. The media table is shared, so the match is not limited to the media of the owner. The published fact and the report belong to the owner only.
- Reconciling the same run again adds no record, raw record, relation, report, source fact or end of an operation.
- A record that came from a stronger source keeps its acquisition method and its authority.
- A conflicting record publishes no fact. Every other record is also listed by the read routes. The first run that names a post sets its author and its time there, and a later run changes neither. [read-routes.md](read-routes.md) describes the routes.
- Absence from an export changes nothing. A capture, a source or a relation that the export lacks stays as it is, and no tombstone, unsave, deletion, unavailable or removal fact is written.

## Text and time

- The text of a post belongs to the owner of the export. Another user who saved the same post does not see it.
- The time of the observation is the time at which the service received the archive. The export does not say when Instagram made it, so an old export that is uploaded late counts as new.
- Of two exports the newer observation wins. An export without the text of a post erases no text that another one gave.
- A text that the owner captured with the browser extension belongs to the capture, which is a separate source. An export never changes it.

## Portions

Knowledge pays for the analysis of every fact, and a first import can hold thousands of posts. So an import publishes nothing itself. It marks which posts are due, and the worker publishes them in portions.

- One owner gets at most 20 facts in any 60 minutes, which is 480 a day. `RATATOSKR__DATA_EXPORT__FACTS_PER_HOUR` sets the number, from 1 to 500. The limit holds for each owner and covers all of their exports together.
- The newest saved posts go first. The read routes show every post at once, whether its fact is published or not.
- A post is due when its content differs from the content that was published last. So the same archive again, or a later export with the same texts, publishes nothing.
- The first fact of a post is `social.source.captured.v1`, and a later one is `social.source.updated.v1`.
- The gauge `instagram_data_export_waiting_posts` shows how many posts of all owners wait.
- No priority and no daily budget exist. Facts of captures do not wait for a portion.

## Completeness report

Every reconciled run has one deterministic report:

- the parsed and unknown categories, and the warning codes;
- four sorted lists with a count each: `matched`, `export_only`, `capture_only` and `non_comparable`. The last one holds captures without a comparable identity;
- a fixed disclaimer: the export is one observation. It does not prove a complete account history or native Saved membership, and absence does not prove an unsave or a deletion.

The lists are sets, and each count equals the length of its list. The service never fills or hides a gap.

## Media in an export

A media path or URL in the export is only a reference. The import fetches no provider URL, does not store media as separate objects and runs no media helper. A media file gets a `media_bytes_reference_only` warning, and the record is never reported as a complete media backup.

[data-export-reprocessing.md](data-export-reprocessing.md) describes a later run over a stored archive.

Tests: `crates/instagram-archive/tests/export_shapes.rs`, `crates/instagram-archive/tests/export_facts.rs`, `crates/instagram-archive/tests/data_export.rs`, `crates/instagram-archive/tests/data_export/reconciliation.rs`, `crates/instagram-archive/tests/archive_filenames.rs`, `services/instagram-archive/tests/data_export_api.rs`.
