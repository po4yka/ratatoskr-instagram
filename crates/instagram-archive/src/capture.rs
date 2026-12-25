//! Explicit capture intake persistence.
//!
//! Capture identity is the owner and the shortcode of the permalink, enforced by a
//! database uniqueness constraint, so duplicate deliveries of one share
//! converge on the original record. A capture is preserved when it is stored: the
//! service asks the provider nothing about it.

use ratatoskr_identifiers::OperationId;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::capture_text::{self, StatedText};
use crate::database::Database;
use crate::library;
use crate::own_media;
use crate::permalink::{self, PermalinkError};
use crate::publishing::{
    FactKind, PublishError, append_fact, has_text, own_post_is_published, source_identity,
};

/// Which Ratatoskr client delivered the capture.
///
/// The inventory mirrors `captures_client_source_check`. A variant may exist
/// here while having no wire acquisition method in the contract grammar yet;
/// such deliveries are refused until a reviewed change extends that grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientSource {
    /// The iOS Share Extension.
    IosShareExtension,
    /// The Android Share Target.
    AndroidShareTarget,
    /// The browser extension.
    BrowserExtension,
    /// Platform, for a link that the user sent. The command does not name the channel.
    SentLink,
    /// Telegram forwarding — no contract acquisition method exists for it yet.
    Telegram,
}

impl ClientSource {
    /// Every client source, exactly the declared inventory.
    pub const ALL: [ClientSource; 5] = [
        ClientSource::IosShareExtension,
        ClientSource::AndroidShareTarget,
        ClientSource::BrowserExtension,
        ClientSource::SentLink,
        ClientSource::Telegram,
    ];

    /// Parses the wire value delivered by the platform grammar.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "ios_share_extension" => Some(Self::IosShareExtension),
            "android_share_target" => Some(Self::AndroidShareTarget),
            "browser_extension" => Some(Self::BrowserExtension),
            "sent_link" => Some(Self::SentLink),
            "telegram" => Some(Self::Telegram),
            _ => None,
        }
    }

    /// The `snake_case` wire value stored in `captures.client_source`.
    #[must_use]
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::IosShareExtension => "ios_share_extension",
            Self::AndroidShareTarget => "android_share_target",
            Self::BrowserExtension => "browser_extension",
            Self::SentLink => "sent_link",
            Self::Telegram => "telegram",
        }
    }

    /// The wire acquisition method this client source implies, or `None` when
    /// the contract grammar has no honest value for it yet.
    #[must_use]
    pub const fn acquisition_wire_method(self) -> Option<&'static str> {
        match self {
            Self::IosShareExtension | Self::AndroidShareTarget => Some("share_extension"),
            Self::BrowserExtension => Some("browser_extension"),
            Self::SentLink => Some("sent_link"),
            Self::Telegram => None,
        }
    }
}

/// The lifecycle status of a capture, mirroring `captures_status_check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptureStatus {
    /// The archive holds the capture.
    Preserved,
    /// The user or retention policy removed the local preserved source.
    Tombstoned,
}

impl CaptureStatus {
    /// Parses the wire value stored in `captures.status`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "preserved" => Some(Self::Preserved),
            "tombstoned" => Some(Self::Tombstoned),
            _ => None,
        }
    }

    /// The `snake_case` wire value stored in `captures.status`.
    #[must_use]
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Preserved => "preserved",
            Self::Tombstoned => "tombstoned",
        }
    }
}

/// One explicit capture submission before persistence.
#[derive(Debug, Clone)]
pub struct CaptureRequest {
    /// The Ratatoskr user acting; minted by the platform, never guessed here.
    pub user_ref: Uuid,
    /// The URL exactly as the client delivered it.
    pub url: String,
    /// When the user performed the save, per the submitting client.
    pub captured_at: OffsetDateTime,
    /// When Platform issued the request. It orders the request against a removal, because
    /// `captured_at` can be the clock of a browser.
    pub issued_at: OffsetDateTime,
    /// Which Ratatoskr client delivered the capture.
    pub client_source: ClientSource,
    /// The text of the open post. Only a [`ClientSource::BrowserExtension`] can state one; the text
    /// of any other source is not stored.
    pub text: Option<StatedText>,
    /// Optional private user note.
    pub note: Option<String>,
    /// The platform operation key, stored for correlation only.
    pub client_idempotency_key: Option<String>,
}

/// One persisted explicit capture with its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRecord {
    /// The locally minted identity of the capture.
    pub capture_id: Uuid,
    /// The canonical permalink the submission resolved to.
    pub canonical_url: String,
    /// The wire acquisition method implied by the client source.
    pub acquisition_method: String,
    /// Always `explicit_user_capture`: what an explicit capture proves.
    pub saved_authority: String,
    /// The wire value of the delivering client source.
    pub client_source: String,
    /// The current lifecycle status.
    pub status: CaptureStatus,
    /// The private user note, if any was supplied.
    pub note: Option<String>,
    /// When the user performed the save.
    pub captured_at: OffsetDateTime,
}

/// The outcome of one intake submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureSubmission {
    /// The owner had no capture of the post; one was created.
    Created(CaptureRecord),
    /// An earlier capture already held the identity; it is reused untouched.
    Reused(CaptureRecord),
}

impl CaptureSubmission {
    /// The capture record either way.
    #[must_use]
    pub const fn record(&self) -> &CaptureRecord {
        match self {
            Self::Created(record) | Self::Reused(record) => record,
        }
    }

    /// Whether this submission reused an existing capture instead of creating.
    #[must_use]
    pub const fn is_reuse(&self) -> bool {
        matches!(self, Self::Reused(_))
    }
}

/// Why intake or fallback refused to act.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureError {
    /// The submitted URL is not a supported Instagram permalink.
    #[error("the submitted URL is not a supported Instagram permalink")]
    InvalidUrl(#[source] PermalinkError),
    /// The client source has no supported acquisition method in the contract
    /// grammar yet.
    #[error("the client source has no supported acquisition method yet")]
    UnsupportedClientSource,
    /// The owner removed the post after this request was issued.
    #[error("the post was removed after the capture was requested")]
    RemovedSince,
    /// No capture exists under the given id.
    #[error("no capture exists under this id")]
    UnknownCapture,
    /// The fact of the capture could not be built or queued.
    #[error("the fact of the capture could not be published")]
    Publish(#[from] PublishError),
    /// An archive-owned query failed.
    #[error("an instagram_archive database query failed")]
    Persistence(#[source] sqlx::Error),
}

/// The authority every explicit capture carries, as the stored wire value.
const EXPLICIT_AUTHORITY: &str = "explicit_user_capture";

impl Database {
    /// Submits one explicit capture.
    ///
    /// The URL is canonicalized first; the client source must map onto a
    /// contract acquisition method. Persistence runs in one transaction:
    /// the insert takes the uniqueness constraint on
    /// `(user_ref, shortcode)`, and a lost race reads the winner back.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError`] when the URL is not a permalink, the client
    /// source has no acquisition method, or a query fails.
    pub async fn submit_capture(
        &self,
        request: &CaptureRequest,
    ) -> Result<CaptureSubmission, CaptureError> {
        let mut transaction = self
            .pool()
            .begin()
            .await
            .map_err(CaptureError::Persistence)?;
        let submission = submit_capture_in_transaction(&mut transaction, request).await?;
        publish_capture(&mut transaction, &submission, None).await?;
        transaction
            .commit()
            .await
            .map_err(CaptureError::Persistence)?;
        Ok(submission)
    }
}

/// Applies explicit capture persistence within a caller-owned transaction.
///
/// The caller owns commit or rollback, which lets a broker inbox claim and its
/// capture mutation become one atomic at-least-once delivery.
pub(crate) async fn submit_capture_in_transaction(
    transaction: &mut sqlx::PgConnection,
    request: &CaptureRequest,
) -> Result<CaptureSubmission, CaptureError> {
    let permalink = permalink::canonicalize(&request.url).map_err(CaptureError::InvalidUrl)?;
    let Some(acquisition_method) = request.client_source.acquisition_wire_method() else {
        return Err(CaptureError::UnsupportedClientSource);
    };
    if removed_since(transaction, request, &permalink.url)
        .await
        .map_err(CaptureError::Persistence)?
    {
        return Err(CaptureError::RemovedSince);
    }
    let inserted = sqlx::query(
        "insert into instagram_archive.captures \
             (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
              client_source, status, note, client_idempotency_key, captured_at) \
             values ($1, $2, $3, $4, $5, $6, 'preserved', $7, $8, $9) \
             on conflict on constraint captures_user_shortcode_key do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(request.user_ref)
    .bind(&permalink.url)
    .bind(acquisition_method)
    .bind(EXPLICIT_AUTHORITY)
    .bind(request.client_source.wire_value())
    .bind(request.note.as_deref())
    .bind(request.client_idempotency_key.as_deref())
    .bind(request.captured_at)
    .execute(&mut *transaction)
    .await
    .map_err(CaptureError::Persistence)?;
    let created = inserted.rows_affected() == 1
        || revive_removed(
            transaction,
            request,
            &permalink.shortcode,
            acquisition_method,
        )
        .await
        .map_err(CaptureError::Persistence)?;

    // One read path serves both branches: on a won race the winner is the
    // row just inserted; on a lost race it is the earlier record.
    let record = read_capture(transaction, request.user_ref, &permalink.shortcode).await?;
    if created {
        lift_removal_guard(transaction, request, &permalink.url)
            .await
            .map_err(CaptureError::Persistence)?;
        library::insert_captured(
            transaction,
            request.user_ref,
            record.capture_id,
            &permalink.url,
            record.captured_at,
        )
        .await
        .map_err(CaptureError::Persistence)?;
    }
    if let Some(text) = &request.text
        && request.client_source == ClientSource::BrowserExtension
    {
        capture_text::store(transaction, record.capture_id, text, request.captured_at)
            .await
            .map_err(CaptureError::Persistence)?;
    }

    Ok(if created {
        CaptureSubmission::Created(record)
    } else {
        CaptureSubmission::Reused(record)
    })
}

/// Publishes what the capture now says, and returns whether the fact carries `operation`.
///
/// A source without a fact always gets its captured fact. A known one is published again only with a text,
/// because Knowledge ends the operation with the analysis of that text. Without a text it has
/// nothing to analyse, so the operation stays here.
pub(crate) async fn publish_capture(
    transaction: &mut sqlx::PgConnection,
    submission: &CaptureSubmission,
    operation: Option<OperationId>,
) -> Result<bool, PublishError> {
    let capture_id = submission.record().capture_id;
    let own_post = own_media::lock_of_capture(transaction, capture_id).await?;
    let known = has_text(transaction, capture_id).await?;
    let has_fact = submission.is_reuse()
        || match own_post {
            Some(own_post_id) => own_post_is_published(transaction, own_post_id).await?,
            None => false,
        };
    let kind = if has_fact {
        FactKind::Updated
    } else {
        FactKind::Captured
    };
    if known || kind == FactKind::Captured {
        append_fact(transaction, kind, capture_id, operation.filter(|_| known)).await?;
        // This fact states what Meta said about an own post too, so the pass has nothing to add.
        sqlx::query(
            "update instagram_archive.own_posts set fact_due = false where own_post_id = $1",
        )
        .bind(own_post)
        .execute(transaction)
        .await?;
    }
    Ok(known)
}

/// Whether the owner removed this source at or after the time of the request. A late delivery of an
/// old request must not bring the post back, also when the removal erased the capture.
async fn removed_since(
    transaction: &mut sqlx::PgConnection,
    request: &CaptureRequest,
    canonical_url: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "select exists (select 1 from instagram_archive.local_source_removals \
                        where user_ref = $1 and social_source_id = $2 and removed_at >= $3)",
    )
    .bind(request.user_ref)
    .bind(source_identity(request.user_ref, canonical_url))
    .bind(request.issued_at)
    .fetch_one(transaction)
    .await
}

/// Turns a removed capture into a new one, and returns whether there was one.
///
/// Knowledge deleted what it had of the source, and needs a fact that is recorded after the removal.
/// So the capture takes the time of the new request, forgets its analysis links and is published
/// as a captured fact again. The removal took the text and the older facts away.
async fn revive_removed(
    transaction: &mut sqlx::PgConnection,
    request: &CaptureRequest,
    shortcode: &str,
    acquisition_method: &str,
) -> Result<bool, sqlx::Error> {
    let revived: Option<Uuid> = sqlx::query_scalar(
        "update instagram_archive.captures \
         set status = 'preserved', acquisition_method = $3, client_source = $4, \
             note = $5, client_idempotency_key = $6, captured_at = $7 \
         where user_ref = $1 and shortcode = $2 and status = 'tombstoned' \
         returning capture_id",
    )
    .bind(request.user_ref)
    .bind(shortcode)
    .bind(acquisition_method)
    .bind(request.client_source.wire_value())
    .bind(request.note.as_deref())
    .bind(request.client_idempotency_key.as_deref())
    .bind(request.captured_at)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(capture_id) = revived else {
        return Ok(false);
    };
    sqlx::query("delete from instagram_archive.capture_analysis_links where capture_id = $1")
        .bind(capture_id)
        .execute(&mut *transaction)
        .await?;
    Ok(true)
}

/// Ends the guard of an earlier removal of this source, so the new capture can be refreshed,
/// analysed and removed like any other.
async fn lift_removal_guard(
    transaction: &mut sqlx::PgConnection,
    request: &CaptureRequest,
    canonical_url: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "delete from instagram_archive.local_source_removals \
         where user_ref = $1 and social_source_id = $2",
    )
    .bind(request.user_ref)
    .bind(source_identity(request.user_ref, canonical_url))
    .execute(transaction)
    .await?;
    Ok(())
}

fn db_inconsistent() -> CaptureError {
    CaptureError::Persistence(sqlx::Error::ColumnDecode {
        index: "status".to_owned(),
        source: "'unknown' status wire value".into(),
    })
}

/// Reads and locks one existing capture by identity pair, so two commands for it take turns.
async fn read_capture(
    transaction: &mut sqlx::PgConnection,
    user_ref: Uuid,
    shortcode: &str,
) -> Result<CaptureRecord, CaptureError> {
    let (
        capture_id,
        canonical_url,
        acquisition_method,
        saved_authority,
        client_source,
        status,
        note,
        captured_at,
    ): (
        Uuid,
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        OffsetDateTime,
    ) = sqlx::query_as(
        "select capture_id, canonical_url, acquisition_method, saved_authority, client_source, \
         status, note, captured_at from instagram_archive.captures \
         where user_ref = $1 and shortcode = $2 for update",
    )
    .bind(user_ref)
    .bind(shortcode)
    .fetch_one(transaction)
    .await
    .map_err(|error| match error {
        sqlx::Error::RowNotFound => CaptureError::UnknownCapture,
        other => CaptureError::Persistence(other),
    })?;

    if saved_authority != EXPLICIT_AUTHORITY {
        return Err(db_inconsistent());
    }
    Ok(CaptureRecord {
        capture_id,
        canonical_url,
        acquisition_method,
        saved_authority,
        client_source,
        status: CaptureStatus::parse(&status).ok_or_else(db_inconsistent)?,
        note,
        captured_at,
    })
}
