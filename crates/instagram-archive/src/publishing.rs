//! Social-source publishing: snapshot construction from stored rows,
//! transactional outbox appends, and the repeats of an unacknowledged removal. The relay itself is the
//! one of `ratatoskr-service-runtime`.
//!
//! Every published field is read back from storage; nothing is carried over
//! from request payloads, so a published snapshot can never claim more than
//! the archive proves. User notes never enter this module's output.

use ratatoskr_error_contracts::{ErrorCode, WarningEnvelope};
use ratatoskr_event_envelope::{EventEnvelope, EventPayload};
use ratatoskr_identifiers::{
    BlobOwner, BlobRef, ContentDigest, DigestAlgorithm, DigestHex, EntityLocalId, Extensions,
    IdentifierError, MediaType, OperationId, SafeMessage, TenantRef, WireTimestamp,
};
use ratatoskr_social_contracts::{
    AcquisitionMethod, CaptureCompleteness, Platform, PostPermalink, PostText, RemovalReason,
    SavedAuthority, SocialSourceCaptured, SocialSourceRemoved, SocialSourceSnapshot,
    SocialSourceUpdated, SyncCheckpointCursor, UpstreamAvailability,
};
use sha2::Digest as _;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::capture_text;

mod data_export;
mod operation_report;
mod outbox;
mod removal_ack;
mod snapshot_digest;
mod upkeep;

pub(crate) use data_export::append_fact as append_data_export_fact;
pub(crate) use operation_report::append_operation_report;
pub use removal_ack::{
    AckOutcome, OLDEST_UNACKNOWLEDGED_TOMBSTONE_AGE_SECONDS, REMOVAL_SUBJECT, ResendPolicy,
    TOMBSTONE_REFUSED_TOTAL, TOMBSTONE_RESENT_TOTAL, UNACKNOWLEDGED_TOMBSTONES,
    UnacknowledgedRemovals, acknowledge, queue_due_removals, unacknowledged_removals,
};
pub use snapshot_digest::snapshot_content_digest;
pub use upkeep::{
    KEEP_FINISHED, OUTBOX_UNDELIVERABLE, OUTBOX_UNPUBLISHED_DEPTH, delete_finished, refresh_gauges,
};

/// The platform token every published snapshot carries.
pub const SOCIAL_PLATFORM: &str = "instagram";

/// The producer name stamped into every envelope.
pub const PRODUCER_NAME: &str = "ratatoskr-instagram";

/// Namespace for the derived per-`(owner, permalink)` source identity. A fixed
/// value; changing it changes every identity and is therefore a deliberate,
/// migration-grade decision.
const IDENTITY_NAMESPACE: Uuid = Uuid::from_bytes([
    0x72, 0x61, 0x74, 0x6f, 0x73, 0x6b, 0x72, 0x49, 0x6e, 0x73, 0x74, 0x61, 0x67, 0x72, 0x61, 0x6d,
]);
type OwnMediaPublishRow = (
    Uuid,
    String,
    String,
    Option<String>,
    time::OffsetDateTime,
    String,
    i64,
);

/// Why an event could not be built or appended.
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    /// The stored permalink is not a canonical supported shape.
    #[error("capture {0} stores a non-canonical permalink")]
    InvalidStoredPermalink(Uuid),
    /// An identifier, text, or code value failed contract validation.
    #[error("contract validation failed while publishing capture {0}: {1}")]
    ContractViolation(Uuid, String),
    /// The database refused a read or write.
    #[error("database failure while publishing")]
    Persistence(#[from] sqlx::Error),
    /// The fact or its envelope could not be serialized.
    #[error("serialization failure while publishing")]
    Serialization(#[from] serde_json::Error),
}

fn violation(capture_id: Uuid, error: &IdentifierError) -> PublishError {
    PublishError::ContractViolation(capture_id, error.to_string())
}

fn text_violation(capture_id: Uuid, error: impl std::fmt::Display) -> PublishError {
    PublishError::ContractViolation(capture_id, error.to_string())
}

/// Derives the stable Ratatoskr identity for one `(owner, source)` pair.
///
/// Deterministic by design: the same user capturing the same canonical URL
/// forever maps to one identity across captured and updated facts, two owners
/// of one URL stay distinct, and no schema column is needed.
#[must_use]
pub fn source_identity(owner: Uuid, canonical_permalink: &str) -> Uuid {
    let mut material = Vec::with_capacity(owner.as_bytes().len() + canonical_permalink.len() + 1);
    material.extend_from_slice(owner.as_bytes());
    material.push(0);
    material.extend_from_slice(canonical_permalink.as_bytes());
    Uuid::new_v5(&IDENTITY_NAMESPACE, &material)
}

/// Derives stable identity for one official own-media provider identity.
#[must_use]
pub fn own_media_source_identity(owner: Uuid, provider_media_id: &str) -> Uuid {
    let mut material = Vec::with_capacity(owner.as_bytes().len() + provider_media_id.len() + 10);
    material.extend_from_slice(owner.as_bytes());
    material.extend_from_slice(b"\0official\0");
    material.extend_from_slice(provider_media_id.as_bytes());
    Uuid::new_v5(&IDENTITY_NAMESPACE, &material)
}

/// Appends changed official own-media snapshots from one completing run.
///
/// # Errors
///
/// Returns [`PublishError`] if stored metadata violates the shared contract or
/// the caller-owned completion transaction cannot append the outbox rows.
#[expect(
    clippy::too_many_lines,
    reason = "one contract builder keeps every official metadata and BlobRef claim visible"
)]
pub async fn append_own_media_facts(
    transaction: &mut PgConnection,
    run_id: Uuid,
    owner: Uuid,
    checkpoint: Option<&str>,
    captured_at: time::OffsetDateTime,
) -> Result<u32, PublishError> {
    let rows: Vec<OwnMediaPublishRow> = sqlx::query_as(
        "select m.media_id, i.provider_media_id, i.permalink, i.caption, i.published_at,
                r.blob_ref, r.byte_size
         from instagram_archive.own_media_sync_items i
         join instagram_archive.media m on m.provider_media_id = i.provider_media_id
         join instagram_archive.raw_records r on r.raw_record_id = i.raw_record_id
         where i.run_id = $1 order by i.provider_media_id",
    )
    .bind(run_id)
    .fetch_all(&mut *transaction)
    .await?;
    let mut appended = 0_u32;
    for (media_id, provider_media_id, permalink, caption, published_at, blob_ref, byte_size) in rows
    {
        let digest = own_media_content_digest(
            &provider_media_id,
            &permalink,
            caption.as_deref(),
            published_at,
        )?;
        let digest_hex = digest.hex.to_string();
        let prior: Vec<Option<String>> = sqlx::query_scalar(
            "select payload #>> '{payload,source,content_digest,hex}'
             from instagram_archive.outbox
             where aggregate_type = 'media' and aggregate_id = $1",
        )
        .bind(media_id)
        .fetch_all(&mut *transaction)
        .await?;
        if prior
            .iter()
            .any(|prior_digest| prior_digest.as_deref() == Some(&digest_hex))
        {
            continue;
        }
        let kind = if prior.is_empty() {
            FactKind::Captured
        } else {
            FactKind::Updated
        };
        let source_id = own_media_source_identity(owner, &provider_media_id);
        let snapshot = SocialSourceSnapshot {
            social_source_id: parse_source_id(source_id, media_id)?,
            platform: Platform::parse(SOCIAL_PLATFORM)
                .map_err(|error| violation(media_id, &error))?,
            external_post_id: EntityLocalId::parse(&provider_media_id)
                .map_err(|error| violation(media_id, &error))?,
            permalink: Some(
                PostPermalink::parse(&permalink).map_err(|error| violation(media_id, &error))?,
            ),
            owner: owner_ref(owner, media_id)?,
            author: None,
            published_at: Some(instant_from_time(published_at, media_id)?),
            captured_at: instant_from_time(captured_at, media_id)?,
            text: match caption.as_deref() {
                Some(text) if !text.is_empty() => {
                    Some(PostText::parse(text).map_err(|error| text_violation(media_id, error))?)
                }
                _ => None,
            },
            media: Vec::new(),
            relations: Vec::new(),
            folders: Vec::new(),
            content_digest: digest,
            raw_blob: Some(BlobRef {
                owner_service: BlobOwner::parse(PRODUCER_NAME)
                    .map_err(|error| violation(media_id, &error))?,
                digest: ContentDigest {
                    algorithm: DigestAlgorithm::Sha256,
                    hex: DigestHex::parse(&blob_ref)
                        .map_err(|error| violation(media_id, &error))?,
                },
                media_type: MediaType::parse("application/json")
                    .map_err(|error| violation(media_id, &error))?,
                length_bytes: u64::try_from(byte_size)
                    .map_err(|error| text_violation(media_id, error))?,
            }),
            acquisition: AcquisitionMethod::OfficialApi,
            saved_authority: SavedAuthority::AuthoritativePlatformState,
            completeness: CaptureCompleteness::Partial,
            upstream_availability: UpstreamAvailability::Available,
            checkpoint: checkpoint
                .map(SyncCheckpointCursor::parse)
                .transpose()
                .map_err(|error| text_violation(media_id, error))?,
            warnings: vec![own_media_warning()],
            extensions: Extensions::default(),
        };
        snapshot
            .validate()
            .map_err(|error| text_violation(media_id, error))?;
        let source_uuid = snapshot.social_source_id.to_string();
        let owner_value = owner.to_string();
        let payload_value = if kind == FactKind::Captured {
            envelope_value_at(
                &SocialSourceCaptured {
                    source: snapshot,
                    operation_id: None,
                    extensions: Extensions::default(),
                },
                &source_uuid,
                &owner_value,
                instant_from_time(captured_at, media_id)?,
            )?
        } else {
            envelope_value_at(
                &SocialSourceUpdated {
                    source: snapshot,
                    operation_id: None,
                    extensions: Extensions::default(),
                },
                &source_uuid,
                &owner_value,
                instant_from_time(captured_at, media_id)?,
            )?
        };
        if outbox::append(transaction, "media", media_id, payload_value)
            .await?
            .is_some()
        {
            appended = appended.saturating_add(1);
        }
    }
    Ok(appended)
}

fn own_media_content_digest(
    provider_media_id: &str,
    permalink: &str,
    caption: Option<&str>,
    published_at: time::OffsetDateTime,
) -> Result<ContentDigest, PublishError> {
    let published = published_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| text_violation(Uuid::nil(), error))?;
    let value = serde_json::json!({
        "provider_media_id": provider_media_id,
        "permalink": permalink,
        "caption": caption,
        "published_at": published,
        "media": []
    });
    let bytes = serde_json::to_vec(&value)?;
    let mut hex = String::with_capacity(64);
    for byte in sha2::Sha256::digest(bytes) {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(ContentDigest {
        algorithm: DigestAlgorithm::Sha256,
        hex: DigestHex::parse(&hex).map_err(|error| violation(Uuid::nil(), &error))?,
    })
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals fail loudly if their grammar changes"
)]
fn own_media_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.media_not_archived")
            .expect("static warning code parses"),
        message: SafeMessage::parse(
            "Metadata-only sync: media bytes are not archived under the current media policy.",
        )
        .expect("static warning message parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}

/// Which fact a publication represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactKind {
    /// `social.source.captured.v1`: first preservation of this source.
    Captured,
    /// `social.source.updated.v1`: the normalized record changed.
    Updated,
}

/// Appends one social-source fact to the outbox inside the caller's open
/// transaction, so the fact commits or aborts with the state change it
/// describes. `operation` hands an operation of the user over to Knowledge, which ends it. The stored payload is the complete canonical envelope, so a
/// redelivery is byte-identical and consumers need nothing but the row.
///
/// # Errors
///
/// [`PublishError`] when the snapshot cannot be built truthfully from stored
/// rows or the insert fails.
pub async fn append_fact(
    transaction: &mut PgConnection,
    kind: FactKind,
    capture_id: Uuid,
    operation: Option<OperationId>,
) -> Result<Uuid, PublishError> {
    let snapshot = build_snapshot(transaction, capture_id).await?;
    let source_uuid = snapshot.social_source_id.to_string();
    // The bare owner uuid: TenantRef's own Display carries the `user:` kind,
    // and the envelope template adds it back itself.
    let owner = snapshot.owner.user_id().0.to_string();
    let payload_value = if kind == FactKind::Captured {
        envelope_value(
            &SocialSourceCaptured {
                source: snapshot,
                operation_id: operation,
                extensions: Extensions::default(),
            },
            &source_uuid,
            &owner,
        )?
    } else {
        envelope_value(
            &SocialSourceUpdated {
                source: snapshot,
                operation_id: operation,
                extensions: Extensions::default(),
            },
            &source_uuid,
            &owner,
        )?
    };

    append_new(transaction, "capture", capture_id, payload_value).await
}

/// Queues an envelope that nothing can have queued before, because its event id is new.
async fn append_new(
    transaction: &mut PgConnection,
    aggregate_type: &'static str,
    aggregate_id: Uuid,
    envelope: serde_json::Value,
) -> Result<Uuid, PublishError> {
    outbox::append(transaction, aggregate_type, aggregate_id, envelope)
        .await?
        .ok_or_else(|| {
            PublishError::ContractViolation(aggregate_id, "the fact is already queued".to_owned())
        })
}

/// The id the envelope carries, which is also the outbox row id and the `Nats-Msg-Id` the relay
/// publishes under (XR-021 CONTRACTS.md S02 rule 1).
pub(crate) fn envelope_event_id(envelope: &serde_json::Value) -> Result<Uuid, PublishError> {
    envelope
        .get("event_id")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| Uuid::parse_str(raw).ok())
        .ok_or_else(|| {
            PublishError::ContractViolation(
                Uuid::nil(),
                "the envelope carries no event id".to_owned(),
            )
        })
}

/// Wraps one payload into its complete canonical envelope as JSON. The
/// template carries every required envelope member; `set_payload` binds the
/// real type and body so a mismatched event type can never be read as a
/// social payload downstream.
fn envelope_value<P>(
    payload: &P,
    source_uuid: &str,
    owner: &str,
) -> Result<serde_json::Value, PublishError>
where
    P: EventPayload + serde::Serialize + Sync,
{
    envelope_value_at(payload, source_uuid, owner, WireTimestamp::now())
}

fn envelope_value_at<P>(
    payload: &P,
    source_uuid: &str,
    owner: &str,
    occurred_at: WireTimestamp,
) -> Result<serde_json::Value, PublishError>
where
    P: EventPayload + serde::Serialize + Sync,
{
    let template = serde_json::json!({
        "event_id": Uuid::now_v7().to_string(),
        "event_type": P::EVENT_TYPE,
        "occurred_at": occurred_at.to_wire(),
        "producer": PRODUCER_NAME,
        "aggregate_id": format!("social_source:{source_uuid}"),
        "correlation_id": format!("user:{owner}"),
        "tenant_id": format!("user:{owner}"),
        "schema_version": 1,
        "payload": {}
    });
    let mut envelope = EventEnvelope::from_json(serde_json::to_vec(&template)?.as_slice())
        .map_err(|error| {
            PublishError::ContractViolation(
                Uuid::nil(),
                format!(
                    "envelope template refused: {error} ({})",
                    std::error::Error::source(&error)
                        .map_or_else(|| "no cause".to_owned(), std::string::ToString::to_string)
                ),
            )
        })?;
    envelope.set_payload(payload).map_err(|error| {
        PublishError::ContractViolation(Uuid::nil(), format!("payload refused: {error}"))
    })?;
    let canonical = envelope.to_canonical_json().map_err(|error| {
        PublishError::ContractViolation(Uuid::nil(), format!("envelope re-render failed: {error}"))
    })?;
    Ok(serde_json::from_str(&canonical)?)
}

/// Appends a local removal fact inside the caller's open transaction.
///
/// It says only that Ratatoskr no longer preserves the source, and nothing about
/// the post at the provider.
///
/// # Errors
///
/// Returns [`PublishError`] when the capture is unknown, malformed, or the
/// outbox insert cannot be written.
pub async fn append_removal_fact(
    transaction: &mut PgConnection,
    capture_id: Uuid,
    reason: RemovalReason,
    removed_at: WireTimestamp,
) -> Result<Uuid, PublishError> {
    let (owner, canonical_url): (Uuid, String) = sqlx::query_as(
        "select user_ref, canonical_url from instagram_archive.captures where capture_id = $1",
    )
    .bind(capture_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(PublishError::Persistence)?;
    let permalink = crate::permalink::canonicalize(&canonical_url)
        .map_err(|_| PublishError::InvalidStoredPermalink(capture_id))?;
    append_source_removal_fact(
        transaction,
        owner,
        source_identity(owner, &permalink.url),
        "capture",
        capture_id,
        reason,
        removed_at,
    )
    .await
}

/// Appends a canonical removal request for an already-derived social source.
///
/// This narrow internal boundary lets privacy deletion publish official-media
/// removals after owner/source identity is established and before local rows
/// are erased.
pub(crate) async fn append_source_removal_fact(
    transaction: &mut PgConnection,
    owner: Uuid,
    source_id: Uuid,
    aggregate_type: &'static str,
    aggregate_id: Uuid,
    reason: RemovalReason,
    removed_at: WireTimestamp,
) -> Result<Uuid, PublishError> {
    let source_uuid = source_id.to_string();
    let owner_value = owner.to_string();
    let payload = SocialSourceRemoved {
        social_source_id: parse_source_id(
            Uuid::parse_str(&source_uuid).map_err(|error| text_violation(aggregate_id, error))?,
            aggregate_id,
        )?,
        owner: owner_ref(owner, aggregate_id)?,
        reason,
        removed_at,
        extensions: Extensions::default(),
    };
    let payload_value = envelope_value_at(&payload, &source_uuid, &owner_value, removed_at)?;
    append_new(transaction, aggregate_type, aggregate_id, payload_value).await
}

/// Reads stored rows back into one truthful snapshot.
async fn build_snapshot(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<SocialSourceSnapshot, PublishError> {
    let (owner, canonical_url, acquisition_wire, captured_at): (
        Uuid,
        String,
        String,
        time::OffsetDateTime,
    ) = sqlx::query_as(
        "select user_ref, canonical_url, acquisition_method, captured_at \
         from instagram_archive.captures where capture_id = $1",
    )
    .bind(capture_id)
    .fetch_one(&mut *connection)
    .await
    .map_err(PublishError::Persistence)?;

    let permalink = crate::permalink::canonicalize(&canonical_url)
        .map_err(|_| PublishError::InvalidStoredPermalink(capture_id))?;
    let text = capture_text::current(connection, capture_id).await?;
    // The extension of the owner read the text from the open post, so the text is what this
    // capture proves then, whatever the way of the first link was.
    let acquisition = if text.is_some() {
        AcquisitionMethod::BrowserExtension
    } else {
        acquisition_from_token(capture_id, &acquisition_wire)?
    };
    let observed_at = text
        .as_ref()
        .map_or(captured_at, |text| captured_at.max(text.captured_at));
    let mut warnings = vec![media_warning()];
    if text.is_none() {
        warnings.push(text_warning());
    }

    let mut snapshot = SocialSourceSnapshot {
        social_source_id: parse_source_id(source_identity(owner, &permalink.url), capture_id)?,
        platform: Platform::parse(SOCIAL_PLATFORM)
            .map_err(|error| violation(capture_id, &error))?,
        external_post_id: EntityLocalId::parse(&permalink.shortcode)
            .map_err(|error| violation(capture_id, &error))?,
        permalink: Some(
            PostPermalink::parse(&permalink.url).map_err(|error| violation(capture_id, &error))?,
        ),
        owner: owner_ref(owner, capture_id)?,
        author: None,
        published_at: None,
        captured_at: instant_from_time(observed_at, capture_id)?,
        text: text
            .map(|text| PostText::parse(&text.body))
            .transpose()
            .map_err(|_| {
                PublishError::ContractViolation(capture_id, "the stored text".to_owned())
            })?,
        media: Vec::new(),
        relations: Vec::new(),
        folders: Vec::new(),
        // Replaced below by the digest of the snapshot itself, which needs every other field.
        content_digest: ContentDigest {
            algorithm: DigestAlgorithm::Sha256,
            hex: DigestHex::parse(&crate::hex_encode(&[0; 32]))
                .map_err(|error| violation(capture_id, &error))?,
        },
        // No provider answered, so there is no raw evidence of one.
        raw_blob: None,
        acquisition,
        saved_authority: SavedAuthority::ExplicitUserCapture,
        completeness: CaptureCompleteness::Partial,
        // Nobody asked the provider. The contract has no value for that, and no value of it says
        // that the post is gone; the warning of a link without a text states the gap.
        upstream_availability: UpstreamAvailability::Available,
        checkpoint: None,
        warnings,
        extensions: Extensions::default(),
    };
    snapshot.content_digest = snapshot_content_digest(&snapshot);
    Ok(snapshot)
}

/// Maps the stored acquisition token to the contract vocabulary; an unknown token fails
/// construction rather than being coerced.
fn acquisition_from_token(
    capture_id: Uuid,
    token: &str,
) -> Result<AcquisitionMethod, PublishError> {
    Ok(match token {
        "official_api" => AcquisitionMethod::OfficialApi,
        "share_extension" => AcquisitionMethod::ShareExtension,
        "browser_extension" => AcquisitionMethod::BrowserExtension,
        "sent_link" => AcquisitionMethod::SentLink,
        "public_resolution" => AcquisitionMethod::PublicResolution,
        "data_export" => AcquisitionMethod::DataExport,
        "legacy_import" => AcquisitionMethod::LegacyImport,
        other => {
            return Err(PublishError::ContractViolation(
                capture_id,
                format!("unknown acquisition token {other}"),
            ));
        }
    })
}

/// The digest of the capture's current snapshot, read from stored rows with the function the
/// publisher uses, so a completion can be matched against what is current.
pub(crate) async fn current_content_digest(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<ContentDigest, PublishError> {
    let snapshot = build_snapshot(connection, capture_id).await?;
    Ok(snapshot.content_digest)
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals; a typo fails this test loudly instead of publishing"
)]
fn media_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.media_not_archived")
            .expect("a static code literal parses"),
        message: SafeMessage::parse(
            "Metadata-only capture: media bytes are not archived under the current media policy.",
        )
        .expect("a static message literal parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals; a typo fails every publishing test"
)]
fn text_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.text_not_captured")
            .expect("a static code literal parses"),
        message: SafeMessage::parse(
            "Saved link: the text and the current availability of the post are not verified.",
        )
        .expect("a static message literal parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}

/// The contract identity of the source that a capture of `owner` preserves.
pub(crate) fn source_id(
    owner: Uuid,
    canonical_url: &str,
    capture_id: Uuid,
) -> Result<ratatoskr_identifiers::SocialSourceId, PublishError> {
    parse_source_id(source_identity(owner, canonical_url), capture_id)
}

fn owner_ref(owner: Uuid, capture_id: Uuid) -> Result<TenantRef, PublishError> {
    TenantRef::parse(&format!("user:{owner}")).map_err(|error| text_violation(capture_id, error))
}

fn parse_source_id(
    value: Uuid,
    capture_id: Uuid,
) -> Result<ratatoskr_identifiers::SocialSourceId, PublishError> {
    ratatoskr_identifiers::SocialSourceId::parse(&value.to_string())
        .map_err(|error| text_violation(capture_id, error))
}

/// Converts the storage clock type into the contract instant via its canonical
/// wire form.
pub(crate) fn instant_from_time(
    value: time::OffsetDateTime,
    capture_id: Uuid,
) -> Result<WireTimestamp, PublishError> {
    let rendered = value
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| text_violation(capture_id, error))?;
    let canonical = rendered.replace("+00:00", "Z");
    WireTimestamp::parse(&canonical).map_err(|error| text_violation(capture_id, error))
}
