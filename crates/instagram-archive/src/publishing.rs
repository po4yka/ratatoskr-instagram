//! Social-source publishing: snapshot construction from stored rows,
//! transactional outbox appends, and the repeats of an unacknowledged removal. The relay itself is the
//! one of `ratatoskr-service-runtime`.
//!
//! Every published field is read back from storage; nothing is carried over
//! from request payloads, so a published snapshot can never claim more than
//! the archive proves. User notes never enter this module's output.

use ratatoskr_event_envelope::{EventEnvelope, EventPayload};
use ratatoskr_identifiers::{
    ContentDigest, Extensions, IdentifierError, OperationId, TenantRef, WireTimestamp,
};
use ratatoskr_social_contracts::{
    RemovalReason, SocialSourceCaptured, SocialSourceRemoved, SocialSourceSnapshot,
    SocialSourceUpdated,
};
use sqlx::PgConnection;
use uuid::Uuid;

mod data_export;
mod notification;
mod operation_report;
mod outbox;
mod own_post;
mod removal_ack;
mod snapshot;
mod snapshot_digest;
mod upkeep;

pub(crate) use data_export::append_fact as append_data_export_fact;
pub(crate) use notification::append_notification;
pub(crate) use operation_report::append_operation_report;
pub(crate) use own_post::{own_post_is_published, publish_next_own_post};
pub use removal_ack::{
    AckOutcome, OLDEST_UNACKNOWLEDGED_TOMBSTONE_AGE_SECONDS, REMOVAL_SUBJECT, ResendPolicy,
    TOMBSTONE_REFUSED_TOTAL, TOMBSTONE_RESENT_TOTAL, UNACKNOWLEDGED_TOMBSTONES,
    UnacknowledgedRemovals, acknowledge, queue_due_removals, unacknowledged_removals,
};
pub(crate) use snapshot::has_text;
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
/// Deterministic by design: every form of the link of one post maps to one identity, because only
/// the shortcode counts, and two owners of one post stay distinct. So a post that its owner captured
/// and published is one source. A text that is not a permalink has an identity of its own.
#[must_use]
pub fn source_identity(owner: Uuid, permalink: &str) -> Uuid {
    match crate::permalink::canonicalize(permalink) {
        Ok(permalink) => permalink_identity(owner, &permalink.shortcode),
        Err(_) => permalink_identity(owner, permalink),
    }
}

/// Derives an identity from a whole permalink. A Data Export names its media rows with it, and it
/// tells two forms of one link apart.
pub(crate) fn permalink_identity(owner: Uuid, canonical_permalink: &str) -> Uuid {
    let mut material = Vec::with_capacity(owner.as_bytes().len() + canonical_permalink.len() + 1);
    material.extend_from_slice(owner.as_bytes());
    material.push(0);
    material.extend_from_slice(canonical_permalink.as_bytes());
    Uuid::new_v5(&IDENTITY_NAMESPACE, &material)
}

/// Derives the identity of an imported post from its identity in the Data Export.
#[must_use]
pub fn own_media_source_identity(owner: Uuid, provider_media_id: &str) -> Uuid {
    let mut material = Vec::with_capacity(owner.as_bytes().len() + provider_media_id.len() + 10);
    material.extend_from_slice(owner.as_bytes());
    material.extend_from_slice(b"\0official\0");
    material.extend_from_slice(provider_media_id.as_bytes());
    Uuid::new_v5(&IDENTITY_NAMESPACE, &material)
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
/// describes. `operation` hands an operation of the user over to Knowledge,
/// which ends it. The stored payload is the complete canonical envelope, so a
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
    let snapshot = snapshot::of_capture(transaction, capture_id).await?;
    append_snapshot(
        transaction,
        kind,
        "capture",
        capture_id,
        snapshot,
        operation,
    )
    .await
}

/// Queues the fact that states `snapshot`, for the aggregate whose rows it was read from.
async fn append_snapshot(
    transaction: &mut PgConnection,
    kind: FactKind,
    aggregate_type: &'static str,
    aggregate_id: Uuid,
    snapshot: SocialSourceSnapshot,
    operation: Option<OperationId>,
) -> Result<Uuid, PublishError> {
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

    append_new(transaction, aggregate_type, aggregate_id, payload_value).await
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
/// This narrow internal boundary lets privacy deletion publish the removal of
/// an own post before its row is erased.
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

/// The digest of the capture's current snapshot, read from stored rows with the function the
/// publisher uses, so a completion can be matched against what is current.
pub(crate) async fn current_content_digest(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<ContentDigest, PublishError> {
    let snapshot = snapshot::of_capture(connection, capture_id).await?;
    Ok(snapshot.content_digest)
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
