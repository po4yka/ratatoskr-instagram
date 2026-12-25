# Instagram connector threat model

## Assets

Captures/notes, private/unavailable references, Data Exports, media artifacts, and user privacy expectations.

## Threats and controls

- **Privacy bypass/hidden scraping:** prohibit passwords/cookies/hidden endpoints; use only what the user sends.
- **Malicious URL/redirect:** strict Instagram URL classification. The service sends no request to Instagram or Meta.
- **Captured text shown to another user, or logged:** the text belongs to the capture of one owner, a
  redacting type carries it, and no log line, metric or error holds it. A removal erases it.
- **Archive/zip bomb/path traversal:** check the claims of Edge before polling the body; stream/hash under an
  exact body cap into private create-new staging; publish a verified no-overwrite BlobRef; preflight
  central/local headers; reject traversal, absolute/backslash/ambiguous/duplicate names, symlinks,
  encryption and unsupported codecs; enforce entry/count/compressed/decompressed/ratio limits and
  actual emitted-byte counters. Parser reads are bounded and never materialize archive paths.
- **Cross-owner export disclosure:** Edge names the owner, the listener is loopback only, a receipt is
  unique per owner and digest, an operation belongs to one run, and every read filters by the owner.
  The caption of an export is stored for its owner, not in the shared media row.
- **Cost of a large import:** facts go out in portions for each owner, so one archive cannot send
  thousands of posts to a paid analysis at once.
- **False completeness/deletion:** reports expose exact overlap/difference sets and a fixed
  disclaimer; absence creates no tombstone, unavailable state, removal fact, or native-Saved claim.
- **Export media execution/expansion:** the raw ZIP is retained, but referenced media is never
  decoded, fetched, executed, or represented as a separately archived media BlobRef.
- **Sensitive media leak:** owner authorization, protected BlobStore, safe events/logs, retention/deletion propagation.
- **Incomplete privacy deletion or resurrection:** a closed owned-data/blob inventory, target lock,
  atomic SQL/audit/local-removal/outbox commit, idempotent replay, and Knowledge completion
  guard cover the deletion of a capture. Audit/event payloads retain no content.
- **Parser reprocessing destroys prior evidence:** exact receipt/parser registration, state and plan
  fingerprints, read-only dry-run, bounded checkpoints, replay, and omission-as-retained-state prevent
  destructive reinterpretation. Real-export compatibility remains unproved by synthetic fixtures.
- **False authority:** typed acquisition/saved-authority fields and UI wording.
- **Malicious captions/metadata:** untrusted data, output escaping, no instruction execution.
- **Fabricated media backup:** an expiring CDN URL never becomes a BlobRef. Events declare partial completeness and empty media attachments until a separate
  reviewed byte-download policy exists.

Re-review for any account connection or provider request, private media retrieval, automated downloads,
or legacy monolith import.
