# Instagram connector threat model

## Assets

The token of the connected account, professional account data, captures/notes, private/unavailable references, Data Exports, media artifacts, and user privacy expectations.

## Threats and controls

- **Credential theft/account mix-up:** the token comes from the standard input and never from an argument
  or the environment. Meta says whose token it is before it is stored. An AES-256-GCM envelope is bound to
  the key version and the account. The token goes only to the origin of Meta, over TLS and without
  redirects. It is a query parameter there, so no error or log holds a request URL. The keys and the
  database URL are in the environment file of the service, which only root and the service read.
- **Privacy bypass/hidden scraping:** prohibit passwords/cookies/hidden endpoints; use official APIs for the own account, and what the user sends, only.
- **Malicious URL/redirect:** strict Instagram URL classification. The service never fetches a captured URL.
- **Captured text shown to another user, or logged:** the text belongs to the capture of one owner, a
  redacting type carries it, and no log line, metric or error holds it. A removal erases it.
- **Archive/zip bomb/path traversal:** authenticate before polling the body; stream/hash under an
  exact body cap into private create-new staging; publish a verified no-overwrite BlobRef; preflight
  central/local headers; reject traversal, absolute/backslash/ambiguous/duplicate names, symlinks,
  encryption and unsupported codecs; enforce entry/count/compressed/decompressed/ratio limits and
  actual emitted-byte counters. Parser reads are bounded and never materialize archive paths.
- **Cross-owner export disclosure:** credentials resolve to one owner, receipt uniqueness is
  owner/digest scoped, and status/report lookup filters by both run and owner with no-store 404s.
- **False completeness/deletion:** reports expose exact overlap/difference sets and a fixed
  disclaimer; absence creates no tombstone, unavailable state, removal fact, or native-Saved claim.
- **Export media execution/expansion:** the raw ZIP is retained, but referenced media is never
  decoded, fetched, executed, or represented as a separately archived media BlobRef.
- **Sensitive media leak:** owner authorization, protected BlobStore, safe events/logs, retention/deletion propagation.
- **Incomplete privacy deletion or resurrection:** a closed owned-data/blob inventory, target lock,
  atomic SQL/audit/local-removal/outbox commit, idempotent replay, and Knowledge completion
  guard cover capture and connection deletion. Audit/event payloads retain no content or credentials.
- **Parser reprocessing destroys prior evidence:** exact receipt/parser registration, state and plan
  fingerprints, read-only dry-run, bounded checkpoints, replay, and omission-as-retained-state prevent
  destructive reinterpretation. Real-export compatibility remains unproved by synthetic fixtures.
- **False authority:** typed acquisition/saved-authority fields and UI wording.
- **Malicious captions/metadata:** untrusted data, output escaping, no instruction execution.
- **Lost permission or token:** the account stops, its owner gets one notification, and a fault of Meta or
  the network never counts as a loss.
- **Unbounded provider use or analysis cost:** one pass an hour, at most 400 pages, one refresh try a day,
  and at most 20 facts for each pass by default. The limit of facts is what bounds the cost of Knowledge.
- **Partial own posts:** a page commits alone, and only a complete walk moves the mark that ends later
  walks. A post that an answer does not name is never removed.
- **Fabricated media backup:** facts declare partial completeness and empty media attachments until a
  separate reviewed byte-download policy exists. The service does not ask Meta for media URLs.
- **Incomplete disconnect:** `disconnect` deletes the token in the transaction that changes the state. Meta
  documents no call that ends a token, so its owner removes the access in the settings of Instagram.

Re-review for messaging, comments/publishing, private media retrieval, broader automated downloads,
legacy monolith import, or new account types.
