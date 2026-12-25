# Own posts work

**Goal.** The owner connects a professional Instagram account with one command. The service then
collects its posts, publishes them in small portions, renews the token, and says once when it needs
a new one.

## Decisions

- **Commands** `connect`, `reconnect`, `disconnect <user-uuid>`. The token comes from stdin. There is
  one owner, so a browser sign-in, its relay and its keys go away.
- **Proof at connect.** Meta documents no permission list for Instagram Login. The account type comes
  from `/me`, and one small read of `/<id>/media` proves `instagram_business_basic`.
- **Refresh** 24 hours after a token is stored, then every 30 days, with a try each day after a
  failure. That leaves about 30 tries before the token of 60 days ends.
- **One identity.** A source is the owner and the shortcode, so `/p/X`, `/reel/X` and the own post X
  are one source. Data Export keeps its own identity until its protocol is written.
- **One text.** The caption that Meta states wins over the text of the browser. When Meta states no
  caption, the text of the browser stays.
- **No stored cursor.** Meta says that a cursor must not be stored. A pass walks from the newest post
  until it meets the last complete walk; each page is stored as it arrives.
- **Pacing.** The newest unpublished post first, 20 facts for each hourly pass.
- **Removal.** A source that the owner removed does not come back with the next pass.

## Steps

1. Tests with a local fake of Meta: client, commands, refresh, notification, walk, facts, removal.
2. Schema, client, account lifecycle, sync, publishing, configuration, tasks.
3. Remove OAuth, the relay client, the account routes, the capability matrix and the call ledger.
4. Specs, README, examples, NATS stanza.

**Proof:** the full gate of `DEVELOPMENT.md`. Only the owner can prove a real token and real answers.
