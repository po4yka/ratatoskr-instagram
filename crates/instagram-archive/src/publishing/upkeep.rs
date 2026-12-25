//! What the relay of the runtime crate leaves to the service: the operator gauges and the deletion of
//! rows that nothing needs any more.

use std::time::Duration;

use super::removal_ack::{
    OLDEST_UNACKNOWLEDGED_TOMBSTONE_AGE_SECONDS, UNACKNOWLEDGED_TOMBSTONES, unacknowledged_removals,
};
use crate::Database;

/// Gauge of outbox rows that still have to be published.
pub const OUTBOX_UNPUBLISHED_DEPTH: &str = "instagram_outbox_unpublished_depth";
/// Gauge of outbox rows that will never be published, because the server cannot take them.
pub const OUTBOX_UNDELIVERABLE: &str = "instagram_outbox_undeliverable";

/// How long a finished row stays: the 7 days for which the events stream keeps a message.
pub const KEEP_FINISHED: Duration = Duration::from_hours(7 * 24);

/// Sets the outbox gauges and the two gauges that tell an operator Knowledge has not answered.
///
/// # Errors
///
/// [`sqlx::Error`] when a read fails.
pub async fn refresh_gauges(database: &Database) -> Result<(), sqlx::Error> {
    let mut connection = database.pool().acquire().await?;
    let stats = database.outbox()?.stats(&mut connection).await?;
    drop(connection);
    metrics::gauge!(OUTBOX_UNPUBLISHED_DEPTH).set(gauge_value(stats.pending));
    metrics::gauge!(OUTBOX_UNDELIVERABLE).set(gauge_value(stats.undeliverable));
    let waiting = unacknowledged_removals(database.pool()).await?;
    metrics::gauge!(UNACKNOWLEDGED_TOMBSTONES).set(gauge_value(waiting.count));
    metrics::gauge!(OLDEST_UNACKNOWLEDGED_TOMBSTONE_AGE_SECONDS).set(waiting.oldest_age_seconds);
    Ok(())
}

fn gauge_value(count: i64) -> f64 {
    u32::try_from(count).map_or(f64::from(u32::MAX), f64::from)
}

/// Deletes up to `limit` finished rows that were published more than `age` ago, and returns how
/// many: operation reports, notifications, and removals that Knowledge applied.
///
/// A captured or updated fact stays, because later work reads it to decide whether and as what a
/// source is published. A refused removal stays for the operator.
///
/// # Errors
///
/// [`sqlx::Error`] when the delete fails.
pub async fn delete_finished(
    pool: &sqlx::PgPool,
    age: Duration,
    limit: u32,
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query(
        "with old as materialized ( \
             select message_id from instagram_archive.outbox \
             where published_at < clock_timestamp() - make_interval(secs => $1) \
               and (subject in ('evt.platform.operation.reported.v1', \
                                'evt.platform.notification.raised.v1') \
                    or ack_outcome = 'applied') \
             limit $2 for update skip locked) \
         delete from instagram_archive.outbox as gone using old \
         where gone.message_id = old.message_id",
    )
    .bind(age.as_secs_f64())
    .bind(i64::from(limit))
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected())
}
