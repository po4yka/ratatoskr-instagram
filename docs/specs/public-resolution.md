# Public resolution

How the service asks Meta's public oEmbed endpoint about a captured permalink, and how each Platform operation gets its final report.

## The surface

- The only access path is the `instagram_oembed` Graph endpoint. There is no scraping of private pages, no authenticated crawling, no browser session state and no hidden API.
- A request carries the canonical permalink (`/p/<shortcode>/`, `/reel/<shortcode>/` or `/tv/<shortcode>/`) and an app access token.
- The connect timeout is 3 seconds and the total timeout is 10 seconds. No redirect is followed. A body stops at 256 KiB.
- The access token never appears in `Debug` output, an error text or a log line.

One pure function maps the answer to an outcome:

| Answer | Outcome | Recorded observation |
|---|---|---|
| `200` with a JSON object | Payload | `available` |
| `200` with anything else, or an unlisted status | Unavailable | `resolution_failed` |
| `400` | Unsupported | `unsupported` |
| `403` | Private | `private` |
| `404` | Deleted | `deleted` |
| `401`, `429`, `5xx` | Temporarily unavailable | `temporarily_unavailable` |
| Transport failure, or a body over the limit | Transport failure | `resolution_failed` |

- A `401` means that Meta rejected the token of the service. It also logs an error and raises `instagram_public_resolution_credential_rejected_total`.
- A `5xx` or a timeout is never reported as deleted, and no kind is rewritten into another one.

## A successful resolution

- The raw body is stored byte for byte before normalization. The row has the kind `oembed_response`, a content hash, a size and an observation time.
- Each success appends exactly one revision with the parser version `instagram.oembed.v1`. Nothing updates or deletes an older revision. All of them stay readable in order, and the media row points at the newest.
- Normalization is deterministic: the same payload always gives the same values. The record takes only the media type that the permalink kind implies.

| Permalink | Media type |
|---|---|
| `/p/` | `unknown` |
| `/reel/` | `reel` |
| `/tv/` | `video` |

- The answer of the endpoint serves one purpose: it shows whether the post is available. Every field of it, such as the title, the author, the dimensions, a thumbnail or the embed markup, stays only in the raw revision. The service never guesses a column from it.
- A capture has no text. Meta allows the oEmbed answer only for showing the post, so neither the title nor the embed markup becomes a text of the archive or of a fact. The fact has no `text`, never an empty one.
- A text that another source gave to the media row stays when a capture resolves. An import keeps its own row, which a capture never touches.
- A capture is therefore a saved link. Its operation ends with the success report of this service (`succeeded`, stage `capture_preserved`), because there is no text that Knowledge could analyse. The service never hands the operation over. The user gets the permalink, the time of the capture and the availability. The read routes mark it with `"text": null`.
- The media row records acquisition `public_resolution`, authority `explicit_user_capture` and the collapsed upstream status. A public answer proves nothing about the native Saved list.
- The capture links to the media row and becomes `resolved`. Its captured time, note and canonical URL do not change.

## A failed resolution

- The service appends one availability observation and moves the capture to `unavailable`. It creates no media row and no revision.
- Earlier revisions stay as they are.

## The resolution worker

- The worker claims captures that are due and have an operation without a report. It makes one request per attempt.
- A temporary outcome or a transport failure only schedules the next attempt: 30 seconds, 2 minutes, 8 minutes and 30 minutes after the first four failures. No observation and no terminal state is written.
- The fifth such failure concludes the capture as `unavailable` with a `temporarily_unavailable` observation. The number of attempts comes from `RATATOSKR__PUBLIC_RESOLUTION__MAX_ATTEMPTS`, 5 by default.
- Every operation of a concluded capture gets exactly one report:

| Outcome | Report |
|---|---|
| Resolved | Success, with the result `social_source:<identity>` |
| Deleted | Failure `social.source.deleted`, not retryable |
| Private, unsupported, unavailable | Failure `social.source.unavailable`, not retryable |
| Temporary failures ran out | Failure `social.source.unavailable`, retryable |

- Two operations for one permalink share one request, and each gets its own report.
- The statement that guards the outbox insert also sets `reported_at`. A rerun, or a start after a crash between resolution and report, only reports. It does not fetch again.

## Configuration

- `RATATOSKR__PUBLIC_RESOLUTION__ACCESS_TOKEN_PATH` is required with the bus. The service reads the file once at startup into a secret. Without it the configuration is invalid, and the exit code is 78.
- The endpoint is `https` on `graph.facebook.com` or `graph.instagram.com`. Anything else is refused with the name of the key and without the value.

[re-resolution-jobs.md](re-resolution-jobs.md) describes later refreshes, which follow the same rules.

Tests: `crates/instagram-archive/tests/resolution.rs`, `crates/instagram-archive/tests/public_surface.rs`, `crates/instagram-archive/tests/capture_resolution.rs`, `crates/instagram-archive/tests/config.rs`, `services/instagram-archive/tests/browser_capture_e2e.rs`.
