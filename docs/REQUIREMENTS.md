# Instagram connector requirements

## Goals

1. Accept explicit user captures from mobile/browser clients.
2. Take the text of a post from the browser extension, on a click of the user, and preserve provenance.
3. Import user-provided Data Exports safely and version parsers.
4. Keep media as references.
5. Delete the personal data of a capture completely without erasing independent evidence.
6. Reprocess retained exports within explicit budgets.

## Non-goals

Connecting an account and syncing its own posts, automatic synchronization of native Saved items, private-content bypass,
password/cookie login, hidden API interception, stealth scraping, or legacy monolith import.

## Requirements

- Every record carries acquisition method and saved-authority semantics.
- Capability matrix controls UI and background behavior; unsupported functions fail honestly.
- Explicit capture proves Ratatoskr user intent, not native Saved membership.
- Private/unavailable content remains a URL/note/status unless the user explicitly uploads an artifact.
- Raw export archives and unknown records are retained before normalization.
- Privacy deletion of a capture removes owned content atomically with
  content-free audit, local resurrection guards, and canonical downstream deletion
  requests; it does not claim downstream completion.
- The service sends no request to the provider.
- Parser-version dry-run and apply share one deterministic report; omission never deletes prior
  evidence, and only an exact owner-matching retained receipt/parser pair is accepted.

First slice: explicit post/reel capture with its text -> SocialSource -> Knowledge analysis; a link without a text is saved as it is.
