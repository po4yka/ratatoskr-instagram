# Instagram connector requirements

## Goals

Goals 1 and 2 exist in code, disabled by default. The product does not offer them.

1. Connect supported professional accounts through official OAuth/capabilities.
2. Archive own accessible media/account records when permitted.
3. Accept explicit user captures from mobile/browser clients.
4. Take the text of a post from the browser extension, on a click of the user, and preserve provenance.
5. Import user-provided Data Exports safely and version parsers.
6. Keep media as references.
7. Delete capture or account-connection personal data completely without erasing independent evidence.
8. Reprocess retained exports within explicit budgets.

## Non-goals

Automatic authoritative synchronization of native Saved items, private-content bypass,
password/cookie login, hidden API interception, stealth scraping, or legacy monolith import.

## Requirements

- Every record carries acquisition method and saved-authority semantics.
- Capability matrix controls UI and background behavior; unsupported functions fail honestly.
- Explicit capture proves Ratatoskr user intent, not native Saved membership.
- Private/unavailable content remains a URL/note/status unless the user explicitly uploads an artifact.
- Raw export archives and unknown records are retained before normalization.
- External provider writes, if introduced, require separate consent/audit.
- Capture/connection privacy deletion removes owned content and credentials atomically with
  content-free audit, local resurrection guards, and canonical downstream deletion
  requests; it does not claim downstream completion.
- A capture sends no request to the provider.
- Parser-version dry-run and apply share one deterministic report; omission never deletes prior
  evidence, and only an exact owner-matching retained receipt/parser pair is accepted.

First slice: explicit post/reel capture with its text -> SocialSource -> Knowledge analysis; a link without a text is saved as it is.
