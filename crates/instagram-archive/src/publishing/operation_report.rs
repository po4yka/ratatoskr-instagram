//! Platform operation reports for explicit captures (XR-021 CONTRACTS.md S10 CD1, CD2, CD7).
//!
//! A report is the complete canonical `platform.operation.reported.v1` envelope stored in the
//! outbox in the caller's open transaction, so it commits or aborts with the state change it
//! describes. The envelope's `event_id` is the outbox row id, which the relay uses as the
//! `Nats-Msg-Id` header.

use ratatoskr_event_envelope::EventEnvelope;
use ratatoskr_identifiers::{CommandId, EntityRef, EventId, OperationId, UserId};
use ratatoskr_operation_contracts::OperationReported;
use ratatoskr_social_contracts::report_envelope;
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
    super::append_new(transaction, aggregate_type, aggregate_id, payload).await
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
