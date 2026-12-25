//! The connection of a professional Instagram account: connect, replace the token, refresh it, and
//! disconnect.

mod reauthorization;
mod refresh;

use secrecy::SecretString;
use sqlx::PgConnection;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::Database;
use crate::credentials::crypto::{CredentialKeyring, CryptoError};
use crate::meta::{MetaClient, MetaError, ProfessionalType};
use crate::publishing::PublishError;

pub use reauthorization::{NewTokenReason, require_new_token};
pub use refresh::refresh_due_tokens;

/// The longest life of a token of the App Dashboard, and so of one with an unknown age.
const TOKEN_LIFETIME: Duration = Duration::days(60);

/// Meta refreshes a token only when it is at least this old. A token from an operator can be new.
const FIRST_REFRESH: Duration = Duration::hours(24);

/// The account as an operator sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReport {
    /// The identity of the account in this service.
    pub account_id: Uuid,
    /// The user name at Instagram.
    pub username: String,
    /// The kind of the account.
    pub account_type: String,
}

/// Why an operator command changed nothing.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AccountError {
    /// The user has an account already.
    #[error("this user has a connected account; use `reconnect` to replace its token")]
    AlreadyConnected,
    /// The user has no account.
    #[error("this user has no connected account; use `connect`")]
    NotConnected,
    /// The Instagram account belongs to another user.
    #[error("another user has connected this Instagram account")]
    ConnectedByAnother,
    /// The token belongs to another Instagram account.
    #[error("the token belongs to another Instagram account; use `disconnect` and `connect`")]
    AnotherAccount,
    /// The API cannot read the account.
    #[error("the account is not a professional account; make it a business or a creator account")]
    NotProfessional,
    /// Meta refused the token, or did not answer.
    #[error(transparent)]
    Meta(#[from] MetaError),
    /// The token could not be encrypted or read.
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    /// The notification could not be built.
    #[error(transparent)]
    Publish(#[from] PublishError),
    /// The database refused a statement.
    #[error("the account could not be stored")]
    Persistence(#[from] sqlx::Error),
}

/// Who a token belongs to, after the checks that every new token has to pass.
struct Verified {
    provider_account_id: String,
    username: String,
    account_type: ProfessionalType,
}

/// Connects the account of `token` for `user_ref`. Stores nothing when Meta does not confirm it.
///
/// # Errors
///
/// Returns [`AccountError`].
pub async fn connect(
    database: &Database,
    meta: &MetaClient,
    keyring: &CredentialKeyring,
    user_ref: Uuid,
    token: &SecretString,
    now: OffsetDateTime,
) -> Result<AccountReport, AccountError> {
    if active_account(database, user_ref).await?.is_some() {
        return Err(AccountError::AlreadyConnected);
    }
    let verified = verify(meta, token).await?;
    let mut transaction = database.pool().begin().await?;
    // The same account can come back after a disconnect. Its posts are still here, and one complete
    // walk brings them up to date.
    let account_id: Option<Uuid> = sqlx::query_scalar(
        "insert into instagram_archive.accounts \
         (account_id, user_ref, provider_account_id, username, account_type, connection_status, \
          connected_at, updated_at, sync_due_at) \
         values ($1, $2, $3, $4, $5, 'connected', $6, $6, $6) \
         on conflict on constraint accounts_user_provider_account_key do update \
         set username = excluded.username, account_type = excluded.account_type, \
             connection_status = 'connected', connected_at = excluded.connected_at, \
             updated_at = excluded.updated_at, sync_due_at = excluded.sync_due_at, \
             posts_complete_until = null \
         where accounts.connection_status = 'disconnected' \
         returning account_id",
    )
    .bind(Uuid::now_v7())
    .bind(user_ref)
    .bind(&verified.provider_account_id)
    .bind(&verified.username)
    .bind(verified.account_type.as_str())
    .bind(now)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(taken)?;
    let account_id = account_id.ok_or(AccountError::AlreadyConnected)?;
    store_operator_token(&mut transaction, keyring, account_id, token, now).await?;
    record_change(&mut transaction, account_id, "connected", None, now).await?;
    transaction.commit().await?;
    Ok(report(account_id, verified))
}

/// Replaces the token of the account of `user_ref`, whatever state the old one is in.
///
/// # Errors
///
/// Returns [`AccountError`].
pub async fn reconnect(
    database: &Database,
    meta: &MetaClient,
    keyring: &CredentialKeyring,
    user_ref: Uuid,
    token: &SecretString,
    now: OffsetDateTime,
) -> Result<AccountReport, AccountError> {
    let (account_id, provider_account_id) = active_account(database, user_ref)
        .await?
        .ok_or(AccountError::NotConnected)?;
    let verified = verify(meta, token).await?;
    if verified.provider_account_id != provider_account_id {
        return Err(AccountError::AnotherAccount);
    }
    let mut transaction = database.pool().begin().await?;
    let changed = sqlx::query(
        "update instagram_archive.accounts \
         set username = $2, account_type = $3, connection_status = 'connected', updated_at = $4, \
             sync_due_at = $4, posts_complete_until = null \
         where account_id = $1 and connection_status <> 'disconnected'",
    )
    .bind(account_id)
    .bind(&verified.username)
    .bind(verified.account_type.as_str())
    .bind(now)
    .execute(&mut *transaction)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(AccountError::NotConnected);
    }
    store_operator_token(&mut transaction, keyring, account_id, token, now).await?;
    record_change(&mut transaction, account_id, "replaced", None, now).await?;
    transaction.commit().await?;
    Ok(report(account_id, verified))
}

/// Deletes the token of the account of `user_ref`. Its posts stay.
///
/// # Errors
///
/// Returns [`AccountError`].
pub async fn disconnect(
    database: &Database,
    user_ref: Uuid,
    now: OffsetDateTime,
) -> Result<AccountReport, AccountError> {
    let mut transaction = database.pool().begin().await?;
    let disconnected: Option<(Uuid, String, String)> = sqlx::query_as(
        "update instagram_archive.accounts \
         set connection_status = 'disconnected', updated_at = $2 \
         where user_ref = $1 and connection_status <> 'disconnected' \
         returning account_id, username, account_type",
    )
    .bind(user_ref)
    .bind(now)
    .fetch_optional(&mut *transaction)
    .await?;
    let (account_id, username, account_type) = disconnected.ok_or(AccountError::NotConnected)?;
    sqlx::query("delete from instagram_archive.credentials where account_id = $1")
        .bind(account_id)
        .execute(&mut *transaction)
        .await?;
    record_change(&mut transaction, account_id, "disconnected", None, now).await?;
    transaction.commit().await?;
    Ok(AccountReport {
        account_id,
        username,
        account_type,
    })
}

/// Asks Meta whose token it is, and reads one post to prove the media permission. The API with
/// Instagram Login documents no request that lists the permissions of a token.
async fn verify(meta: &MetaClient, token: &SecretString) -> Result<Verified, AccountError> {
    let profile = meta.profile(token).await?;
    let account_type = profile.account_type.ok_or(AccountError::NotProfessional)?;
    meta.posts(token, &profile.provider_account_id, 1, None)
        .await?;
    Ok(Verified {
        provider_account_id: profile.provider_account_id,
        username: profile.username,
        account_type,
    })
}

/// The account that `user_ref` has not disconnected, with its identity at Meta.
async fn active_account(
    database: &Database,
    user_ref: Uuid,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    sqlx::query_as(
        "select account_id, provider_account_id from instagram_archive.accounts \
         where user_ref = $1 and connection_status <> 'disconnected'",
    )
    .bind(user_ref)
    .fetch_optional(database.pool())
    .await
}

/// Reads which of the two unique indexes refused the account.
fn taken(error: sqlx::Error) -> AccountError {
    let constraint = error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::constraint);
    match constraint {
        Some("accounts_one_active_per_user") => AccountError::AlreadyConnected,
        Some("accounts_one_active_per_provider_account") => AccountError::ConnectedByAnother,
        _ => AccountError::Persistence(error),
    }
}

/// Stores a token whose age nobody states. It ends after 60 days at the latest, and it can be too
/// young for a refresh for one more day.
async fn store_operator_token(
    transaction: &mut PgConnection,
    keyring: &CredentialKeyring,
    account_id: Uuid,
    token: &SecretString,
    now: OffsetDateTime,
) -> Result<(), AccountError> {
    sqlx::query(
        "insert into instagram_archive.credentials \
         (account_id, credential_id, access_token_envelope, key_version, expires_at, \
          refresh_due_at, stored_at) \
         values ($1, $2, $3, $4, $5, $6, $7) \
         on conflict (account_id) do update \
         set credential_id = excluded.credential_id, \
             access_token_envelope = excluded.access_token_envelope, \
             key_version = excluded.key_version, expires_at = excluded.expires_at, \
             refresh_due_at = excluded.refresh_due_at, stored_at = excluded.stored_at",
    )
    .bind(account_id)
    .bind(Uuid::now_v7())
    .bind(keyring.seal(account_id, token)?)
    .bind(i64::from(keyring.current_version()))
    .bind(now + TOKEN_LIFETIME)
    .bind(now + FIRST_REFRESH)
    .bind(now)
    .execute(transaction)
    .await?;
    Ok(())
}

/// Writes one row of the content-free history of the connection.
async fn record_change(
    transaction: &mut PgConnection,
    account_id: Uuid,
    change_kind: &'static str,
    reason: Option<&'static str>,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into instagram_archive.account_credential_audit \
         (audit_id, account_id, change_kind, reason, occurred_at) values ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(account_id)
    .bind(change_kind)
    .bind(reason)
    .bind(now)
    .execute(transaction)
    .await?;
    Ok(())
}

fn report(account_id: Uuid, verified: Verified) -> AccountReport {
    AccountReport {
        account_id,
        username: verified.username,
        account_type: verified.account_type.as_str().to_owned(),
    }
}
