# Capability model

Which ways of acquiring Instagram content exist, the strongest claim each one can make about a saved item, and what one connected account can do. Every acquisition lane of the service follows these rules, and clients see the account part through the capabilities route.

## Acquisition modes

There are exactly five modes. A total lookup returns, for each one, a support status (`Supported`, `Planned` or `NotSupported`), the wire acquisition methods and the authority ceiling.

| Mode | Status | Wire methods | Authority ceiling |
|---|---|---|---|
| `ExplicitCapture` | `Supported` | `share_extension`, `browser_extension`, `sent_link` | `explicit_user_capture` |
| `PublicResolution` | `NotSupported` | `public_resolution` | `explicit_user_capture` |
| `OwnAccountSync` | `Supported` | `official_api` | `authoritative_platform_state` |
| `DataExport` | `Supported` | `data_export` | `export_observation` |
| `LegacyImport` | `Planned` | `legacy_import` | `legacy_observation` |

- A mode stays `Planned` until the change that builds its lane also changes the status and its test.
- `PublicResolution` is `NotSupported`, because no capture asks the provider. The mode stays in the model, because the contract vocabulary has its method.
- No lookup or conversion raises the authority of a record above the ceiling of its mode.
- The method and authority values equal the `AcquisitionMethod` and `SavedAuthority` vocabularies of the pinned `ratatoskr-social-contracts` crate, value for value. Exactly one local mode produces each contract method.

## The native Saved list

Synchronization of the native Saved list is `NotSupported`. The recorded reason is that no supported provider surface exposes the personal Saved list. No mode can claim, from an explicit capture, that the native Saved membership of the user is known.

## Capabilities of a connected account

Six capabilities exist for each account: `account_identity_read`, `own_media_read`, `content_publish`, `comment_management`, `message_management` and `native_saved_read`. The state is `available`, `unavailable` or `not_supported`, and every row has a reason.

- The state comes only from the latest observed account type, the observed permission statuses and the explicit consent to external writes. It is never inferred from the requested scopes, from the account type alone, from a legacy connection or from another account.
- A reconciliation replaces the whole matrix of the account in one step. A capability that was available before does not survive without current evidence.
- A revoked account, or one that needs reauthorization, has every capability `unavailable` with the reason `revoked` or `reauthorization_required`. For any other account, the checks run in this order:
  1. `native_saved_read` is `not_supported` (`provider_not_supported`).
  2. A personal or unknown account type makes the rest `unavailable` (`account_type_unsupported`).
  3. Without a granted `instagram_business_basic`, the rest is `unavailable` with the observed reason: `permission_declined`, `permission_expired`, `permission_absent` or `permission_unknown`.
  4. A business or creator account with that permission has `account_identity_read` and `own_media_read` (`granted`).
  5. A write capability also needs its own permission (otherwise `missing_permission`, or the declined, expired or unknown reason) and the write consent (otherwise `write_consent_required`). The service never records a write consent today, so no write capability is available.
- `Supported` speaks of the code. The product offers `ExplicitCapture` and `DataExport`, and does not offer `OwnAccountSync`.
- `OwnAccountSync` being supported does not authorize work for an account. The account needs its own current `own_media_read`.

Tests: `crates/instagram-archive/tests/capability.rs`, `crates/instagram-archive/tests/account_capabilities.rs`.
