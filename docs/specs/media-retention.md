# Media retention

When the service can keep the bytes of an Instagram photo or video, and how it erases them. These rules are library functions. Planned: a fetcher and a worker that call them. Today the service binary archives and deletes no media bytes, and `RATATOSKR__MEDIA_RETENTION__*` and `RATATOSKR__BLOB_DELETION__*` are disabled by default.

## Admission

A provider URL or an export path is only a metadata reference. Bytes are admitted when every guard passes. An unknown value counts as a refusal, and a refusal comes before any network or storage call. The guards run in this order:

| Guard | Reason when it fails |
|---|---|
| The policy allows archiving | `PolicyNotAuthorized` |
| The acquisition method is eligible | `AcquisitionNotEligible` |
| The owner asked for it explicitly | `ExplicitActionRequired` |
| The rights are confirmed | `RightsUnknown` |
| The URL is HTTPS | `HttpsRequired` |
| The media kind is eligible | `KindUnknown` |
| The media type is eligible | `MimeUnknown` |
| The URL lives long enough | `UrlLifetimeUnknown` |
| The object size is known | `ObjectSizeUnknown` |
| The object fits the object budget | `ObjectBudgetExceeded` |
| The remaining budget of the owner is known | `OwnerBudgetUnknown` |
| The object fits the budget of the owner | `OwnerBudgetExceeded` |

## Verification

- Acquired bytes are stored only when the final URL is HTTPS, the observed media type equals the expected one, the size is inside the lease and equals the declared length, and the SHA-256 matches.
- The accepted media types are `image/jpeg`, `image/png` and `video/mp4`.
- A `BlobRef` (`instagram-archive/media/sha256/<digest>`) exists only after the complete object is stored. A failed or partial acquisition leaves no reference and no visible bytes, and the record stays metadata only. It is never reported as a media backup.
- Planned: the fetcher that enforces the deadline, stops a stream at the byte limit and refuses a redirect outside HTTPS.

## Erasing bytes

- A privacy deletion removes the reference first and records the blob work as a durable task in the same transaction.
- For an expired reference, the library only plans the work. Planned: the step that removes the reference and records the task.
- The planner looks for other references in media, raw records and export snapshots. If one exists, the object stays.
- Before the physical deletion, the task counts the live references again. With one left, the task stays pending with `still_referenced`.
- The deletion checks the digest and the length of the object, removes it and verifies that it is gone. An object that is already absent counts as deleted.
- The deletion knows only the `instagram-archive/media/sha256/` references. The task of a raw response, whose bytes are in the database, ends in `digest_mismatch` and stays pending.
- A failure keeps the task pending with an attempt count and one class: `storage_unavailable`, `digest_mismatch` or `still_referenced`. The record holds no source content. A later attempt can finish the task, and only then is the deletion complete.

Tests: `crates/instagram-archive/tests/media_retention.rs`.
