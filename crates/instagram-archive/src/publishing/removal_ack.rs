//! The acknowledgement of a deletion fact (XR-021 CONTRACTS.md R5-11 rule 4).

use std::time::Duration;

use uuid::Uuid;

/// The subject of the one fact Knowledge acknowledges: a removal is kept and queued again until the
/// acknowledgement arrives.
pub const REMOVAL_SUBJECT: &str = "evt.social.source.removed.v1";

/// Counter of removals queued again because Knowledge had not acknowledged them.
pub const TOMBSTONE_RESENT_TOTAL: &str = "instagram_tombstone_resent_total";
/// Counter of removals Knowledge refused.
pub const TOMBSTONE_REFUSED_TOTAL: &str = "instagram_tombstone_refused_total";
/// Gauge of removals Knowledge has not acknowledged yet.
pub const UNACKNOWLEDGED_TOMBSTONES: &str = "instagram_unacknowledged_tombstones";
/// Gauge of the age in seconds of the oldest removal Knowledge has not acknowledged.
pub const OLDEST_UNACKNOWLEDGED_TOMBSTONE_AGE_SECONDS: &str =
    "instagram_oldest_unacknowledged_tombstone_age_seconds";

/// How long a published removal waits for Knowledge before it is published again, and the
/// longest the wait between two copies grows to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResendPolicy {
    /// The delay before the first republish; each later delay doubles.
    pub after: Duration,
    /// The longest delay between two republishes.
    pub cap: Duration,
}

impl Default for ResendPolicy {
    /// The documented defaults: 600 seconds before the first republish, at most 21600 between two.
    fn default() -> Self {
        Self::new(Duration::from_mins(10), Duration::from_hours(6))
    }
}

impl ResendPolicy {
    /// A policy from the delay and the cap.
    #[must_use]
    pub const fn new(after: Duration, cap: Duration) -> Self {
        Self { after, cap }
    }
}

/// What Knowledge did with a removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckOutcome {
    /// The removal was applied, or repeated one that had been.
    Applied,
    /// Knowledge refused it; the data stays there and an operator must look.
    Refused,
}

impl AckOutcome {
    /// The value stored in `ack_outcome`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Refused => "refused",
        }
    }
}

/// The removals Knowledge has not acknowledged yet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnacknowledgedRemovals {
    /// How many there are.
    pub count: i64,
    /// Seconds since the oldest was created, or zero when there is none.
    pub oldest_age_seconds: f64,
}

/// Queues every published removal again whose wait for Knowledge is over, and returns how many.
///
/// The wait counts from the last publish and is the least of `policy.after * 2^resend_count` and
/// `policy.cap`. Clearing `published_at` hands the row back to the relay, which publishes the stored
/// bytes under the same message id. `enqueued_at` and the attempts start again, so the age of the
/// oldest pending message stays the time that a message waits for the bus.
///
/// The exponent stops at 30, far beyond the point where the cap wins, so a removal that waits for
/// years cannot overflow the arithmetic.
///
/// # Errors
///
/// [`sqlx::Error`] when the update fails.
pub async fn queue_due_removals(
    pool: &sqlx::PgPool,
    policy: ResendPolicy,
) -> Result<u64, sqlx::Error> {
    let queued = sqlx::query(
        "update instagram_archive.outbox \
         set published_at = null, stream_sequence = null, last_error = null, \
             attempt_count = 0, resend_count = resend_count + 1, \
             enqueued_at = clock_timestamp(), next_attempt_at = clock_timestamp() \
         where subject = $1 and acknowledged_at is null \
           and published_at <= clock_timestamp() - make_interval(secs => \
                 least($2::float8 * power(2::float8, least(resend_count, 30)::float8), \
                       $3::float8))",
    )
    .bind(REMOVAL_SUBJECT)
    .bind(policy.after.as_secs_f64())
    .bind(policy.cap.as_secs_f64())
    .execute(pool)
    .await?
    .rows_affected();
    metrics::counter!(TOMBSTONE_RESENT_TOTAL).increment(queued);
    if queued > 0 {
        tracing::info!(queued, "unacknowledged removals are published again");
    }
    Ok(queued)
}

/// Records Knowledge's answer on the removal `event_id` of `tenant` (the wire form of the
/// acknowledgement's owner, `user:<uuid>`), and reports whether a row changed.
///
/// An unknown id, another tenant's row, a row that is not a removal and an already acknowledged
/// row change nothing.
///
/// # Errors
///
/// [`sqlx::Error`] when the update fails.
pub async fn acknowledge(
    connection: &mut sqlx::PgConnection,
    event_id: Uuid,
    tenant: &str,
    outcome: AckOutcome,
) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query(
        "update instagram_archive.outbox \
         set acknowledged_at = now(), ack_outcome = $4 \
         where message_id = $1 and subject = $2 and payload ->> 'tenant_id' = $3 \
           and acknowledged_at is null",
    )
    .bind(event_id)
    .bind(REMOVAL_SUBJECT)
    .bind(tenant)
    .bind(outcome.as_str())
    .execute(connection)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// Counts the unacknowledged removals and ages the oldest.
///
/// # Errors
///
/// [`sqlx::Error`] when the read fails.
pub async fn unacknowledged_removals(
    pool: &sqlx::PgPool,
) -> Result<UnacknowledgedRemovals, sqlx::Error> {
    let (count, oldest_age_seconds): (i64, f64) = sqlx::query_as(
        "select count(*), coalesce(extract(epoch from \
                now() - min((payload ->> 'occurred_at')::timestamptz)), 0)::float8 \
         from instagram_archive.outbox \
         where subject = $1 and acknowledged_at is null",
    )
    .bind(REMOVAL_SUBJECT)
    .fetch_one(pool)
    .await?;
    Ok(UnacknowledgedRemovals {
        count,
        oldest_age_seconds,
    })
}
