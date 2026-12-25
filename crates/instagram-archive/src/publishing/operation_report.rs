//! Platform operation reports: for explicit captures (XR-021 CONTRACTS.md S10 CD1, CD2, CD7) and for
//! imports of a Data Export.
//!
//! A report is the complete canonical `platform.operation.reported.v1` envelope stored in the
//! outbox in the caller's open transaction, so it commits or aborts with the state change it
//! describes. The envelope's `event_id` is the outbox row id, which the relay uses as the
//! `Nats-Msg-Id` header.

use ratatoskr_event_envelope::{
    EnvelopeSchemaVersion, EventEnvelope, EventPayload as _, ProducerName,
};
use ratatoskr_identifiers::{
    CommandId, EntityRef, EventId, Extensions, OperationId, TenantRef, UserId, WireTimestamp,
};
use ratatoskr_operation_contracts::OperationReported;
use ratatoskr_social_contracts::{data_export_receipt::DATA_EXPORT_KIND, report_envelope};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{PRODUCER_NAME, PublishError, text_violation};

/// Appends one operation report to the outbox inside the caller's transaction.
///
/// `capture_id` names the capture the operation belongs to; `None` is the one case where no
/// capture exists, a command whose permalink this service cannot map, and the report then
/// aggregates on the operation itself. The envelope correlates with
/// the operation (`operation:<id>`) and names the command as its cause (`command:<id>`).
///
/// # Errors
///
/// [`PublishError`] when the report breaks its contract or the insert fails.
pub(crate) async fn append_operation_report(
    transaction: &mut PgConnection,
    capture_id: Option<Uuid>,
    owner: Uuid,
    command_id: Uuid,
    report: &OperationReported,
) -> Result<Uuid, PublishError> {
    let operation_id = report.operation_id.0;
    let (aggregate_type, aggregate_id, aggregate) = match capture_id {
        Some(capture) => (
            "capture",
            capture,
            EntityRef::parse(&format!("capture:{capture}"))
                .map_err(|error| text_violation(capture, error))?,
        ),
        None => (
            "operation",
            operation_id,
            report.operation_id.as_entity_ref(),
        ),
    };
    let event_id = Uuid::now_v7();
    let envelope = report_envelope(
        PRODUCER_NAME,
        UserId(owner),
        OperationId(operation_id),
        aggregate,
        CommandId(command_id),
        EventId(event_id),
        report,
    )
    .map_err(|error| text_violation(aggregate_id, error))?;
    let payload = canonical_value(&envelope, aggregate_id)?;
    super::outbox::append(transaction, aggregate_type, aggregate_id, payload).await
}

/// Appends the end of one import to the outbox inside the caller's transaction. The delivery was an
/// HTTP request, so the envelope names no command as its cause.
pub(crate) async fn append_import_report(
    transaction: &mut PgConnection,
    run_id: Uuid,
    owner: Uuid,
    report: &OperationReported,
) -> Result<(), PublishError> {
    let refused = |error: &dyn std::fmt::Display| text_violation(run_id, error);
    report.validate().map_err(|error| refused(&error))?;
    let serde_json::Value::Object(payload) = serde_json::to_value(report)? else {
        return Err(refused(&"the report is no object"));
    };
    let envelope = EventEnvelope {
        event_id: EventId(Uuid::now_v7()),
        event_type: OperationReported::event_type(),
        occurred_at: WireTimestamp::now(),
        producer: ProducerName::parse(PRODUCER_NAME).map_err(|error| refused(&error))?,
        aggregate_id: EntityRef::parse(&format!("{DATA_EXPORT_KIND}:{run_id}"))
            .map_err(|error| refused(&error))?,
        correlation_id: report.operation_id.as_entity_ref(),
        causation_id: None,
        tenant_id: Some(TenantRef::of_user(UserId(owner))),
        schema_version: EnvelopeSchemaVersion::CURRENT,
        payload,
        extensions: Extensions::new(),
    };
    let payload = canonical_value(&envelope, run_id)?;
    super::outbox::append(transaction, "import", run_id, payload).await?;
    Ok(())
}

/// Renders the envelope through its canonical form so the stored bytes are what a consumer
/// would re-encode.
fn canonical_value(
    envelope: &EventEnvelope,
    aggregate_id: Uuid,
) -> Result<serde_json::Value, PublishError> {
    let canonical = envelope
        .to_canonical_json()
        .map_err(|error| text_violation(aggregate_id, error))?;
    Ok(serde_json::from_str(&canonical)?)
}
