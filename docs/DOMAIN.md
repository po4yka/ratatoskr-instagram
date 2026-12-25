# Instagram connector domain model

## Terms

- **Account connection** (in code, not offered by the product): supported Instagram identity, capabilities, scopes, and credential status.
- **Acquisition method:** `OfficialApi`, `ShareExtension`, `BrowserExtension`,
  `SentLink`, `PublicResolution`, `DataExport`, or `LegacyImport`.
- **Saved authority:** `ExplicitUserCapture`, `ExportObservation`, `AuthoritativePlatformState` (own
  account media only), or `LegacyObservation`.
- **Capture:** explicit local request containing canonical URL, time, source, note, and collections.
- **Captured text:** the text of a post that the browser extension read from the page on a click of the
  owner. It is evidence of that owner only.
- **Export snapshot:** immutable user-provided archive and parser report.
- **Privacy deletion:** owner-authorized capture or account-connection erasure with content-free
  audit, local resurrection guard, and downstream deletion request.
- **Parser reprocessing:** deterministic dry-run/apply over one retained immutable export receipt;
  not a database migration or legacy import.

## Invariants

1. Local capture is never labeled native Saved state.
2. Official account data and captured third-party content are separate lanes.
3. Provider privacy is not bypassed.
4. User-uploaded screenshot/file is a separate artifact with separate authority.
5. Raw exports precede parsing; unknown sections are not discarded.
6. Missing export data does not prove deletion.
7. An explicit capture survives the deletion of an account connection.
8. Local privacy commit and downstream Knowledge deletion completion are separate evidence states.
9. A capture sends no request to the provider.
10. Parser omission retains prior raw and normalized evidence with `ExportObservation` authority.
