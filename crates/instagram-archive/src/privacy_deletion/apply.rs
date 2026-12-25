//! Atomic SQL erasure.

use super::{
    DeletionRequest, DeletionTarget, PersistenceError, PrivacyDeletionError, Uuid,
    append_removal_fact, instant_from_time, source_identity,
};

pub(super) async fn apply_target_rows(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    request: DeletionRequest,
) -> Result<(), PrivacyDeletionError> {
    let DeletionTarget::Capture(capture_id) = request.target;
    // One owner has one capture of a post, so the removal is the last local holding of the source.
    let (owner, canonical_url): (Uuid, String) = sqlx::query_as(
        "select user_ref, canonical_url from instagram_archive.captures where capture_id = $1",
    )
    .bind(capture_id)
    .fetch_one(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    let removed_at = time::OffsetDateTime::now_utc();
    append_removal_fact(
        transaction,
        capture_id,
        ratatoskr_social_contracts::RemovalReason::UserRequested,
        instant_from_time(removed_at, capture_id)?,
    )
    .await?;
    crate::capture_text::erase(&mut *transaction, capture_id).await?;
    // What still has to reach another service stays: a removal without its answer, and a report.
    sqlx::query(
        "delete from instagram_archive.outbox \
         where aggregate_type = 'capture' and aggregate_id = $1 \
           and not (subject = 'evt.social.source.removed.v1' and acknowledged_at is null) \
           and not (subject = 'evt.platform.operation.reported.v1' and published_at is null)",
    )
    .bind(capture_id)
    .execute(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    sqlx::query(
        "insert into instagram_archive.local_source_removals \
         (user_ref, social_source_id, capture_id, operation_id, reason, removed_at) \
         values ($1, $2, $3, $4, 'user_requested', $5) \
         on conflict (user_ref, social_source_id) do update \
         set removed_at = greatest(local_source_removals.removed_at, excluded.removed_at)",
    )
    .bind(owner)
    .bind(source_identity(owner, &canonical_url))
    .bind(capture_id)
    .bind(request.operation_id)
    .bind(removed_at)
    .execute(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    for statement in [
        "delete from instagram_archive.library_posts where capture_id = $1",
        "delete from instagram_archive.capture_analysis_links where capture_id = $1",
        "delete from instagram_archive.capture_notes where capture_id = $1",
        "delete from instagram_archive.capture_operations where capture_id = $1",
    ] {
        sqlx::query(statement)
            .bind(capture_id)
            .execute(&mut **transaction)
            .await
            .map_err(PersistenceError::Query)?;
    }
    sqlx::query("delete from instagram_archive.captures where capture_id = $1")
        .bind(capture_id)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
    Ok(())
}
