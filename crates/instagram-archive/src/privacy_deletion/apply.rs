//! Atomic SQL erasure and shared-holding decisions.

use super::{
    DeletionRequest, DeletionTarget, PersistenceError, PrivacyDeletionError, Uuid,
    append_removal_fact, append_source_removal_fact, instant_from_time, own_media_source_identity,
    source_identity,
};

pub(super) async fn apply_target_rows(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    request: DeletionRequest,
) -> Result<(), PrivacyDeletionError> {
    let DeletionTarget::Capture(capture_id) = request.target else {
        return apply_connection_rows(transaction, request).await;
    };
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
    sqlx::query(
        "delete from instagram_archive.outbox \
         where aggregate_type = 'capture' and aggregate_id = $1 \
           and not (subject = 'evt.social.source.removed.v1' and acknowledged_at is null)",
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
        "delete from instagram_archive.capture_texts where capture_id = $1",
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

#[expect(
    clippy::too_many_lines,
    reason = "the transaction keeps the complete inventory and shared-holding decisions together"
)]
async fn apply_connection_rows(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    request: DeletionRequest,
) -> Result<(), PrivacyDeletionError> {
    let DeletionTarget::Connection(account_id) = request.target else {
        return Ok(());
    };
    let raw_ids: Vec<Uuid> = sqlx::query_scalar(
        "select distinct raw_record_id from (\
           select raw_record_id from instagram_archive.account_permission_observations \
            where account_id = $1 \
           union all \
           select raw_record_id from instagram_archive.profiles \
            where account_id = $1 and raw_record_id is not null \
           union all \
           select item.raw_record_id from instagram_archive.own_media_sync_items item \
            join instagram_archive.own_media_sync_runs run on run.run_id = item.run_id \
            where run.account_id = $1\
         ) raw_ids order by raw_record_id",
    )
    .bind(account_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;

    let media_rows: Vec<(Uuid, Option<String>, String)> = sqlx::query_as(
        "select media_id, provider_media_id, permalink from instagram_archive.media \
         where account_id = $1 order by media_id",
    )
    .bind(account_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    for (media_id, provider_media_id, permalink) in media_rows {
        let source_id = provider_media_id.as_deref().map_or_else(
            || source_identity(request.user_ref, &permalink),
            |provider_id| own_media_source_identity(request.user_ref, provider_id),
        );
        let removed_at = time::OffsetDateTime::now_utc();
        append_source_removal_fact(
            transaction,
            request.user_ref,
            source_id,
            "media",
            media_id,
            ratatoskr_social_contracts::RemovalReason::UserRequested,
            instant_from_time(removed_at, media_id)?,
        )
        .await?;
        sqlx::query(
            "delete from instagram_archive.outbox \
             where aggregate_type = 'media' and aggregate_id = $1 \
               and not (subject = 'evt.social.source.removed.v1' and acknowledged_at is null)",
        )
        .bind(media_id)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
        sqlx::query(
            "insert into instagram_archive.local_source_removals \
             (user_ref, social_source_id, media_id, operation_id, reason, removed_at) \
             values ($1, $2, $3, $4, 'user_requested', $5) \
             on conflict (user_ref, social_source_id) do nothing",
        )
        .bind(request.user_ref)
        .bind(source_id)
        .bind(media_id)
        .bind(request.operation_id)
        .bind(removed_at)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
        erase_connection_media(transaction, media_id).await?;
    }

    for statement in [
        "delete from instagram_archive.own_media_authority where account_id = $1",
        "delete from instagram_archive.own_media_sync_state where account_id = $1",
    ] {
        sqlx::query(statement)
            .bind(account_id)
            .execute(&mut **transaction)
            .await
            .map_err(PersistenceError::Query)?;
    }
    sqlx::query(
        "delete from instagram_archive.own_media_sync_items where run_id in \
         (select run_id from instagram_archive.own_media_sync_runs where account_id = $1)",
    )
    .bind(account_id)
    .execute(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    for statement in [
        "delete from instagram_archive.own_media_sync_runs where account_id = $1",
        "delete from instagram_archive.account_capabilities where account_id = $1",
        "delete from instagram_archive.account_permission_observations where account_id = $1",
        "delete from instagram_archive.profiles where account_id = $1",
        "delete from instagram_archive.provider_api_usage where account_id = $1",
        "delete from instagram_archive.oauth_flows where account_id = $1",
        "delete from instagram_archive.credentials where account_id = $1",
        "delete from instagram_archive.account_credential_audit where account_id = $1",
    ] {
        sqlx::query(statement)
            .bind(account_id)
            .execute(&mut **transaction)
            .await
            .map_err(PersistenceError::Query)?;
    }

    for raw_id in raw_ids {
        erase_unreferenced_raw(transaction, raw_id).await?;
    }
    sqlx::query("delete from instagram_archive.accounts where account_id = $1")
        .bind(account_id)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
    Ok(())
}

async fn erase_connection_media(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    media_id: Uuid,
) -> Result<(), PrivacyDeletionError> {
    let raw_ids: Vec<Uuid> = sqlx::query_scalar(
        "select distinct raw_record_id from instagram_archive.media_revisions \
         where media_id = $1 order by raw_record_id",
    )
    .bind(media_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    for statement in [
        "delete from instagram_archive.media_relations where parent_media_id = $1 or child_media_id = $1",
        "delete from instagram_archive.own_media_authority where account_id = (select account_id from instagram_archive.media where media_id = $1)",
        "update instagram_archive.media set current_revision_id = null where media_id = $1",
        "delete from instagram_archive.media_revisions where media_id = $1",
        "delete from instagram_archive.media where media_id = $1",
    ] {
        sqlx::query(statement)
            .bind(media_id)
            .execute(&mut **transaction)
            .await
            .map_err(PersistenceError::Query)?;
    }
    for raw_id in raw_ids {
        erase_unreferenced_raw(transaction, raw_id).await?;
    }
    Ok(())
}

/// Deletes one raw record, unless a revision that stays still names it.
async fn erase_unreferenced_raw(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    raw_record_id: Uuid,
) -> Result<(), PrivacyDeletionError> {
    sqlx::query(
        "delete from instagram_archive.raw_records r where raw_record_id = $1 \
           and not exists (select 1 from instagram_archive.media_revisions revision \
                           where revision.raw_record_id = r.raw_record_id)",
    )
    .bind(raw_record_id)
    .execute(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    Ok(())
}
