//! The facts of own posts, one at a time, so that a pass can stop at its limit.

use sqlx::PgConnection;
use uuid::Uuid;

use super::{FactKind, PublishError, append_fact, append_snapshot, snapshot};

/// Publishes the newest own post of a connected account whose fact is due. Returns `false` when
/// none is.
///
/// A source that has a fact already gets an updated one, also when that fact is the one of a
/// capture. A post that breaks the contract is not tried again, so it does not hold back the others.
///
/// # Errors
///
/// [`PublishError::Persistence`] when a query fails.
pub(crate) async fn publish_next_own_post(
    transaction: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, PublishError> {
    let due: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "select own.own_post_id, \
                (select capture_id from instagram_archive.captures capture \
                 where capture.user_ref = own.user_ref and capture.shortcode = own.shortcode \
                   and capture.status = 'preserved') \
         from instagram_archive.own_posts own \
         join instagram_archive.accounts account using (account_id) \
         where own.account_id = $1 and own.fact_due and account.connection_status = 'connected' \
         order by own.published_at desc limit 1 for update of own skip locked",
    )
    .bind(account_id)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some((own_post_id, capture_id)) = due else {
        return Ok(false);
    };
    let appended = if let Some(capture_id) = capture_id {
        append_fact(transaction, FactKind::Updated, capture_id, None).await
    } else {
        let kind = if own_post_is_published(transaction, own_post_id).await? {
            FactKind::Updated
        } else {
            FactKind::Captured
        };
        match snapshot::of_own_post(transaction, own_post_id).await {
            Ok(snapshot) => {
                append_snapshot(transaction, kind, "own_post", own_post_id, snapshot, None).await
            }
            Err(error) => Err(error),
        }
    };
    match appended {
        Ok(_) => {}
        Err(PublishError::Persistence(error)) => return Err(error.into()),
        Err(error) => tracing::error!(%error, "an own post cannot be published"),
    }
    sqlx::query("update instagram_archive.own_posts set fact_due = false where own_post_id = $1")
        .bind(own_post_id)
        .execute(transaction)
        .await?;
    Ok(true)
}

/// Whether the own post has a fact of its own, from a time when it had no capture.
pub(crate) async fn own_post_is_published(
    connection: &mut PgConnection,
    own_post_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "select exists (select 1 from instagram_archive.outbox \
                        where aggregate_type = 'own_post' and aggregate_id = $1 \
                          and subject = 'evt.social.source.captured.v1')",
    )
    .bind(own_post_id)
    .fetch_one(connection)
    .await
}
