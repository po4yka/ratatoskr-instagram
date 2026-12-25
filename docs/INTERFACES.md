# Instagram connector interfaces

## Inbound

The loopback product listener implements:

- `POST /v1/data-exports` with exact `application/zip` and an owner-bound bearer credential;
- `GET /v1/data-exports/{run_id}` with the same owner credential;
- the read routes under `/v1/instagram`, for the user that Edge names in `x-ratatoskr-user-id`
  ([`read-routes`](specs/read-routes.md)). Edge proxies only this prefix.

An account has no HTTP route. An operator runs `connect`, `reconnect` or `disconnect` on the host, with the
token on the standard input ([`official-account-connection`](specs/official-account-connection.md)). The
own posts are read by a scheduled pass. Data Export receipt returns `202` for a new immutable run and `200`
for an exact same-owner replay; status/report responses are `Cache-Control: no-store`, and unknown
or other-owner run ids both return the same typed `404`.

Privacy deletion and parser reprocessing intentionally have no new HTTP mutation endpoint in this
slice. Deletion stores atomically append canonical `social.source.removed.v1` outbox requests for
Knowledge; outbox commit proves local publication intent, not downstream consumption. Operators run
`reprocess-export dry-run|apply` against an owner-matching retained receipt. Its closed grammar emits
one content-safe JSON document on stdout and diagnostics on stderr; apply is finite, checkpointed,
and disabled by default.

## Outbound

The adapter of the connected account sends only GET requests to `https://graph.instagram.com`: `/me`, the
`/media` edge of the account and `/refresh_access_token`. The token is a query parameter, as Meta
documents it, so a request URL is a secret. Facts and notifications leave through the transactional outbox:
`social.source.captured.v1`, `social.source.updated.v1`, `social.source.removed.v1`,
`platform.operation.reported.v1` and `platform.notification.raised.v1`.

## Rules

Capture commands include owner, canonical URL, captured time, acquisition method, optional note/collections, operation, and idempotency. Provider credentials remain local. A capture command from the browser extension can carry the text of the post. A capture sends no request to the provider. Import commands reference immutable blobs and parser versions. Errors distinguish unsupported capability, auth/reauth, private/unavailable, invalid URL/archive, limits, policy, and transient provider failure.

Generic article extraction is delegated only for external article URLs, not used to bypass Instagram access controls.

Data Export bearer values never enter bodies, logs, metrics, status responses, or stored config.
The status report exposes sorted gap identities only to its owner and explicitly disclaims complete
account history, native Saved membership, unsave, and deletion authority.

Legacy monolith import is not an interface of this repository. Fleet cutover must coordinate that
separately; parser reprocessing accepts only this service's immutable Data Export receipts.
