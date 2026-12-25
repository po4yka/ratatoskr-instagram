# Capability model

Which ways of acquiring Instagram content exist and the strongest claim each one can make about a saved item. Every acquisition lane of the service follows these rules.

## Acquisition modes

There are exactly five modes. A total lookup returns, for each one, a support status (`Supported`, `Planned` or `NotSupported`), the wire acquisition methods and the authority ceiling.

| Mode | Status | Wire methods | Authority ceiling |
|---|---|---|---|
| `ExplicitCapture` | `Supported` | `share_extension`, `browser_extension`, `sent_link` | `explicit_user_capture` |
| `PublicResolution` | `NotSupported` | `public_resolution` | `explicit_user_capture` |
| `OwnAccountSync` | `NotSupported` | `official_api` | `authoritative_platform_state` |
| `DataExport` | `Supported` | `data_export` | `export_observation` |
| `LegacyImport` | `Planned` | `legacy_import` | `legacy_observation` |

- A mode stays `Planned` until the change that builds its lane also changes the status and its test.
- `PublicResolution` and `OwnAccountSync` are `NotSupported`, because the service sends no request to Instagram or Meta and connects no account. The modes stay in the model, because the contract vocabulary has their methods.
- No lookup or conversion raises the authority of a record above the ceiling of its mode.
- The method and authority values equal the `AcquisitionMethod` and `SavedAuthority` vocabularies of the pinned `ratatoskr-social-contracts` crate, value for value. Exactly one local mode produces each contract method.

## The native Saved list

Synchronization of the native Saved list is `NotSupported`. The recorded reason is that no supported provider surface exposes the personal Saved list. No mode can claim, from an explicit capture, that the native Saved membership of the user is known.

Tests: `crates/instagram-archive/tests/capability.rs`.
