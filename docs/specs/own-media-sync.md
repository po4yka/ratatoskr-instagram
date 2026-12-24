# Own-media sync

How the service reads the media catalogue of a connected account through the official API. The product does not offer it: the scheduler is disabled by default and needs the OAuth lane. The results reach Knowledge as source facts.

## Before any request

- A run checks the connection state and the current `own_media_read` capability before it opens the credential or asks for media.
- If the capability is not available, the run ends as `capability_noop`. It records the observed reason and the capability generation, makes no provider request, and changes neither the watermark nor the visible media.
- An older generation that was available does not count. If the capability is no longer available, an open run is closed as `failed` with the reason `capability_changed`. If it is available in a newer generation, a pass refuses the open run and leaves it open.

## Schedule and progress

- A pass runs every 3600 seconds by default and takes at most 8 accounts. The first pass starts one interval after the service starts.
- One account has at most one open run.
- Each page request takes one unit of the run's call budget first. After each accepted page, the staged items and the continuation cursor commit together.
- A run stops at 8 pages in one pass or 8 calls in total by default, and becomes `retryable`. A network failure, a rate limit and a server error do the same.
- A later pass continues the same run from its cursor. It never starts a second one beside it.
- Without budget there is no request. The last cursor stays, and no authority or watermark moves. The budget belongs to the run, so a later pass does not refill it.
- Any other provider failure ends the run as `failed`.

## Watermark

- The provider returns the newest media first.
- The first run of an account is complete at the end of the collection. A later run is complete when it reaches the media id of the stored watermark.
- Only a complete run moves the watermark, to the first media id that it saw. A failure, a cancelled run, an invalid answer, a changed capability or a run that stopped early keeps the old one.

## Visible media

- A run stages a full candidate next to the visible generation. It starts as a copy of the visible items, and the run replaces or adds only the media it saw.
- Media that a run did not see stays. Absence never means deletion.
- The final transaction applies the metadata and moves the authority pointer together. A reader sees the complete old generation or the complete new one, never a mix.
- That transaction first checks the owner, the connection and the capability generation again.

## Evidence

- A page is validated strictly and against a byte limit, 256 KiB by default. A page over the limit or with an unknown shape is refused before staging.
- Each accepted raw page is kept as content-addressed evidence, and the metadata links to it.
- A provider media URL is an expiring observation. It is never a `BlobRef`, because no bytes were stored.
- A published fact is `partial` and has the warning `social.source.media_not_archived`. An item whose content did not change is not published again.

## Scope

- A request addresses only the media edge of the connected account and asks only for reviewed fields that are not ephemeral.
- Stories and other ephemeral content are absent. Adding them needs a change of the capability model.
- An item that names another owner fails the whole page. It is not staged and not published.

Tests: `crates/instagram-archive/tests/own_media_sync.rs`, `crates/instagram-archive/tests/provider.rs`.
