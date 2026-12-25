# Instagram connector interfaces

## Inbound

The loopback product listener implements:

- `POST /v1/data-exports` with exact `application/zip` and an owner-bound bearer credential;
- `GET /v1/data-exports/{run_id}` with the same owner credential;
- the read routes under `/v1/instagram`, for the user that Edge names in `x-ratatoskr-user-id`
  ([`read-routes`](specs/read-routes.md)). Edge proxies only this prefix.

All but the read routes are internal loopback commands. Data Export receipt returns `202` for a new immutable run and `200`
for an exact same-owner replay; status/report responses are `Cache-Control: no-store`, and unknown
or other-owner run ids both return the same typed `404`.

Privacy deletion and parser reprocessing intentionally have no new HTTP mutation endpoint in this
slice. Deletion stores atomically append canonical `social.source.removed.v1` outbox requests for
Knowledge; outbox commit proves local publication intent, not downstream consumption. Operators run
`reprocess-export dry-run|apply` against an owner-matching retained receipt. Its closed grammar emits
one content-safe JSON document on stdout and diagnostics on stderr; apply is finite, checkpointed,
and disabled by default.

## Outbound

The service sends no request to Instagram or Meta. It publishes its facts and operation reports through
the transactional outbox ([`social-source-publishing`](specs/social-source-publishing.md)).

## Rules

Capture commands include owner, canonical URL, captured time, acquisition method, optional note/collections, operation, and idempotency. A capture command from the browser extension can carry the text of the post. Import commands reference immutable blobs and parser versions. Errors distinguish invalid URL/archive, limits and policy.

Generic article extraction is delegated only for external article URLs, not used to bypass Instagram access controls.

Data Export bearer values never enter bodies, logs, metrics, status responses, or stored config.
The status report exposes sorted gap identities only to its owner and explicitly disclaims complete
account history, native Saved membership, unsave, and deletion authority.

Legacy monolith import is not an interface of this repository. Fleet cutover must coordinate that
separately; parser reprocessing accepts only this service's immutable Data Export receipts.
