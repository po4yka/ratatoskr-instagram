# Own posts

How the service reads the posts of a connected account from the official API and publishes them. It runs in the shipped configuration when an account is connected, and does nothing without one. [official-account-connection.md](official-account-connection.md) says how an account is connected.

## A pass

- Each connected account has one pass an hour (`RATATOSKR__OWN_MEDIA__CADENCE_SECONDS`, 300 to 86400, default 3600). The first one starts within a minute after the connection.
- A pass reads `GET https://graph.instagram.com/v27.0/<account>/media` with the fields `id`, `caption`, `media_type`, `media_product_type`, `permalink` and `timestamp`, 50 posts for each page, the newest first.
- Meta gives at most the 10,000 newest posts of an account, and no stories.
- The pass follows the cursor `after` while the answer has a `next`. It ends at a page whose last post is not newer than the last complete walk. A pinned old post at the top does not end it.
- Each page is stored in its own transaction. Meta asks that nobody stores a cursor, so an interrupted walk starts again at the newest post, and storing a post twice changes nothing.
- A walk ends after 400 pages.
- `connect` and `reconnect` forget the last complete walk, so the next pass reads every post again.
- An unchanged account costs one request an hour. Its 10,000 posts cost 200. Meta limits the calls of an app and account in 24 hours to 4,800 times the impressions of the account.

## What is stored

- `own_posts` has one row for each post with its permalink, type, caption, time of publication and the exact JSON that Meta gave about it, with the members that the service does not read.
- A type that the service does not know is `unknown`.
- A post without a usable identity, permalink, time or caption is counted in `instagram_own_posts_unreadable_total` and passed over. It does not stop the others.
- The service downloads no media and stores no media URL.
- A post that an answer does not name is not a deleted post. No pass removes one.
- An edited caption is found only while the post is on a page that a pass reads, which is the newest 50 posts. `reconnect` finds every edit.

## One post, one source

- The identity of a source is the owner and the shortcode of the permalink. So `/p/X/`, `/reel/X/` and the own post X are one source, one entry of the list and one `social_source_id`.
- An own post that the owner captured before keeps its capture. An own post that they capture later gets one.
- The caption that Meta states is the text of the source, also when the browser extension sent another one. The provider's own answer about an own post is the better evidence. The captured texts stay with the capture.
- A fact with the answer of Meta carries `official_api` and `authoritative_platform_state`, also when a capture exists. The authority covers the post, and says nothing about the native Saved list.
- When Meta states no caption and the owner captured a text, that text stays, with `browser_extension` and `explicit_user_capture`.
- A post that the owner removed from Ratatoskr does not come back with a pass. A new capture brings it back. The text of Meta returns with the next pass that reads the post.

## Publishing

- Knowledge analyses every published text for money, so a pass publishes at most 20 facts for an account (`RATATOSKR__OWN_MEDIA__FACTS_PER_PASS`, 1 to 500, default 20), the newest posts first. With the defaults that is 480 a day: 1,000 posts take about 2 days and 10,000 about 21.
- The limit covers each fact of a pass: a first one, and an update after Meta stated another caption or permalink.
- A post is in the list of [read-routes.md](read-routes.md) as soon as it is stored, before its fact.
- An own post that already has a fact, also from its capture, gets `social.source.updated.v1`. Any other gets `social.source.captured.v1`.
- A capture of an own post publishes at once and does not wait for a pass, because the user waits for its analysis.
- What is stored is published also when Meta does not answer now. An account that needs a new token publishes nothing until it has one, and a disconnected one publishes nothing.
- A post that breaks the contract is logged and not tried again until it changes.

## When Meta does not answer

- A rate limit, a failed connection, a fault at Meta or an unknown answer ends the walk. The next pass tries again. The pages that are stored stay.
- A refused token or a missing permission stops the account, see [official-account-connection.md](official-account-connection.md).
- A connection has 3 seconds and a request 20. An answer has at most 4 MiB. The client follows no redirect.

## Metrics

`instagram_token_refreshes_total{outcome}`, `instagram_own_media_passes_total{outcome}`, `instagram_own_posts_unreadable_total`, `instagram_own_posts_published_total` and the gauge `instagram_own_posts_waiting`, which counts the posts whose fact is due. No label holds a name, a caption or a URL.

Tests: `crates/instagram-archive/tests/connected.rs`, `crates/instagram-archive/tests/meta.rs`, `services/instagram-archive/tests/account_commands.rs`, with a local fake of Meta.
