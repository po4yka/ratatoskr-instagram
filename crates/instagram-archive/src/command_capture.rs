//! Provider-specific validation for explicit capture commands: from the browser extension, or for a
//! link that the user sent.

use ratatoskr_event_envelope::CommandEnvelope;
use ratatoskr_identifiers::{ContentDigest, OperationId, WireTimestamp};
use ratatoskr_service_runtime::{BoxError, Handler, Incoming, Outcome};
use ratatoskr_social_contracts::{
    AcquisitionMethod, SavedAuthority, SocialCaptureProvider, SocialCaptureRequested,
    SourceUnavailability, queued_report, unavailable_report,
};
use sqlx::{PgConnection, PgTransaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::capture::{
    CaptureError, CaptureRequest, CaptureSubmission, ClientSource, submit_capture_in_transaction,
};
use crate::publishing::{PublishError, append_operation_report};

/// Stable inbox identity for Platform's Instagram browser-capture command.
pub const BROWSER_CAPTURE_CONSUMER: &str = "ratatoskr-instagram-browser-capture";

/// A validated capture that can be persisted by the Instagram owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCaptureCommand {
    /// The broker delivery identity used for durable inbox deduplication.
    pub command_id: Uuid,
    /// The Ratatoskr user that owns the capture.
    pub user_ref: Uuid,
    /// The Platform operation to progress after preservation.
    pub operation_id: Uuid,
    /// The original public Instagram permalink.
    pub original_permalink: String,
    /// The moment of the capture: by the clock of the extension, or of Platform for a sent link.
    pub captured_at: OffsetDateTime,
    /// The moment at which Platform issued the command.
    pub issued_at: OffsetDateTime,
    /// The stable Platform intent digest, retained only for correlation.
    pub idempotency_key: ContentDigest,
    /// The explicitly declared client source.
    pub client_source: ClientSource,
}

/// Why an incoming social command cannot be handled by Instagram.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommandCaptureError {
    /// The provider-specific subject was not the Instagram capture subject.
    #[error("the command subject is not the Instagram browser-capture subject")]
    WrongSubject,
    /// The command envelope or its typed payload was invalid.
    #[error("the command envelope is invalid")]
    InvalidEnvelope,
    /// A Platform command did not name a user owner.
    #[error("the command does not name an owning user")]
    MissingOwner,
    /// The typed payload named another social owner.
    #[error("the command provider is not Instagram")]
    WrongProvider,
    /// The command carried an acquisition that does not belong in it.
    #[error("the command acquisition is neither browser_extension nor sent_link")]
    WrongAcquisition,
    /// The command did not carry the closed explicit-user-capture authority.
    #[error("the command saved authority is not explicit_user_capture")]
    WrongSavedAuthority,
    /// The command timestamp did not parse as an RFC 3339 instant.
    #[error("the command captured_at timestamp is invalid")]
    InvalidCapturedAt,
    /// The explicit capture could not be preserved in the archive.
    #[error("the browser capture could not be persisted")]
    Capture(#[from] CaptureError),
    /// The service could not record the durable inbox claim.
    #[error("the browser capture inbox could not be persisted")]
    Persistence(#[from] sqlx::Error),
    /// The operation report could not be built or stored; the delivery is retried.
    #[error("the operation report could not be recorded")]
    Report(#[source] PublishError),
}

impl From<PublishError> for CommandCaptureError {
    fn from(error: PublishError) -> Self {
        match error {
            PublishError::Persistence(error) => Self::Persistence(error),
            other => Self::Report(other),
        }
    }
}

/// What one command did to the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserCaptureIngested {
    /// The command preserved or reused one explicit capture.
    Preserved(CaptureSubmission),
    /// The command named an operation and an owner but a permalink this
    /// service cannot map, or a post removed since; the operation received a terminal failure report.
    Rejected,
}

/// Validates one Platform command delivered to the Instagram subject.
///
/// # Errors
///
/// Returns [`CommandCaptureError`] when the subject, envelope, provider, or
/// provenance does not belong to this consumer.
pub fn decode_browser_capture_command(
    subject: &str,
    envelope_json: &[u8],
) -> Result<BrowserCaptureCommand, CommandCaptureError> {
    if subject != "cmd.instagram.capture.requested.v1" {
        return Err(CommandCaptureError::WrongSubject);
    }
    let envelope = CommandEnvelope::from_json(envelope_json)
        .map_err(|_| CommandCaptureError::InvalidEnvelope)?;
    let payload = envelope
        .payload_as::<SocialCaptureRequested>()
        .map_err(|_| CommandCaptureError::InvalidEnvelope)?;
    if payload.provider != SocialCaptureProvider::Instagram {
        return Err(CommandCaptureError::WrongProvider);
    }
    let client_source = match payload.acquisition {
        AcquisitionMethod::BrowserExtension => ClientSource::BrowserExtension,
        AcquisitionMethod::SentLink => ClientSource::SentLink,
        _ => return Err(CommandCaptureError::WrongAcquisition),
    };
    if payload.saved_authority != SavedAuthority::ExplicitUserCapture {
        return Err(CommandCaptureError::WrongSavedAuthority);
    }
    let owner = envelope
        .tenant_id
        .ok_or(CommandCaptureError::MissingOwner)?;
    let captured_at = instant(payload.captured_at).ok_or(CommandCaptureError::InvalidCapturedAt)?;
    let issued_at = instant(envelope.issued_at).ok_or(CommandCaptureError::InvalidEnvelope)?;

    Ok(BrowserCaptureCommand {
        command_id: envelope.command_id.0,
        user_ref: owner.user_id().0,
        operation_id: payload.operation_id.0,
        original_permalink: payload.original_permalink.as_str().to_owned(),
        captured_at,
        issued_at,
        idempotency_key: payload.idempotency_key,
        client_source,
    })
}

fn instant(wire: WireTimestamp) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(
        &wire.to_wire(),
        &time::format_description::well_known::Rfc3339,
    )
    .ok()
}

/// Persists one validated Instagram browser-capture command in the caller's transaction.
///
/// The transaction also holds the inbox row of the delivery, so a failed capture does not suppress a
/// redelivery. The capture itself remains idempotent by its owned `(user_ref, canonical_url)` key.
///
/// # Errors
///
/// Returns [`CommandCaptureError`] for an invalid command or a failed archive statement.
pub async fn apply_browser_capture_command(
    transaction: &mut PgConnection,
    subject: &str,
    envelope_json: &[u8],
) -> Result<BrowserCaptureIngested, CommandCaptureError> {
    let command = decode_browser_capture_command(subject, envelope_json)?;
    let request = CaptureRequest {
        user_ref: command.user_ref,
        url: command.original_permalink.clone(),
        captured_at: command.captured_at,
        issued_at: command.issued_at,
        client_source: command.client_source,
        note: None,
        client_idempotency_key: Some(command.idempotency_key.hex.to_string()),
    };
    let submission = match submit_capture_in_transaction(transaction, &request).await {
        Ok(submission) => submission,
        // The command names an operation and an owner, but a permalink this service cannot
        // map or a post that the owner removed since. Dropping it silently would leave the operation open until Platform's stale
        // reaper, so it is answered with a terminal report (S10 CD2).
        Err(CaptureError::InvalidUrl(_) | CaptureError::RemovedSince) => {
            let report = unavailable_report(
                OperationId(command.operation_id),
                SourceUnavailability::Inaccessible,
            )
            .map_err(|error| rejected_report_error(command.operation_id, &error))?;
            append_operation_report(
                transaction,
                None,
                command.user_ref,
                command.command_id,
                &report,
            )
            .await?;
            return Ok(BrowserCaptureIngested::Rejected);
        }
        Err(error) => return Err(error.into()),
    };
    record_operation(transaction, &command, submission.record().capture_id).await?;
    Ok(BrowserCaptureIngested::Preserved(submission))
}

/// Counter of commands that created a capture.
const CAPTURES_ACCEPTED: &str = "instagram_capture_accepted_total";
/// Counter of commands that found their capture.
const CAPTURES_DEDUPLICATED: &str = "instagram_capture_deduplicated_total";
/// Counter of commands that were rejected.
const CAPTURES_REJECTED: &str = "instagram_capture_rejected_total";

/// Applies the commands of the browser-capture durable, each in the transaction of its inbox row.
#[derive(Debug, Clone, Copy, Default)]
pub struct BrowserCaptureHandler;

impl Handler for BrowserCaptureHandler {
    /// A failure of the archive is transient and the bus delivers the command again. An invalid
    /// command can never succeed, so it is rejected and the bus stops delivering it.
    async fn handle(
        &self,
        transaction: &mut PgTransaction<'_>,
        message: &Incoming,
    ) -> Result<Outcome, BoxError> {
        match apply_browser_capture_command(transaction, &message.subject, &message.payload).await {
            Ok(BrowserCaptureIngested::Preserved(submission)) => {
                let counter = if submission.is_reuse() {
                    CAPTURES_DEDUPLICATED
                } else {
                    CAPTURES_ACCEPTED
                };
                metrics::counter!(counter).increment(1);
                Ok(Outcome::Applied)
            }
            Ok(BrowserCaptureIngested::Rejected) => {
                metrics::counter!(CAPTURES_REJECTED).increment(1);
                Ok(Outcome::Rejected)
            }
            Err(
                error @ (CommandCaptureError::Capture(_)
                | CommandCaptureError::Persistence(_)
                | CommandCaptureError::Report(_)),
            ) => Err(error.into()),
            Err(error) => {
                // The class only, never the content (XR-021 CONTRACTS.md S02 rule 7).
                tracing::warn!(%error, "an invalid Instagram command is rejected");
                metrics::counter!(CAPTURES_REJECTED).increment(1);
                Ok(Outcome::Rejected)
            }
        }
    }
}

/// Stores the operation the command carries, makes its capture due, and queues the report.
///
/// One capture can carry several operations because captures dedupe on
/// `(user_ref, canonical_url)`. A capture that concluded as `unavailable` is reopened, since a
/// deleted or private post needs a new explicit acquisition (S10 CD7); an `accepted` capture
/// keeps its retry schedule unless it has none; a `resolved` capture is left alone and its new
/// operation is reported without a refetch.
async fn record_operation(
    transaction: &mut PgConnection,
    command: &BrowserCaptureCommand,
    capture_id: Uuid,
) -> Result<(), CommandCaptureError> {
    let inserted = sqlx::query(
        "insert into instagram_archive.capture_operations \
         (operation_id, command_id, capture_id, user_ref) values ($1, $2, $3, $4) \
         on conflict do nothing",
    )
    .bind(command.operation_id)
    .bind(command.command_id)
    .bind(capture_id)
    .bind(command.user_ref)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "update instagram_archive.captures set \
             status = 'accepted', \
             resolution_attempts = case when status = 'unavailable' then 0 \
                                        else resolution_attempts end, \
             next_resolution_at = case when status = 'unavailable' then now() \
                                       else coalesce(next_resolution_at, now()) end \
         where capture_id = $1 and status in ('accepted', 'unavailable')",
    )
    .bind(capture_id)
    .execute(&mut *transaction)
    .await?;
    // A known operation id (a re-issued command) already has its queued report.
    if inserted.rows_affected() == 1 {
        let report = queued_report(OperationId(command.operation_id))
            .map_err(|error| rejected_report_error(command.operation_id, &error))?;
        append_operation_report(
            transaction,
            Some(capture_id),
            command.user_ref,
            command.command_id,
            &report,
        )
        .await?;
    }
    Ok(())
}

fn rejected_report_error(
    operation_id: Uuid,
    error: &ratatoskr_social_contracts::SocialContractError,
) -> CommandCaptureError {
    CommandCaptureError::Report(PublishError::ContractViolation(
        operation_id,
        error.to_string(),
    ))
}
