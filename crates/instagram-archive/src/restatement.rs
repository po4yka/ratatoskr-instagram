//! States one unchanged source again.
//!
//! A capture publishes for a command, and an export post only while its digest is new. Knowledge
//! deletes what it holds when the owner deletes the item from the library, so it needs the present
//! snapshot again when the owner brings the item back. No request goes to Instagram, and no source
//! changes.

use sqlx::PgConnection;
use uuid::Uuid;

use crate::Database;
use crate::data_export::{ImportError, state_export_post};
use crate::publishing::{FactKind, PublishError, append_fact};

/// What came of a request to state one source again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restatement {
    /// One `social.source.updated.v1` with the present snapshot is queued.
    Stated,
    /// The post of an export waits for its first portion, so Knowledge never had it.
    Unavailable,
    /// The source is unknown, of another owner, or was removed.
    NotFound,
}

/// Why a source could not be stated again. Nothing is queued then.
#[derive(Debug, thiserror::Error)]
pub enum RestatementError {
    /// A query failed.
    #[error("the source could not be read")]
    Persistence(#[from] sqlx::Error),
    /// The fact of a capture could not be built or queued.
    #[error("the fact of a capture could not be queued")]
    Capture(#[from] PublishError),
    /// The fact of an export post could not be built or queued.
    #[error("the fact of an export post could not be queued")]
    Export(#[from] ImportError),
}

impl Database {
    /// Queues the present snapshot of one source of `owner` again, captured or imported. The fact
    /// names no operation, because no operation waits for it.
    ///
    /// # Errors
    ///
    /// [`RestatementError`] when the database fails or a stored value does not fit the contracts.
    pub async fn restate_source(
        &self,
        owner: Uuid,
        source_id: Uuid,
    ) -> Result<Restatement, RestatementError> {
        let mut transaction = self.pool().begin().await?;
        let capture: Option<Option<Uuid>> = sqlx::query_scalar(
            "select capture_id from instagram_archive.library_posts \
             where source_id = $1 and user_ref = $2",
        )
        .bind(source_id)
        .bind(owner)
        .fetch_optional(&mut *transaction)
        .await?;
        let restatement = match capture {
            None => Restatement::NotFound,
            Some(Some(capture_id)) => state_capture(&mut transaction, capture_id).await?,
            Some(None) => {
                if state_export_post(&mut transaction, source_id).await? {
                    Restatement::Stated
                } else {
                    Restatement::Unavailable
                }
            }
        };
        transaction.commit().await?;
        Ok(restatement)
    }
}

async fn state_capture(
    transaction: &mut PgConnection,
    capture_id: Uuid,
) -> Result<Restatement, RestatementError> {
    // A removal takes the same lock, so no fact follows the one of the removal.
    let preserved: Option<Uuid> = sqlx::query_scalar(
        "select capture_id from instagram_archive.captures \
         where capture_id = $1 and status = 'preserved' for update",
    )
    .bind(capture_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if preserved.is_none() {
        return Ok(Restatement::NotFound);
    }
    append_fact(transaction, FactKind::Updated, capture_id, None).await?;
    Ok(Restatement::Stated)
}
