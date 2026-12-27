//! What the exports of one owner say about a post, and the portions in which that goes out.
//!
//! An import can find thousands of saved posts, and Knowledge pays for the analysis of each one.
//! So an import only marks what is due, and a portion for each owner goes out every hour.

use sqlx::{PgConnection, PgPool};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::{ImportError, ReceiptError, decode_blob_ref};
use crate::PersistenceError;
use crate::publishing::{FactKind, ObservedPost, export_source_identity};

/// The time in which one owner gets at most one portion.
const WINDOW: Duration = Duration::hours(1);

/// Records what one export says about a post. The newest observation wins, but an export without a
/// text does not erase the text of another one.
pub(super) async fn observe(
    transaction: &mut PgConnection,
    run_id: Uuid,
    post: ObservedPost,
) -> Result<(), ImportError> {
    let source_id = export_source_identity(post.owner, &post.provider_id);
    let known: Option<(Option<String>, OffsetDateTime)> = sqlx::query_as(
        "select body, observed_at from instagram_archive.export_posts
         where source_id = $1 for update",
    )
    .bind(source_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(query)?;
    let (known_text, newer) = match known {
        Some((text, at)) => (text, post.observed_at >= at),
        None => (None, true),
    };
    let post = ObservedPost {
        text: if newer {
            post.text.or(known_text)
        } else {
            known_text.or(post.text)
        },
        ..post
    };
    sqlx::query(
        "insert into instagram_archive.export_posts as e
         (source_id, user_ref, media_id, provider_id, import_run_id, observed_at, body,
          content_digest)
         values ($1, $2, $3, $4, $5, $6, $7, $8)
         on conflict (source_id) do update set
             media_id = excluded.media_id,
             import_run_id = case when $9 then excluded.import_run_id else e.import_run_id end,
             observed_at = greatest(e.observed_at, excluded.observed_at),
             body = excluded.body,
             content_digest = excluded.content_digest",
    )
    .bind(source_id)
    .bind(post.owner)
    .bind(post.media_id)
    .bind(&post.provider_id)
    .bind(run_id)
    .bind(post.observed_at)
    .bind(&post.text)
    .bind(post.digest()?)
    .bind(newer)
    .execute(transaction)
    .await
    .map_err(query)?;
    Ok(())
}

/// Queues the next portion of every owner. A failure of one owner does not stop the others.
pub(super) async fn publish_due(
    pool: &PgPool,
    per_hour: u32,
    now: OffsetDateTime,
) -> Result<u64, ImportError> {
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "select distinct user_ref from instagram_archive.export_posts
         where published_digest is distinct from content_digest order by user_ref",
    )
    .fetch_all(pool)
    .await
    .map_err(query)?;
    let mut queued = 0;
    let mut failure = None;
    for owner in owners {
        match publish_owner(pool, owner, per_hour, now).await {
            Ok(count) => queued += count,
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    failure.map_or(Ok(queued), Err)
}

/// Queues the present snapshot of one post again, and returns whether it did. A post that no portion
/// took yet goes out with its portion. The digest that decides what is due stays as it is.
///
/// The caller checked the owner of `source_id`.
pub(crate) async fn state_export_post(
    transaction: &mut PgConnection,
    source_id: Uuid,
) -> Result<bool, ImportError> {
    let row: Option<StatedRow> = sqlx::query_as(
        "select e.user_ref, e.media_id, e.provider_id, p.canonical_url, e.body, e.observed_at,
                s.archive_blob_ref
         from instagram_archive.export_posts e
         join instagram_archive.library_posts p on p.source_id = e.source_id
         join instagram_archive.import_runs r on r.run_id = e.import_run_id
         join instagram_archive.export_snapshots s on s.snapshot_id = r.snapshot_id
         where e.source_id = $1 and e.published_digest is not null
         for update of e",
    )
    .bind(source_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(query)?;
    let Some((owner, media_id, provider_id, permalink, text, observed_at, archive)) = row else {
        return Ok(false);
    };
    let post = ObservedPost {
        owner,
        media_id,
        provider_id,
        permalink,
        text,
        archive: decode_blob_ref(&archive)?,
        observed_at,
    };
    post.append_fact(transaction, FactKind::Updated).await?;
    Ok(true)
}

type StatedRow = (
    Uuid,
    Uuid,
    String,
    String,
    Option<String>,
    OffsetDateTime,
    String,
);

type DueRow = (
    Uuid,
    Uuid,
    String,
    String,
    Option<String>,
    OffsetDateTime,
    String,
    bool,
);

async fn publish_owner(
    pool: &PgPool,
    owner: Uuid,
    per_hour: u32,
    now: OffsetDateTime,
) -> Result<u64, ImportError> {
    let mut transaction = pool.begin().await.map_err(query)?;
    // Two passes at once would each see the whole portion as free.
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('export_posts:' || $1::text, 0))")
        .bind(owner)
        .execute(&mut *transaction)
        .await
        .map_err(query)?;
    let due: Vec<DueRow> = sqlx::query_as(
        "select e.source_id, e.media_id, e.provider_id, p.canonical_url, e.body, e.observed_at,
                s.archive_blob_ref, e.published_digest is null
         from instagram_archive.export_posts e
         join instagram_archive.library_posts p on p.source_id = e.source_id
         join instagram_archive.import_runs r on r.run_id = e.import_run_id
         join instagram_archive.export_snapshots s on s.snapshot_id = r.snapshot_id
         where e.user_ref = $1 and e.published_digest is distinct from e.content_digest
         order by p.collected_at desc, p.source_id desc
         limit greatest(0, $2 - (select count(*) from instagram_archive.export_posts
                                 where user_ref = $1 and published_at > $3))
         for update of e",
    )
    .bind(owner)
    .bind(i64::from(per_hour))
    .bind(now - WINDOW)
    .fetch_all(&mut *transaction)
    .await
    .map_err(query)?;
    let mut queued = 0;
    for (source_id, media_id, provider_id, permalink, text, observed_at, archive, first) in due {
        let post = ObservedPost {
            owner,
            media_id,
            provider_id,
            permalink,
            text,
            archive: decode_blob_ref(&archive)?,
            observed_at,
        };
        let kind = if first {
            FactKind::Captured
        } else {
            FactKind::Updated
        };
        post.append_fact(&mut transaction, kind).await?;
        sqlx::query(
            "update instagram_archive.export_posts
             set published_digest = content_digest, published_at = $2 where source_id = $1",
        )
        .bind(source_id)
        .bind(now)
        .execute(&mut *transaction)
        .await
        .map_err(query)?;
        queued += 1;
    }
    transaction.commit().await.map_err(query)?;
    Ok(queued)
}

/// How many posts wait for a portion, of all owners.
pub(super) async fn waiting(pool: &PgPool) -> Result<i64, ImportError> {
    sqlx::query_scalar(
        "select count(*) from instagram_archive.export_posts
         where published_digest is distinct from content_digest",
    )
    .fetch_one(pool)
    .await
    .map_err(query)
}

fn query(error: sqlx::Error) -> ImportError {
    ReceiptError::from(PersistenceError::Query(error)).into()
}
