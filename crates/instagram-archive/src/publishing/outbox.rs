//! The one insert into the outbox that `ratatoskr-service-runtime` relays.
//!
//! The crate can queue a message itself, but this service writes two columns of its own in the same
//! statement: the unique content key of Data Export media covers them, and a second statement would turn its
//! conflict into an error.

use ratatoskr_service_runtime::{Inbox, Outbox, SchemaName};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{PublishError, envelope_event_id};
use crate::Database;

/// The schema that holds the outbox and the inbox.
const SCHEMA: &str = "instagram_archive";

/// Queues a complete canonical envelope for `evt.<event_type>` in the caller's transaction, under the
/// event id of the envelope. Returns `None` when the same content is already queued.
pub(super) async fn append(
    transaction: &mut PgConnection,
    aggregate_type: &'static str,
    aggregate_id: Uuid,
    envelope: serde_json::Value,
) -> Result<Option<Uuid>, PublishError> {
    let event_id = envelope_event_id(&envelope)?;
    let inserted = sqlx::query(
        "insert into instagram_archive.outbox \
         (message_id, subject, payload, aggregate_type, aggregate_id) \
         values ($1, 'evt.' || ($2::jsonb ->> 'event_type'), $2, $3, $4) \
         on conflict do nothing",
    )
    .bind(event_id)
    .bind(envelope)
    .bind(aggregate_type)
    .bind(aggregate_id)
    .execute(transaction)
    .await?;
    Ok((inserted.rows_affected() == 1).then_some(event_id))
}

impl Database {
    /// The outbox of this service, as the runtime crate takes it.
    ///
    /// # Errors
    ///
    /// `sqlx::Error` when the schema name is refused, which the tests rule out.
    pub fn outbox(&self) -> Result<Outbox, sqlx::Error> {
        Ok(Outbox::new(schema()?))
    }

    /// The inbox of this service, as the runtime crate takes it.
    ///
    /// # Errors
    ///
    /// `sqlx::Error` when the schema name is refused, which the tests rule out.
    pub fn inbox(&self) -> Result<Inbox, sqlx::Error> {
        Ok(Inbox::new(schema()?))
    }
}

fn schema() -> Result<SchemaName, sqlx::Error> {
    SchemaName::parse(SCHEMA).map_err(|error| sqlx::Error::Configuration(error.into()))
}
