# Official account connection

How an operator connects the professional Instagram account of a user, and how the service keeps its token alive. [own-media-sync.md](own-media-sync.md) says what the service does with a connected account.

## What the owner needs

- A business or a creator account. The API cannot read a personal one.
- A token of that account with the permission `instagram_business_basic`. The App Dashboard of Meta creates it under Instagram, API setup with Instagram business login, "Generate token". It lives 60 days.
- An app that reads only accounts of its owner needs no App Review: Standard Access is enough.

There is no sign-in page, no redirect and no HTTP route for an account.

## Commands

| Command | Work |
|---|---|
| `ratatoskr-instagram-archive connect <user-uuid>` | Connects the account of the token |
| `ratatoskr-instagram-archive reconnect <user-uuid>` | Replaces the token of the same account |
| `ratatoskr-instagram-archive disconnect <user-uuid>` | Deletes the token. The posts stay |

- `connect` and `reconnect` read the token from the standard input, at most 4,096 bytes. A token as an argument is refused, and the message does not repeat it. No configuration key takes one.
- Before they store anything, they ask Meta who the account is, check that it is a professional account, and read one of its posts. The API with Instagram Login documents no request that lists the permissions of a token, so this read is the proof of the permission.
- A command prints one JSON line with `account_id`, `username`, `account_type` and `status`. An error goes to stderr and holds no token and no URL.
- Exit codes: 0 done, 1 refused or failed, 2 wrong arguments, 78 wrong configuration. `connect` and `reconnect` need the token keys, and `disconnect` does not.
- One user has one connected account, and one Instagram account belongs to one user. A second `connect`, an account of another user and a `reconnect` with the token of another account are refused and change nothing.
- The service does not have to run for a command, and it needs no restart after one. It finds the change within a minute.
- `connect` after a `disconnect` continues with the same account and its posts.

## The token

- It is sealed with AES-256-GCM. The envelope names the key version and is bound to the account. A wrong key, another account and any change to the envelope are refused.
- The keys are `RATATOSKR__CREDENTIALS__KEYRING`, a list of `version:base64-32-byte-key` separated by commas, and `RATATOSKR__CREDENTIALS__CURRENT_KEY_VERSION`, which seals a new token. An old key must stay in the list until the next refresh or `reconnect` sealed the token again.
- The token leaves the service only for `https://graph.instagram.com`. The configuration accepts no other origin except a numeric loopback address, for a test.
- Meta takes the token as a query parameter. So no log line, error or metric holds a request URL or the text of an answer.

## Refresh

- Meta refreshes a token that is at least 24 hours old and not expired. Nobody states the age of a token from an operator, so the first refresh is 24 hours after the command. The next one is 30 days after a success, or after half the lifetime when that is shorter, but never under 24 hours.
- A refresh that fails is tried again each day. A token of 60 days so has about 30 tries before it ends.
- After a refresh the service reads the account again, because its name and its type can change.

## When only a new token helps

The account becomes `reauthorization_required` in these cases:

| Reason | Case |
|---|---|
| `token_refused` | Meta refuses the token |
| `permission_missing` | The token lost its permission |
| `not_professional` | The account became a personal one |
| `token_expired` | No refresh succeeded before the end |

- Meta can refuse the refresh of a token that still works. So the service first asks who the account is with the same token. Only when that is refused too, the token counts as lost.
- A rate limit, a failed connection, a fault at Meta and an answer that the service does not understand never mark an account.
- The mark, one row of the history and one `platform.notification.raised.v1` of the class `operation_failed` commit together. The notification names the account, the reason and the `reconnect` command. A marked account gets no second one until `reconnect` succeeded and the new token is lost too.
- A marked account is not read and publishes nothing. The process, its readiness and every other lane go on.
- `reconnect` ends this state.

## History

`account_credential_audit` keeps one row for each change: `connected`, `replaced`, `refreshed`, `reauthorization_required` with its reason, and `disconnected`. It holds no token, name or text. [privacy-deletion.md](privacy-deletion.md) says what the deletion of a connection erases.

Tests: `crates/instagram-archive/tests/connected.rs`, `crates/instagram-archive/tests/meta.rs`, `crates/instagram-archive/tests/config.rs`, `services/instagram-archive/tests/account_commands.rs`. They use a local fake of Meta. No test proves a real token or a real answer.
