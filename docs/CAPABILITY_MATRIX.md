# Instagram Capability Matrix

Status: authoritative for this repository. Records what `ratatoskr-instagram` can acquire from Instagram, what each acquisition mode is allowed to prove about saved state, and how the model aligns with the published social contracts.

The monolith resolved public embeds and took manual captures without a capability model, so gaps were silent: records existed whose provenance nobody could explain, and absence was indistinguishable from deletion. This matrix exists so that cannot recur. The executable form of everything below lives in `crates/instagram-archive/src/capability.rs` and the matching `tests/`; the behavior contract lives in [`capability-model`](specs/capability-model.md).

## The matrix

`ExplicitCapture` and `DataExport` are implemented and report `Supported`. `PublicResolution` and `OwnAccountSync` are `NotSupported`: the service sends no request to Meta and connects no account, and Meta has no API for the own posts of a personal account. Both modes stay only because the contract vocabulary has their methods. Data Export support means raw-first import of the saved posts, in two shapes that only synthetic fixtures prove, with the caption when its label is `Caption`; it does not claim compatibility with every provider export or native Saved synchronization.

| Mode | Status | Wire acquisition methods | Authority ceiling |
|---|---|---|---|
| `ExplicitCapture` | Supported | `share_extension`, `browser_extension`, `sent_link` | `explicit_user_capture` |
| `PublicResolution` | NotSupported | `public_resolution` | `explicit_user_capture` |
| `OwnAccountSync` | NotSupported | `official_api` | `authoritative_platform_state` |
| `DataExport` | Supported | `data_export` | `export_observation` |
| `LegacyImport` | Planned | `legacy_import` | `legacy_observation` |

## Stated non-capabilities

| Capability | Status | Reason |
|---|---|---|
| Native Saved-list synchronization (personal account) | NotSupported | no supported provider surface exposes the personal Saved list |

Instagram provides Ratatoskr with no API that reads a personal account's native Saved list. No mode may synthesize that claim: an explicit capture proves the user saved the item to Ratatoskr at `captured_at`, an export proves it was saved at some point in the past, and neither proves current native membership. Deleting a Ratatoskr capture likewise never implies a native unsave.

## Authority rules

The authority ceiling is data on the mode, not caller discipline:

- `ExplicitCapture` and `PublicResolution` may never exceed `explicit_user_capture`. The text that the browser extension sends is evidence of the post at `captured_at`, not of the native saved state.
- `OwnAccountSync` has the ceiling `authoritative_platform_state`. No lane produces it today.
- `DataExport` may never exceed `export_observation`: exports show past state without live authority.
- `LegacyImport` may never exceed `legacy_observation`: migrated records are worth exactly what the monolith proved.

Nothing in the module offers a conversion that raises authority above a mode's ceiling. Downstream events preserve these values unchanged (`ratatoskr-knowledge` and clients must be able to trust the label).

## Upstream status versus preservation

- For a capture nobody asks Instagram. The published `upstream_availability` is always `available`: the user had the post or its link at `captured_at`. The read routes say `available` only when the owner captured the text, and `unknown` otherwise.
- Absence from a later export deletes nothing. Only a deletion by the owner removes what is stored.
- A capture is never reported as a complete backup. Parser reprocessing preserves `data_export` / `export_observation` provenance and never upgrades it.

## Alignment review: `ratatoskr-social-contracts`

First reviewed against `po4yka/ratatoskr-contracts` revision `361fe94` (2026-08-25), file `crates/social-contracts/src/vocabulary.rs`. The contract crates are a Cargo git dependency, pinned to one revision in `Cargo.toml`, and publication builds its payloads from their types. The service also mirrors the vocabularies as constants whose strings equal both the schema CHECK values and the contract serde representations, pinned value-for-value by `local_method_and_authority_sets_equal_the_recorded_contract_sets`.

| Contract concept | Local counterpart | Verdict |
|---|---|---|
| `AcquisitionMethod` (6 closed variants) | one wire method per variant, owned by exactly one `AcquisitionMode` | aligned, exhaustive |
| `SavedAuthority` (4 closed variants) | `SavedAuthority` mirror; reachable set equals the vocabulary via mode ceilings | aligned, exhaustive |
| `UpstreamAvailability` (`available`, `unavailable`, `deleted_upstream`) | always `available`, because each lane publishes only what it was given | aligned; the vocabulary has no value for "not known" |
| `CaptureCompleteness` (`complete`, `partial`) | set to `partial` in every published source snapshot | aligned; no lane claims a complete media backup |
| `SocialFolderMembership` | not applicable | Instagram exposes no provider-native saved-folder membership through a supported surface |

Gaps found and their disposition:

1. Schema CHECKs lacked `public_resolution` while the contract grammar carries it — fixed in this change by widening `media_acquisition_method_check` and `captures_acquisition_method_check` in place.
2. Contracts crate consumed as reviewed reference, not build dependency — closed: event publication uses the crates through the pinned git dependency.
3. No preservation state is stored: the service holds no media bytes.
