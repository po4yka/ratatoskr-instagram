# Read routes

What a user can read from the archive: their captured, own and imported posts, and their data exports. The product listener serves them under the prefix `/v1/instagram` for Platform's Edge, which proxies the path unchanged. The route in Edge belongs to `ratatoskr-platform`.

## Caller

- Edge authenticates the user and names them in the header `x-ratatoskr-user-id`, a UUID. A missing, repeated or malformed header is `401`.
- The listener is loopback only and trusts the header. Edge removes any `x-ratatoskr-` header that a client sends.
- Every query names the user. An object of another user and one that does not exist give the same `404`.

## Routes

| Route | Answer | Example |
|---|---|---|
| `GET /v1/instagram/posts` | A list of posts, newest `collected_at` first | [posts.json](../examples/read-routes/posts.json) |
| `GET /v1/instagram/posts/{source_id}` | One post | [post.json](../examples/read-routes/post.json) |
| `GET /v1/instagram/data-exports` | A list of data exports, newest `received_at` first | [data-exports.json](../examples/read-routes/data-exports.json) |
| `GET /v1/instagram/data-exports/{data_export_id}` | One data export | [data-export.json](../examples/read-routes/data-export.json) |

- Nothing else answers below the prefix. Another path is `404` and another method on a route is `405`. The command of the listener (`/v1/data-exports`) is outside the prefix, so Edge does not reach them through it.
- Every answer has `Cache-Control: no-store`.
- A time is a contract `WireTimestamp`: RFC 3339 in UTC with `Z`.
- Each example is the answer of the real handler to synthetic rows. A test fails when a file and the handler differ.

## Lists

- A list is `{"items": […], "next_cursor": "…"}`. `next_cursor` is `null` on the last page.
- `limit` is 1 to 100, default 25. `cursor` is opaque and belongs to the list that returned it.
- The cursor names the time and the identifier of the last row. Both never change, so a full walk visits each row once, also while an import writes. A row that arrives during a walk appears in it only if its place is still ahead.
- An unknown or repeated parameter, a value outside its rule and a cursor that does not decode are `400`. A route for one object takes no parameter.
- A page is one query, whatever its size, and starts from an index on the user and the page key.

## A post

| Member | Meaning |
|---|---|
| `source_id` | The `social_source_id` of the published facts |
| `permalink` | The canonical permalink |
| `author` | The display author that a data export names. `null` for a capture, because the browser extension sends none |
| `excerpt` | In a list: the first 280 characters of the text. `null` means that the archive has no text of the post |
| `text` | In one post: the whole text. `null` means that the archive has no text of the post |
| `collected_at` | The time of the capture, the time when an own post was published, or the time that the export gives for its entry |
| `media` | The known media items: `type` (`image`, `video`, `carousel`, `reel`, `unknown`) and `archived`, which says whether the archive holds the bytes. An own post has one item without bytes. Empty for a capture and for an entry of an export, because neither names one |
| `acquisition` | `method` and `saved_authority` as the published facts carry them, and `data_export_id`, the first export that named the post, or `null` |
| `availability` | `state` and `observed_at`. `available` with a time when Meta stated the own post or the owner captured a text, because the post existed then. The newer time counts. `unknown` and `null` otherwise |

- The text of an own post is the caption that Meta states ([own-media-sync.md](own-media-sync.md)). Otherwise it is the current text that the owner captured with the browser extension ([capture-intake.md](capture-intake.md)), as they sent it. A saved link without one has `null`, and an export names no text of a saved post.
- `method` is `official_api` for an own post, also a captured one, and `browser_extension` when the text is a captured one, as in the published facts.
- `saved_authority` is `authoritative_platform_state` with `official_api`, `explicit_user_capture` or `export_observation`. None says that the post is in the native Saved list of Instagram now. No member says so, because Instagram offers no interface that reads that list.
- A capture and an export are separate proofs with separate facts. A post that the user captured and also imported is two items with two `source_id` values.
- An imported post shows only what the export says about it. It has no media and no availability, also when the archive holds them from another source.
- An own post and its capture are one item, which keeps the `collected_at` that it got first.
- A post leaves the list when its capture is removed.
- A conflicting record of an export publishes no fact and is not listed.

## A data export

| Member | Meaning |
|---|---|
| `data_export_id` | The identifier of the import run |
| `state` | `received`, `inspected`, `parsed`, `reconciled` or `failed` |
| `received_at`, `size_bytes` | When the archive arrived, and its size |
| `failure` | The closed failure class of a failed run, or `null` |
| `records` | `null` before the parser ran. Then `posts`, `unknown_records` (entries it kept but did not understand) and `unknown_sections` (files that no parser reads) |
| `completeness` | `null` before the run is reconciled. Then the counts `matched`, `export_only`, `capture_only` and `not_comparable`, the `categories`, the `warnings` and the `disclaimer` of the completeness report |

[data-export-import.md](data-export-import.md) describes the states and the report.

## Refusals

Every refusal is a contract error envelope with a fixed sentence.

| Status | Code |
|---|---|
| `400` | `instagram.request.invalid` |
| `401` | `instagram.request.unauthenticated` |
| `404` | `instagram.post.not_found`, `instagram.data_export.not_found`, `instagram.route.not_found` |
| `405` | `instagram.request.method_not_allowed` |
| `503` | `instagram.archive.unavailable`, retryable |

No answer holds a credential, a local path, a blob reference, a digest, a note, an identifier of Knowledge, or an error text of the provider or the database.

Tests: `services/instagram-archive/tests/read_routes.rs`, `crates/instagram-archive/tests/library.rs`. `INSTAGRAM_ARCHIVE_UPDATE_EXAMPLES=1` writes the examples again.
