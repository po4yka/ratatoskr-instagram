//! The text that the browser extension of an owner read from the open post.
//!
//! A text belongs to one capture, so to one owner. It is private content: it never enters a log, a
//! metric or an error.

use sha2::{Digest as _, Sha256};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

/// A text that a device stated, which holds more than white space. `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct StatedText(String);

impl StatedText {
    /// Takes `text`, or `None` when it is only white space, which is no text.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        (!text.trim().is_empty()).then(|| Self(text.to_owned()))
    }
}

impl std::fmt::Debug for StatedText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "StatedText({} bytes)", self.0.len())
    }
}

/// The current text of one capture.
pub(crate) struct CurrentText {
    /// The text as the device of the owner sent it.
    pub(crate) body: String,
    /// The newest time at which that device stated it.
    pub(crate) captured_at: OffsetDateTime,
}

/// Stores a text of `capture_id`. A text that is known already only takes a newer time.
pub(crate) async fn store(
    connection: &mut PgConnection,
    capture_id: Uuid,
    StatedText(body): &StatedText,
    captured_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into instagram_archive.capture_texts \
         (capture_id, text_hash, body, captured_at, received_at) \
         values ($1, $2, $3, $4, clock_timestamp()) \
         on conflict on constraint capture_texts_pkey do update \
         set captured_at = excluded.captured_at, received_at = excluded.received_at \
         where capture_texts.captured_at <= excluded.captured_at",
    )
    .bind(capture_id)
    .bind(Sha256::digest(body.as_bytes()).as_slice())
    .bind(body)
    .bind(captured_at)
    .execute(connection)
    .await?;
    Ok(())
}

/// The text of `capture_id` with the newest time. A later receipt decides a tie.
pub(crate) async fn current(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<Option<CurrentText>, sqlx::Error> {
    let row: Option<(String, OffsetDateTime)> = sqlx::query_as(
        "select body, captured_at from instagram_archive.capture_texts \
         where capture_id = $1 order by captured_at desc, received_at desc limit 1",
    )
    .bind(capture_id)
    .fetch_optional(connection)
    .await?;
    Ok(row.map(|(body, captured_at)| CurrentText { body, captured_at }))
}

/// Removes every text of `capture_id`, and the facts that hold one. A removal fact stays.
pub(crate) async fn erase(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<(), sqlx::Error> {
    for statement in [
        "delete from instagram_archive.capture_texts where capture_id = $1",
        "delete from instagram_archive.outbox \
         where aggregate_type = 'capture' and aggregate_id = $1 \
           and subject in ('evt.social.source.captured.v1', 'evt.social.source.updated.v1')",
    ] {
        sqlx::query(statement)
            .bind(capture_id)
            .execute(&mut *connection)
            .await?;
    }
    Ok(())
}
