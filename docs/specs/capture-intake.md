# Capture intake

How the service accepts an explicit capture of one Instagram permalink: over HTTP on the product listener, and as a browser command from the broker. Platform and the clients behind it see the answers and the operation reports.

## Canonical permalink

- Accepted schemes are `http` and `https`. Accepted hosts are `instagram.com`, `www.instagram.com`, `m.instagram.com`, `l.instagram.com`, `instagr.am` and `www.instagr.am`.
- Accepted paths are `/p/<shortcode>`, `/reel/<shortcode>`, `/reels/<shortcode>` and `/tv/<shortcode>`. A username segment can stand in front, and any query or fragment can follow.
- The result is always `https://www.instagram.com/{p|reel|tv}/{shortcode}/`. The scheme becomes `https`, the host becomes `www.instagram.com`, `/reels/` becomes `/reel/`, the username, the query and the fragment go away, and the path ends with a slash.
- The case of the shortcode is kept. A shortcode has 1 to 64 letters, digits, `-` and `_`.
- The same input always gives the same result.

A URL that is not such a permalink is refused with one reason, and it creates no capture:

| Reason | Example |
|---|---|
| Malformed | Not an absolute `http` or `https` URL |
| Foreign host | A host outside the list |
| Not a permalink | A profile, a story, explore, a tag page, login |
| Unsupported authority | Credentials or an explicit port in the URL |
| Invalid shortcode | A missing, too long or invalid shortcode |

## Identity

- A capture is the pair `(user_ref, canonical_url)`.
- A second submission of the same pair returns the existing capture with its id, its captured time and its note. A different captured time, note, client source or idempotency key does not change it.
- A different user or a different canonical URL is a different capture.
- Two equal submissions at the same time both succeed and leave one capture.

## What a capture records

- The saved authority is always `explicit_user_capture`.
- The client source sets the acquisition method:

| Client source | Acquisition method |
|---|---|
| `ios_share_extension`, `android_share_target` | `share_extension` |
| `browser_extension` | `browser_extension` |
| `telegram` | Refused, because the contract has no method for it |

- The capture also keeps the client source, the canonical URL and the captured time that the user supplied.
- The transaction that creates a capture also adds it to the posts that [read-routes.md](read-routes.md) describes.
- The idempotency key is stored for correlation only. It is never part of the identity.

## Recording an unavailable source

The library function that records an unavailable outcome keeps the attempt truthful:

- It appends an availability observation with the kind and the time. A second outcome appends a second observation.
- A capture in `accepted` or `resolved` becomes `unavailable`. The canonical URL, the captured time and the note stay as they were.
- It creates no media row and invents no content.
- An unknown capture id is a not-found error, and nothing is written.

[public-resolution.md](public-resolution.md) describes how the resolver reaches these outcomes.

## `POST /v1/captures`

The product listener takes `user_ref`, `platform` (always `instagram`), `canonical_url`, `captured_at` (RFC 3339), `source`, an optional `note` and an optional `Idempotency-Key` header.

| Status | Meaning |
|---|---|
| `201` | The capture is new |
| `200` | The capture existed, and the answer marks it as reused |
| `400` | Refused: `invalid_request` (body or timestamp), `unknown_platform`, `unsupported_client_source` or `unsupported_url` |
| `500` | `internal_error` |

A refused request stores no capture. An answer never contains a database error or an internal detail.

## Browser capture command

One transaction does all of this for an accepted command:

- claims the broker inbox;
- creates or reuses the capture;
- writes one `capture_operations` row for the operation id, with the command id, the capture and the owner, and `reported_at` unset;
- makes the capture due for resolution through `next_resolution_at`;
- appends one `platform.operation.reported.v1` outbox row with a complete `EventEnvelope`, status `queued` and stage `capture_queued`, for tenant `user:<owner>` and correlation `operation:<operation id>`.

The other rules are:

- A redelivery adds nothing.
- A second operation for the same permalink gets its own row on the same capture. If that capture is `unavailable`, it returns to `accepted` with zero resolution attempts.
- A post that the owner removed comes back when they capture its link again. The capture keeps its id, takes the time and the source of the new request, returns to the list and is resolved again, and the next captured fact is a new one. This holds only for a capture that is later than the removal. An older one leaves the post removed, and its operation ends as `failed` with `social.source.unavailable`.
- A command that names an operation and an owner, but a permalink that the service cannot map, gets one terminal `failed` report with code `social.source.unavailable`, not retryable, in the transaction of its inbox claim. No capture exists, so the report aggregates on the operation.
- A command that cannot be read or breaks its contract is rejected: the inbox records it and the bus stops delivering it.
- A database failure is not a rejection. The inbox claim rolls back, the delivery is retried and no report exists.

Tests: `crates/instagram-archive/tests/permalink.rs`, `crates/instagram-archive/tests/capture.rs`, `crates/instagram-archive/tests/browser_command.rs`, `services/instagram-archive/tests/capture_api.rs`.
