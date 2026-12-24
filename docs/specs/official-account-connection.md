# Official account connection

How an owner connects an Instagram professional account through the official Instagram Login flow, and how the service keeps, refreshes and revokes that connection. The routes are made for Platform, which does not call them today. The product does not offer the lane, and it is disabled by default. [capability-model.md](capability-model.md) says what a connected account can do.

## Authorization

- `POST /v1/accounts/instagram/oauth/begin` returns the provider authorization URL. The URL holds fresh random state, the exact configured redirect URI and one scope, `instagram_business_basic`.
- The state is bound to the owner and to the redirect URI. Only its hash is stored. A flow lives 600 seconds by default.
- PKCE is supported in the code, but the selected Meta profile does not use it, so the URL has no PKCE parameters.
- Meta calls back to Platform. `POST /v1/accounts/instagram/oauth/complete` takes the owner and a one-time `relay_id`, and the service claims the code and the state from Platform with it. A command body never carries a code, a state or a token.
- Completion works once, for state that is known, not expired, not used, and that matches the owner and the redirect URI. Anything else is refused, and no account, credential, capability or audit row changes.
- After the code exchange the service reads the account identity and type, and then the permissions. The connection, the encrypted credential, the capabilities and the audit row commit together.
- An Instagram account that another owner connected cannot be taken over.

## Credentials at rest

- Every token is sealed with AES-256-GCM before it is stored. The envelope records the key version, and it is bound to the account and to the kind of token.
- Sealing the same token twice gives two different envelopes.
- Opening refuses an unknown key version, a malformed envelope, a wrong key and any change to the envelope. The error is redacted and returns no token bytes.
- No column holds an access token, a refresh token, an authorization code or a raw OAuth state in plain text.

## Refresh

- `POST /v1/accounts/instagram/{account_id}/refresh` refreshes the long-lived token, then reads the account type and the permissions again.
- The new credential, its expiry, the permissions, the capabilities and the audit row commit together. A permission that is gone removes its capability in the same step.
- If the provider rejects the authorization during a refresh, the connection becomes `reauthorization_required`. The credential is deleted and every capability is `unavailable`.
- The owner must match and the account must be `connected` when the refresh commits. Otherwise nothing changes.

## Revocation

`POST /v1/accounts/instagram/{account_id}/revoke` does all of this in one transaction:

- marks the account `revoked`;
- deletes its credential and the open OAuth flows of the owner;
- makes every capability `unavailable`;
- appends one redacted audit row.

The selected Meta profile documents no revoke call, so the service makes none and records `provider_unsupported`. The local part never depends on a provider answer. A revocation that a crash interrupted finishes at the next start of the service, before it serves requests.

## Call budget

- Each connection and each refresh has a finite number of provider calls, 5 by default.
- Every attempt takes one unit before the request leaves, and records its class and its outcome. A failed attempt and a retry count too.
- Only the discovery calls are retried, once by default, and only after a network failure, a rate limit or a server error. The code exchange is never retried.
- With no budget left, the call is refused, no request leaves and no usage row is written.

## Own-media jobs

- An own-media job uses only the credential of its account and owner. The account must be `connected`, and its current `own_media_read` must be `available`.
- The job checks the same facts again before it commits. A downgrade or a reauthorization during the run stops it from replacing the authority or the watermark. See [own-media-sync.md](own-media-sync.md).

## Deleting a connection

- Privacy deletion of a connection erases its credential, permission and capability rows, usage and audit rows, sync state, runs and staging, and the media and raw evidence that only this connection holds. Content-free records of the deletion stay.
- Known gap: the OAuth flow rows, the usage rows and the raw account evidence of the connection step are not linked to the account, so the deletion leaves them. The raw evidence holds the username.
- It never removes or weakens an explicit capture because it refers to the same post. A capture keeps its method, its authority, its captured time and its evidence, and a source that a capture still holds gets no removal fact. Planned: the same protection for a Data Export record. Today the deletion erases the shared media and its evidence.
- It never touches another owner. [privacy-deletion.md](privacy-deletion.md) has the details.

## Diagnostics

Logs, metrics, public errors, audit details and usage rows never contain a token, an authorization code, OAuth state, a PKCE verifier, a client secret, a username, a caption or a full provider URL, plain or URL-encoded. The account routes answer with these codes:

| Status | Code |
|---|---|
| `400` | `invalid_request`, `oauth_completion_failed`, `refresh_failed` |
| `404` | `account_unavailable` |
| `500` | `internal_error` |
| `503` | `oauth_unavailable` |

Tests: `crates/instagram-archive/tests/oauth.rs`, `crates/instagram-archive/tests/account_lifecycle.rs`, `crates/instagram-archive/tests/provider.rs`, `crates/instagram-archive/tests/provider_budget.rs`, `services/instagram-archive/tests/account_api.rs`.
