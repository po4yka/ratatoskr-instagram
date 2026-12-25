# Capture intake

How the service accepts an explicit capture of one Instagram permalink, with or without the text of the post: as a command from the broker, which is the one way in. Platform and the clients behind it see the operation reports.

A capture sends no request to Instagram or Meta. The service knows of a captured post only its link and the text that the browser extension sent, and for a post of the connected account what its passes read.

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

- A capture is the owner and the shortcode of the permalink. `/p/X/` and `/reel/X/` are one capture, which keeps the permalink that came first.
- A second submission of the same post returns the existing capture with its id, its captured time and its note. A different captured time, note, client source or idempotency key does not change it. A text is added to it, see below.
- A different user or a different shortcode is a different capture.
- Two equal submissions at the same time both succeed and leave one capture.

## What a capture records

- The saved authority is always `explicit_user_capture`.
- The client source sets the acquisition method:

| Client source | Acquisition method |
|---|---|
| `ios_share_extension`, `android_share_target` | `share_extension` |
| `browser_extension` | `browser_extension` |
| `sent_link` | `sent_link` |
| `telegram` | Refused, because the contract has no method for it |

- The capture also keeps the client source, the canonical URL and the captured time that the user supplied.
- The transaction that creates a capture also adds it to the posts that [read-routes.md](read-routes.md) describes.
- The idempotency key is stored for correlation only. It is never part of the identity.

## The text of a post

- The text comes from the browser extension, which reads it from the page when the user clicks. Only a capture with the acquisition `browser_extension` can carry one. The service ignores a text that another acquisition carries.
- The contract type limits a text to 65,536 bytes. A text of white space only counts as no text.
- A text is evidence of the owner who sent it. It is stored with their capture, and no other owner sees it.
- Each different text of a capture is one row of `capture_texts` with its hash and its `captured_at`. The text with the newest `captured_at` is the current one, and the others are history. Of two texts with one time, the one that arrived later is current.
- A text that arrives again keeps its row and takes the newer `captured_at`. So an old text that the author restored becomes current again.
- `captured_at` is the clock of the browser. A clock that is ahead keeps its text current until that time passes or a newer capture passes it.
- A capture without a text never removes a known text. A saved link gets its text when the owner captures the post with the extension.
- No log line, metric or error message holds a text.

## A capture of an own post

- When the post is one of the connected account ([own-media-sync.md](own-media-sync.md)), the caption that Meta states is the known text of the table below. The text of the extension is stored, and does not replace it.
- An own post that has a fact already gets an `updated` fact where the table names a `captured` one.
- A removal of the capture removes the own post too, and a later pass does not bring it back.

## Capture command

The command is `social.capture.requested.v1` on `cmd.instagram.capture.requested.v1`. Its `acquisition` says how the user sent the post, and the capture keeps it:

| `acquisition` | The user | `captured_at` |
|---|---|---|
| `browser_extension` | Captured the open post in the browser extension | By the clock of the extension |
| `sent_link` | Sent the link itself. The command does not name the channel | By the clock of Platform, when it took the link |

Every other method is rejected.

One transaction does all of this for an accepted command:

- claims the broker inbox;
- creates or reuses the capture, and stores the text if there is one;
- writes one `capture_operations` row for the operation id, with the command id, the capture and the owner;
- writes the source fact that the table below names, see [social-source-publishing.md](social-source-publishing.md);
- appends one `platform.operation.reported.v1` outbox row, for tenant `user:<owner>` and correlation `operation:<operation id>`.

| The capture | Its text | Source fact | Report |
|---|---|---|---|
| New | Known | `captured`, with the operation id | `running`, stage `analysis` |
| New | Not known | `captured`, without the operation id | `succeeded`, stage `capture_preserved` |
| Exists | Known, from this command or an earlier one | `updated`, with the operation id | `running`, stage `analysis` |
| Exists | Not known | None | `succeeded`, stage `capture_preserved` |

- Both reports name the source as a `social.post`. After the report with the stage `analysis`, Knowledge ends the operation. When it already analysed this text, it answers with the analysis that exists.
- After the report with the stage `capture_preserved` the operation has ended.

The other rules are:

- A redelivery adds nothing, and a known operation id gets no second answer.
- A second operation for the same permalink gets its own row on the same capture, which keeps its first method and time.
- A post that the owner removed comes back when they capture its link again. The capture keeps its id, takes the time and the source of the new request, returns to the list, and the next captured fact is a new one. The removal erased the text, so the post has one again only when the new command brings it. This holds only for a command that Platform issued after the removal (`issued_at` of the envelope). `captured_at` does not decide it, because it can be the clock of a browser. After more than one removal, the latest one counts. A command that was issued before the removal and arrives after it is rejected and leaves the post removed, also when a privacy deletion erased the capture. Its operation ends as `failed` with `social.source.unavailable`.
- A command that names an operation and an owner, but a permalink that the service cannot map, gets one terminal `failed` report with code `social.source.unavailable`, not retryable, in the transaction of its inbox claim. No capture exists, so the report aggregates on the operation.
- A command that cannot be read or breaks its contract is rejected: the inbox records it and the bus stops delivering it.
- The counters `instagram_capture_accepted_total`, `instagram_capture_deduplicated_total` and `instagram_capture_rejected_total` count the commands by what they did.
- A database failure is not a rejection. The inbox claim rolls back, the delivery is retried and no report exists.

Tests: `crates/instagram-archive/tests/permalink.rs`, `crates/instagram-archive/tests/capture.rs`, `crates/instagram-archive/tests/capture_text.rs`, `crates/instagram-archive/tests/browser_command.rs`, `services/instagram-archive/tests/browser_capture_e2e.rs`, `services/instagram-archive/tests/nats_browser_capture.rs`.
