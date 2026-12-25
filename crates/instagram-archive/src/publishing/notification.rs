//! The notification of a user, as `platform.notification.raised.v1`.

use ratatoskr_event_envelope::{EventEnvelope, EventPayload as _};
use ratatoskr_notification_contracts::NotificationRaised;
use sqlx::PgConnection;
use uuid::Uuid;

use super::{PRODUCER_NAME, PublishError, append_new, text_violation};

/// Queues a notification for `owner` about one account in the caller's transaction.
///
/// # Errors
///
/// [`PublishError`] when the notification breaks its contract or the insert fails.
pub(crate) async fn append_notification(
    transaction: &mut PgConnection,
    owner: Uuid,
    account_id: Uuid,
    notification: &NotificationRaised,
) -> Result<Uuid, PublishError> {
    let event_id = Uuid::now_v7();
    let template = serde_json::json!({
        "event_id": event_id,
        "event_type": NotificationRaised::EVENT_TYPE,
        "occurred_at": ratatoskr_identifiers::WireTimestamp::now().to_wire(),
        "producer": PRODUCER_NAME,
        "aggregate_id": format!("notification:{}", notification.notification_id.0),
        "correlation_id": format!("event:{event_id}"),
        "tenant_id": format!("user:{owner}"),
        "schema_version": 1,
        "payload": {}
    });
    let refused = |error: &dyn std::fmt::Display| text_violation(account_id, error);
    let mut envelope = EventEnvelope::from_json(serde_json::to_vec(&template)?.as_slice())
        .map_err(|error| refused(&error))?;
    envelope
        .set_payload(notification)
        .map_err(|error| refused(&error))?;
    let canonical = envelope
        .to_canonical_json()
        .map_err(|error| refused(&error))?;
    let payload = serde_json::from_str(&canonical)?;
    append_new(transaction, "account", account_id, payload).await
}
