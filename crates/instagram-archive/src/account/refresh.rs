//! The refresh of a stored token, long before it ends.

use secrecy::SecretString;
use sqlx::postgres::PgRow;
use sqlx::{FromRow, Row as _};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::{AccountError, FIRST_REFRESH, NewTokenReason, record_change, require_new_token};
use crate::Database;
use crate::credentials::crypto::CredentialKeyring;
use crate::meta::{MetaClient, MetaError, RefreshedToken};
use crate::telemetry::{RefreshOutcome, record_token_refresh};

/// The wait after a refresh. A token lives 60 days, so 30 days are left for the daily tries.
const REFRESH_INTERVAL: Duration = Duration::days(30);

/// The wait after a try that failed.
const REFRESH_RETRY: Duration = Duration::days(1);

/// A token that is due.
struct DueToken {
    account_id: Uuid,
    credential_id: Uuid,
    access_token_envelope: Vec<u8>,
    expires_at: OffsetDateTime,
}

impl FromRow<'_, PgRow> for DueToken {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            account_id: row.try_get("account_id")?,
            credential_id: row.try_get("credential_id")?,
            access_token_envelope: row.try_get("access_token_envelope")?,
            expires_at: row.try_get("expires_at")?,
        })
    }
}

/// Refreshes every token that is due.
///
/// # Errors
///
/// Returns [`AccountError`] when the database fails. A refusal of Meta is not an error here.
pub async fn refresh_due_tokens(
    database: &Database,
    meta: &MetaClient,
    keyring: &CredentialKeyring,
    now: OffsetDateTime,
) -> Result<(), AccountError> {
    while let Some(due) = claim(database, now).await? {
        let outcome = refresh(database, meta, keyring, &due, now).await?;
        record_token_refresh(outcome);
    }
    Ok(())
}

/// Takes one due token and sets its next try first, so a crash in the call does not repeat it.
async fn claim(database: &Database, now: OffsetDateTime) -> Result<Option<DueToken>, sqlx::Error> {
    sqlx::query_as(
        "update instagram_archive.credentials set refresh_due_at = $2 \
         where account_id = ( \
             select due.account_id from instagram_archive.credentials due \
             join instagram_archive.accounts account using (account_id) \
             where account.connection_status = 'connected' and due.refresh_due_at <= $1 \
             order by due.refresh_due_at limit 1 for update of due skip locked) \
         returning account_id, credential_id, access_token_envelope, expires_at",
    )
    .bind(now)
    .bind(now + REFRESH_RETRY)
    .fetch_optional(database.pool())
    .await
}

async fn refresh(
    database: &Database,
    meta: &MetaClient,
    keyring: &CredentialKeyring,
    due: &DueToken,
    now: OffsetDateTime,
) -> Result<RefreshOutcome, AccountError> {
    if due.expires_at <= now {
        require_new_token(
            database,
            due.credential_id,
            NewTokenReason::TokenExpired,
            now,
        )
        .await?;
        return Ok(RefreshOutcome::Refused);
    }
    let token = match keyring.open(due.account_id, &due.access_token_envelope) {
        Ok(token) => token,
        Err(error) => {
            // The keys of this service are wrong, and not the token.
            tracing::error!(%error, "a stored token cannot be decrypted");
            return Ok(RefreshOutcome::Failed);
        }
    };
    let refreshed = match meta.refresh(&token).await {
        Ok(refreshed) => refreshed,
        Err(error) => return explain_failure(database, meta, due, &token, error, now).await,
    };
    let Some(credential_id) = store(database, keyring, due, &refreshed, now).await? else {
        // An operator has replaced the token in the meantime.
        return Ok(RefreshOutcome::Succeeded);
    };
    check_account(database, meta, credential_id, &refreshed.token, now).await?;
    Ok(RefreshOutcome::Succeeded)
}

/// Decides whether a refresh that failed means that the token is lost. Meta can also refuse the
/// refresh of a token that still works, and then the next days can bring a better answer.
async fn explain_failure(
    database: &Database,
    meta: &MetaClient,
    due: &DueToken,
    token: &SecretString,
    error: MetaError,
    now: OffsetDateTime,
) -> Result<RefreshOutcome, AccountError> {
    let refused = NewTokenReason::of(error).is_some();
    let lost = if refused {
        meta.profile(token).await.err().and_then(NewTokenReason::of)
    } else {
        None
    };
    if let Some(reason) = lost {
        require_new_token(database, due.credential_id, reason, now).await?;
        return Ok(RefreshOutcome::Refused);
    }
    tracing::warn!(%error, "a token was not refreshed; the next try is in one day");
    Ok(RefreshOutcome::Failed)
}

/// Replaces the token that was used, and returns the identity of the new one. `None` when the used
/// one is not the stored one any more.
async fn store(
    database: &Database,
    keyring: &CredentialKeyring,
    due: &DueToken,
    refreshed: &RefreshedToken,
    now: OffsetDateTime,
) -> Result<Option<Uuid>, AccountError> {
    let credential_id = Uuid::now_v7();
    // Half of a short life, but never earlier than Meta allows.
    let wait = (refreshed.lifetime / 2_i32)
        .min(REFRESH_INTERVAL)
        .max(FIRST_REFRESH);
    let mut transaction = database.pool().begin().await?;
    let stored = sqlx::query(
        "update instagram_archive.credentials \
         set credential_id = $2, access_token_envelope = $3, key_version = $4, expires_at = $5, \
             refresh_due_at = $6, stored_at = $7 \
         where credential_id = $1",
    )
    .bind(due.credential_id)
    .bind(credential_id)
    .bind(keyring.seal(due.account_id, &refreshed.token)?)
    .bind(i64::from(keyring.current_version()))
    .bind(now + refreshed.lifetime)
    .bind(now + wait)
    .bind(now)
    .execute(&mut *transaction)
    .await?;
    if stored.rows_affected() == 0 {
        return Ok(None);
    }
    record_change(&mut transaction, due.account_id, "refreshed", None, now).await?;
    transaction.commit().await?;
    Ok(Some(credential_id))
}

/// Reads the account again after a refresh, because its name and its type can change.
async fn check_account(
    database: &Database,
    meta: &MetaClient,
    credential_id: Uuid,
    token: &SecretString,
    now: OffsetDateTime,
) -> Result<(), AccountError> {
    let profile = match meta.profile(token).await {
        Ok(profile) => profile,
        Err(error) => {
            if let Some(reason) = NewTokenReason::of(error) {
                require_new_token(database, credential_id, reason, now).await?;
            } else {
                tracing::warn!(%error, "the account was not read after the refresh");
            }
            return Ok(());
        }
    };
    let Some(account_type) = profile.account_type else {
        require_new_token(
            database,
            credential_id,
            NewTokenReason::NotProfessional,
            now,
        )
        .await?;
        return Ok(());
    };
    sqlx::query(
        "update instagram_archive.accounts account \
         set username = $2, account_type = $3, updated_at = $4 \
         from instagram_archive.credentials credential \
         where credential.account_id = account.account_id and credential.credential_id = $1",
    )
    .bind(credential_id)
    .bind(&profile.username)
    .bind(account_type.as_str())
    .bind(now)
    .execute(database.pool())
    .await?;
    Ok(())
}
