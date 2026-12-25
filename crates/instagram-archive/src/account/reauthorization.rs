//! What happens when only a new token can help.

use ratatoskr_identifiers::{EntityRef, Extensions, NotificationId, SafeMessage, TenantRef};
use ratatoskr_notification_contracts::{
    NOTIFICATION_CLASS_REGISTRY_VERSION, NotificationClass, NotificationRaised,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{AccountError, record_change};
use crate::Database;
use crate::meta::MetaError;
use crate::publishing::{PublishError, append_notification};

/// Why an account needs a new token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewTokenReason {
    /// Meta refused the token.
    TokenRefused,
    /// The token does not have the media permission any more.
    PermissionMissing,
    /// The account is not a professional account any more.
    NotProfessional,
    /// The token was not refreshed before its end.
    TokenExpired,
}

impl NewTokenReason {
    /// The reason that an answer of Meta gives, or `None` when the token can still be good.
    #[must_use]
    pub const fn of(error: MetaError) -> Option<Self> {
        match error {
            MetaError::TokenRefused => Some(Self::TokenRefused),
            MetaError::PermissionMissing => Some(Self::PermissionMissing),
            MetaError::RateLimited | MetaError::Unavailable | MetaError::Unexpected => None,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::TokenRefused => "token_refused",
            Self::PermissionMissing => "permission_missing",
            Self::NotProfessional => "not_professional",
            Self::TokenExpired => "token_expired",
        }
    }

    const fn sentence(self) -> &'static str {
        match self {
            Self::TokenRefused => "Instagram no longer accepts the token",
            Self::PermissionMissing => "The token has lost the permission to read the posts",
            Self::NotProfessional => "The account is not a professional account any more",
            Self::TokenExpired => "The token has expired",
        }
    }
}

/// Marks the account of `credential_id` as one that needs a new token, and tells the owner. Returns
/// whether it did.
///
/// Both are one transaction. An account that is marked already says nothing again, and a token that
/// was replaced after its use changes nothing.
///
/// # Errors
///
/// Returns [`AccountError`].
pub async fn require_new_token(
    database: &Database,
    credential_id: Uuid,
    reason: NewTokenReason,
    now: OffsetDateTime,
) -> Result<bool, AccountError> {
    let mut transaction = database.pool().begin().await?;
    let marked: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "update instagram_archive.accounts account \
         set connection_status = 'reauthorization_required', updated_at = $2 \
         from instagram_archive.credentials credential \
         where credential.account_id = account.account_id and credential.credential_id = $1 \
           and account.connection_status = 'connected' \
         returning account.account_id, account.user_ref, account.username",
    )
    .bind(credential_id)
    .bind(now)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some((account_id, owner, username)) = marked else {
        return Ok(false);
    };
    record_change(
        &mut transaction,
        account_id,
        "reauthorization_required",
        Some(reason.as_str()),
        now,
    )
    .await?;
    let notification = notification(owner, account_id, &username, reason)?;
    append_notification(&mut transaction, owner, account_id, &notification).await?;
    transaction.commit().await?;
    tracing::warn!(
        reason = reason.as_str(),
        "the account needs a new token; the owner is told"
    );
    Ok(true)
}

fn notification(
    owner: Uuid,
    account_id: Uuid,
    username: &str,
    reason: NewTokenReason,
) -> Result<NotificationRaised, PublishError> {
    let refused = |what: &str| PublishError::ContractViolation(account_id, what.to_owned());
    let advice = if reason == NewTokenReason::NotProfessional {
        "Make it a business or a creator account, create a new token"
    } else {
        "Create a new token in the App Dashboard of Meta"
    };
    let message = format!(
        "{}, so the own posts of {username} are not read. {advice} and run \
         `ratatoskr-instagram-archive reconnect {owner}` on the server.",
        reason.sentence()
    );
    Ok(NotificationRaised {
        notification_id: NotificationId(Uuid::now_v7()),
        class_registry_version: NOTIFICATION_CLASS_REGISTRY_VERSION,
        class: NotificationClass::OperationFailed,
        recipient: TenantRef::parse(&format!("user:{owner}")).map_err(|_| refused("the owner"))?,
        title: SafeMessage::parse("Instagram needs a new token")
            .map_err(|_| refused("the title"))?,
        message: Some(SafeMessage::parse(&message).map_err(|_| refused("the message"))?),
        operation_ref: None::<EntityRef>,
        analysis_ref: None,
        priority_hint: None,
        quiet_hours: None,
        extensions: Extensions::default(),
    })
}
