//! Atomic SQL erasure and shared-holding decisions.

use super::{DeletionRequest, DeletionTarget, PersistenceError, PrivacyDeletionError, Uuid};
use crate::publishing::{
    FactKind, append_fact, append_removal_fact, append_source_removal_fact, has_text,
    instant_from_time, source_identity,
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
    crate::own_media::erase_of_capture(transaction, capture_id)
        .await
        .map_err(PersistenceError::Query)?;
    sqlx::query("delete from instagram_archive.captures where capture_id = $1")
        .bind(capture_id)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
    Ok(())
}

/// An own post of the connection, and the capture that also preserves its source.
type OwnPost = (Uuid, String, Option<Uuid>);

/// Erases the connection and everything that Meta stated about it. A source that the owner also
/// captured stays, with what the capture proves.
async fn apply_connection_rows(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    request: DeletionRequest,
) -> Result<(), PrivacyDeletionError> {
    let DeletionTarget::Connection(account_id) = request.target else {
        return Ok(());
    };
    // The captures come first, in the order that every other writer of both rows keeps.
    sqlx::query(
        "select 1 from instagram_archive.captures capture \
         join instagram_archive.own_posts own \
           on own.user_ref = capture.user_ref and own.shortcode = capture.shortcode \
         where own.account_id = $1 order by capture.capture_id for update of capture",
    )
    .bind(account_id)
    .execute(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    let own_posts: Vec<OwnPost> = sqlx::query_as(
        "select own.own_post_id, own.permalink, \
                (select capture_id from instagram_archive.captures capture \
                 where capture.user_ref = own.user_ref and capture.shortcode = own.shortcode \
                   and capture.status = 'preserved') \
         from instagram_archive.own_posts own \
         where own.account_id = $1 order by own.own_post_id for update of own",
    )
    .bind(account_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(PersistenceError::Query)?;
    for own_post in own_posts {
        erase_own_post(transaction, request.user_ref, own_post).await?;
    }
    for statement in [
        "delete from instagram_archive.outbox \
         where aggregate_type = 'account' and aggregate_id = $1",
        "delete from instagram_archive.profiles where account_id = $1",
        "delete from instagram_archive.credentials where account_id = $1",
        "delete from instagram_archive.account_credential_audit where account_id = $1",
        "delete from instagram_archive.accounts where account_id = $1",
    ] {
        execute(transaction, statement, account_id).await?;
    }
    Ok(())
}

/// Erases one own post. Without a capture its source is gone, so Knowledge gets a removal. With one,
/// Knowledge gets the text of the capture again, when the capture has a text.
///
/// No row guards the source against a new connection: the owner deleted the connection and not the
/// post.
async fn erase_own_post(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    owner: Uuid,
    (own_post_id, permalink, capture_id): OwnPost,
) -> Result<(), PrivacyDeletionError> {
    if capture_id.is_none() {
        append_source_removal_fact(
            transaction,
            owner,
            source_identity(owner, &permalink),
            "own_post",
            own_post_id,
            ratatoskr_social_contracts::RemovalReason::UserRequested,
            instant_from_time(time::OffsetDateTime::now_utc(), own_post_id)?,
        )
        .await?;
    }
    for statement in [
        "delete from instagram_archive.library_posts \
         where own_post_id = $1 and capture_id is null",
        "update instagram_archive.library_posts set own_post_id = null where own_post_id = $1",
        "delete from instagram_archive.outbox \
         where aggregate_type = 'own_post' and aggregate_id = $1 \
           and not (subject = 'evt.social.source.removed.v1' and acknowledged_at is null)",
        "delete from instagram_archive.own_posts where own_post_id = $1",
    ] {
        execute(transaction, statement, own_post_id).await?;
    }
    let Some(capture_id) = capture_id else {
        return Ok(());
    };
    execute(
        transaction,
        "delete from instagram_archive.outbox \
         where aggregate_type = 'capture' and aggregate_id = $1 \
           and payload #>> '{payload,source,acquisition}' = 'official_api'",
        capture_id,
    )
    .await?;
    if has_text(transaction, capture_id)
        .await
        .map_err(PersistenceError::Query)?
    {
        append_fact(transaction, FactKind::Updated, capture_id, None).await?;
    }
    Ok(())
}

async fn execute(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement: &'static str,
    id: Uuid,
) -> Result<(), PrivacyDeletionError> {
    sqlx::query(statement)
        .bind(id)
        .execute(&mut **transaction)
        .await
        .map_err(PersistenceError::Query)?;
    Ok(())
}
