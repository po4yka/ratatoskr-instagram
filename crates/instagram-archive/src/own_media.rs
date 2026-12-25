//! The posts of a connected account: read from Meta, stored, and published in small portions.
//!
//! A pass walks the pages from the newest post down to the ones that an earlier pass has read, and
//! then publishes a limited number of facts, the newest posts first. Knowledge analyses each fact
//! for money, so this limit is what keeps the first run of an old account affordable. A post that an
//! answer does not name is not a deleted post, so a pass never removes one.

use secrecy::SecretString;
use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgConnection, Row as _};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::Database;
use crate::account::{AccountError, NewTokenReason, require_new_token};
use crate::credentials::crypto::CredentialKeyring;
use crate::library;
use crate::meta::{MetaClient, PAGE_SIZE, StatedPost};
use crate::publishing::{publish_next_own_post, source_identity};
use crate::telemetry::{
    WalkOutcome, record_own_media_pass, record_published_own_posts, record_unreadable_own_posts,
    record_waiting_own_posts,
};

/// The most pages of one walk. Meta gives at most the 10,000 newest posts, which are 200 full pages,
/// and it can give a page that is not full. This only ends a walk that would never end.
const MAX_PAGES: u32 = 400;

/// How often a pass runs and how much it publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct OwnMediaConfig {
    /// Seconds between two passes of one account.
    pub cadence_seconds: u32,
    /// The most facts that one pass publishes.
    pub facts_per_pass: u32,
}

impl Default for OwnMediaConfig {
    fn default() -> Self {
        Self {
            cadence_seconds: 3_600,
            facts_per_pass: 20,
        }
    }
}

/// What the passes of all due accounts did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassSummary {
    /// Accounts whose pass began.
    pub accounts: u32,
    /// Posts that Meta stated and that were stored.
    pub stored: u32,
    /// Facts queued.
    pub published: u32,
}

/// An account whose pass is due, with its token.
struct DueAccount {
    account_id: Uuid,
    user_ref: Uuid,
    provider_account_id: String,
    posts_complete_until: Option<OffsetDateTime>,
    credential_id: Uuid,
    access_token_envelope: Vec<u8>,
}

impl FromRow<'_, PgRow> for DueAccount {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            account_id: row.try_get("account_id")?,
            user_ref: row.try_get("user_ref")?,
            provider_account_id: row.try_get("provider_account_id")?,
            posts_complete_until: row.try_get("posts_complete_until")?,
            credential_id: row.try_get("credential_id")?,
            access_token_envelope: row.try_get("access_token_envelope")?,
        })
    }
}

/// Runs one pass for every connected account that is due.
///
/// # Errors
///
/// Returns [`AccountError`] when the database fails. An answer of Meta is not an error here.
pub async fn run_due_passes(
    database: &Database,
    meta: &MetaClient,
    keyring: &CredentialKeyring,
    config: OwnMediaConfig,
    now: OffsetDateTime,
) -> Result<PassSummary, AccountError> {
    let mut summary = PassSummary::default();
    while let Some(account) = claim(database, config, now).await? {
        summary.accounts += 1;
        let outcome = match keyring.open(account.account_id, &account.access_token_envelope) {
            Ok(token) => walk(database, meta, &account, &token, now, &mut summary.stored).await?,
            Err(error) => {
                tracing::error!(%error, "a stored token cannot be decrypted");
                WalkOutcome::Interrupted
            }
        };
        record_own_media_pass(outcome);
        // The posts that are stored already can be published, whatever Meta answered now. An
        // account that waits for a new token publishes nothing.
        if outcome != WalkOutcome::Refused {
            let published = publish(database, account.account_id, config.facts_per_pass).await?;
            record_published_own_posts(published);
            summary.published += published;
        }
    }
    if summary.accounts > 0 {
        let waiting = sqlx::query_scalar(
            "select count(*) from instagram_archive.own_posts post \
             join instagram_archive.accounts account using (account_id) \
             where post.fact_due and account.connection_status = 'connected'",
        )
        .fetch_one(database.pool())
        .await?;
        record_waiting_own_posts(waiting);
        tracing::info!(
            accounts = summary.accounts,
            stored = summary.stored,
            published = summary.published,
            waiting,
            "the own posts were read"
        );
    }
    Ok(summary)
}

/// Takes one due account and sets its next pass first, so a pass that fails is not repeated at once.
async fn claim(
    database: &Database,
    config: OwnMediaConfig,
    now: OffsetDateTime,
) -> Result<Option<DueAccount>, sqlx::Error> {
    sqlx::query_as(
        "update instagram_archive.accounts account set sync_due_at = $2 \
         from instagram_archive.credentials credential \
         where credential.account_id = account.account_id and account.account_id = ( \
             select account_id from instagram_archive.accounts \
             where connection_status = 'connected' and sync_due_at <= $1 \
             order by sync_due_at limit 1 for update skip locked) \
         returning account.account_id, account.user_ref, account.provider_account_id, \
                   account.posts_complete_until, credential.credential_id, \
                   credential.access_token_envelope",
    )
    .bind(now)
    .bind(now + Duration::seconds(i64::from(config.cadence_seconds)))
    .fetch_optional(database.pool())
    .await
}

/// Reads and stores the pages, newest first, until the posts of the last complete walk.
async fn walk(
    database: &Database,
    meta: &MetaClient,
    account: &DueAccount,
    token: &SecretString,
    now: OffsetDateTime,
    stored: &mut u32,
) -> Result<WalkOutcome, AccountError> {
    // The cursor lives only here: Meta asks not to store one, because it becomes invalid.
    let mut cursor: Option<String> = None;
    let mut newest = account.posts_complete_until;
    for _ in 0..MAX_PAGES {
        let page = match meta
            .posts(
                token,
                &account.provider_account_id,
                PAGE_SIZE,
                cursor.as_deref(),
            )
            .await
        {
            Ok(page) => page,
            Err(error) => {
                if let Some(reason) = NewTokenReason::of(error) {
                    require_new_token(database, account.credential_id, reason, now).await?;
                    return Ok(WalkOutcome::Refused);
                }
                tracing::warn!(%error, "the own posts were not read; the next pass tries again");
                return Ok(WalkOutcome::Interrupted);
            }
        };
        if page.unreadable > 0 {
            record_unreadable_own_posts(page.unreadable);
            tracing::warn!(count = page.unreadable, "own posts cannot be read");
        }
        let Some(count) = store_page(database, account, &page.posts, now).await? else {
            // The account was disconnected, or an operator replaced the token.
            return Ok(WalkOutcome::Interrupted);
        };
        *stored += count;
        newest = newest.max(page.posts.iter().map(|post| post.published_at).max());
        // The last post decides, because a pinned old post can be the first one.
        let known = page
            .posts
            .last()
            .zip(account.posts_complete_until)
            .is_some_and(|(last, complete)| last.published_at <= complete);
        cursor = page.next;
        if known || cursor.is_none() {
            finish_walk(database, account, newest).await?;
            return Ok(WalkOutcome::Complete);
        }
    }
    tracing::warn!(pages = MAX_PAGES, "the walk over the own posts did not end");
    finish_walk(database, account, newest).await?;
    Ok(WalkOutcome::Complete)
}

async fn finish_walk(
    database: &Database,
    account: &DueAccount,
    newest: Option<OffsetDateTime>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "update instagram_archive.accounts account set posts_complete_until = $2 \
         from instagram_archive.credentials credential \
         where credential.account_id = account.account_id and credential.credential_id = $1",
    )
    .bind(account.credential_id)
    .bind(newest)
    .execute(database.pool())
    .await?;
    Ok(())
}

/// Stores one page in one transaction. `None` when the token is not the one of the account any more.
async fn store_page(
    database: &Database,
    account: &DueAccount,
    posts: &[StatedPost],
    now: OffsetDateTime,
) -> Result<Option<u32>, sqlx::Error> {
    let mut transaction = database.pool().begin().await?;
    let current: Option<Uuid> = sqlx::query_scalar(
        "select account.account_id from instagram_archive.accounts account \
         join instagram_archive.credentials credential using (account_id) \
         where credential.credential_id = $1 and account.connection_status = 'connected' \
         for share of account",
    )
    .bind(account.credential_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if current.is_none() {
        return Ok(None);
    }
    let mut stored = 0;
    for post in posts {
        if store_post(&mut transaction, account, post, now).await? {
            stored += 1;
        }
    }
    transaction.commit().await?;
    Ok(Some(stored))
}

/// Stores one post, unless its owner removed the source from Ratatoskr.
async fn store_post(
    transaction: &mut PgConnection,
    account: &DueAccount,
    post: &StatedPost,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    // Everything that needs both rows locks the capture first. A removal that runs now ends here
    // before the statement below looks for its guard.
    sqlx::query(
        "select 1 from instagram_archive.captures \
         where user_ref = $1 and shortcode = split_part($2, '/', 5) for share",
    )
    .bind(account.user_ref)
    .bind(&post.permalink)
    .execute(&mut *transaction)
    .await?;
    let own_post_id: Option<Uuid> = sqlx::query_scalar(
        "insert into instagram_archive.own_posts \
         (own_post_id, account_id, user_ref, provider_media_id, permalink, media_type, caption, \
          published_at, answer, observed_at) \
         select $1, $2, $3, $4, $5, $6, $7, $8, $9, $10 \
         where not exists (select 1 from instagram_archive.local_source_removals \
                           where user_ref = $3 and social_source_id = $11) \
         on conflict on constraint own_posts_user_shortcode_key do update \
         set account_id = excluded.account_id, provider_media_id = excluded.provider_media_id, \
             permalink = excluded.permalink, media_type = excluded.media_type, \
             caption = excluded.caption, published_at = excluded.published_at, \
             answer = excluded.answer, observed_at = excluded.observed_at, \
             fact_due = own_posts.fact_due \
                 or own_posts.caption is distinct from excluded.caption \
                 or own_posts.permalink <> excluded.permalink \
         returning own_post_id",
    )
    .bind(Uuid::now_v7())
    .bind(account.account_id)
    .bind(account.user_ref)
    .bind(&post.provider_media_id)
    .bind(&post.permalink)
    .bind(post.media_type)
    .bind(post.caption.as_deref())
    .bind(post.published_at)
    .bind(&post.answer)
    .bind(now)
    .bind(source_identity(account.user_ref, &post.permalink))
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(own_post_id) = own_post_id else {
        return Ok(false);
    };
    library::insert_own_post(
        transaction,
        account.user_ref,
        own_post_id,
        &post.permalink,
        post.published_at,
    )
    .await?;
    Ok(true)
}

/// Publishes at most `limit` due facts of the account, the newest posts first.
async fn publish(database: &Database, account_id: Uuid, limit: u32) -> Result<u32, AccountError> {
    let mut published = 0;
    while published < limit {
        let mut transaction = database.pool().begin().await?;
        if !publish_next_own_post(&mut transaction, account_id).await? {
            break;
        }
        transaction.commit().await?;
        published += 1;
    }
    Ok(published)
}

/// Locks the own post behind `capture_id` for the transaction, and returns its identity.
///
/// The caller holds the capture already. So the pass cannot publish the post between the decision
/// of the caller and its commit.
pub(crate) async fn lock_of_capture(
    transaction: &mut PgConnection,
    capture_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "select own.own_post_id from instagram_archive.own_posts own \
         join instagram_archive.captures capture \
           on capture.user_ref = own.user_ref and capture.shortcode = own.shortcode \
         where capture.capture_id = $1 for update of own",
    )
    .bind(capture_id)
    .fetch_optional(transaction)
    .await
}

/// Deletes what Meta stated about the source of `capture_id`, and the facts that hold it. The row of
/// the source in the library is already gone. A removal fact stays.
pub(crate) async fn erase_of_capture(
    transaction: &mut PgConnection,
    capture_id: Uuid,
) -> Result<(), sqlx::Error> {
    let Some(own_post_id) = lock_of_capture(transaction, capture_id).await? else {
        return Ok(());
    };
    for statement in [
        "delete from instagram_archive.outbox \
         where aggregate_type = 'own_post' and aggregate_id = $1 \
           and not (subject = 'evt.social.source.removed.v1' and acknowledged_at is null)",
        "delete from instagram_archive.own_posts where own_post_id = $1",
    ] {
        sqlx::query(statement)
            .bind(own_post_id)
            .execute(&mut *transaction)
            .await?;
    }
    Ok(())
}
