//! The receipt of a Data Export that Platform's Edge delivers.
//!
//! The strings of the wire come from the contract module `data_export_receipt`. The listener is
//! loopback only, so the claims of Edge are trusted, but the bytes must match them.

use std::time::{Duration, Instant};

use axum::body::BodyDataStream;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, EXPECT};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt as _;
use ratatoskr_identifiers::DigestHex;
use ratatoskr_instagram_archive::data_export::{
    DataExportStore, Delivery, ReceiptError, ReceiptOutcome,
};
use ratatoskr_instagram_archive::telemetry::{
    DataExportFailure, DataExportOutcome, record_data_export_failure, record_data_export_receipt,
};
use ratatoskr_social_contracts::data_export_receipt::{
    ARCHIVE_MEDIA_TYPE, CAPABILITIES_PATH, HEADER_ARCHIVE_BYTE_SIZE, HEADER_ARCHIVE_SHA256,
    HEADER_CORRELATION_ID, HEADER_OPERATION_ID, HEADER_USER_ID, MAX_ARCHIVE_BYTES, RECEIPT_PATH,
    receipt_capability_document,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::read_api::envelope;

/// The name of this service as an Edge route.
const ROUTE_NAME: &str = "instagram";
/// How long a refused request may go on sending its body.
const DISCARD_TIME: Duration = Duration::from_secs(30);

/// Builds the receipt route and the probe. Without a store both say that the lane is disabled.
pub(crate) fn router(store: Option<DataExportStore>) -> Router {
    Router::new()
        .route(RECEIPT_PATH, post(receive))
        .route(CAPABILITIES_PATH, get(capabilities))
        .with_state(store)
}

async fn capabilities(State(store): State<Option<DataExportStore>>) -> Json<Value> {
    Json(match store {
        Some(_) => receipt_capability_document(ROUTE_NAME),
        None => json!({"service": ROUTE_NAME, "capabilities": []}),
    })
}

async fn receive(State(store): State<Option<DataExportStore>>, request: Request) -> Response {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    let mut body = body.into_data_stream();
    let checked = match &store {
        Some(store) => {
            check(&parts.headers, store.max_archive_bytes()).map(|claims| (store, claims))
        }
        None => Err(Refusal::Disabled),
    };
    let refusal = match checked {
        Ok((store, delivery)) => match store.receive(&delivery, &mut body).await {
            Ok(outcome) => {
                let outcome = match outcome {
                    ReceiptOutcome::Created(_) => DataExportOutcome::Accepted,
                    ReceiptOutcome::Replayed(_) => DataExportOutcome::Replayed,
                };
                record_data_export_receipt(outcome, started.elapsed());
                return (StatusCode::ACCEPTED, [(CACHE_CONTROL, "no-store")]).into_response();
            }
            Err(error) => {
                tracing::error!(error_class = error.class(), "Data Export receipt failed");
                discard(&mut body).await;
                Refusal::from(&error)
            }
        },
        Err(refusal) => {
            // Reading would ask a client that waits for `100 Continue` to send the body.
            if !waits_for_continue(&parts.headers) {
                discard(&mut body).await;
            }
            refusal
        }
    };
    record_data_export_failure(refusal.failure());
    record_data_export_receipt(DataExportOutcome::Refused, started.elapsed());
    refusal.into_response()
}

fn waits_for_continue(headers: &HeaderMap) -> bool {
    headers
        .get(EXPECT)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"100-continue"))
}

/// Reads the rest of a refused body. A connection that closes over unread bytes loses the answer.
async fn discard(body: &mut BodyDataStream) {
    let read = async {
        let mut left = MAX_ARCHIVE_BYTES;
        while let Some(Ok(chunk)) = body.next().await {
            let length = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
            match left.checked_sub(length) {
                Some(rest) => left = rest,
                None => return,
            }
        }
    };
    if tokio::time::timeout(DISCARD_TIME, read).await.is_err() {
        tracing::warn!("a refused Data Export body did not end in time");
    }
}

/// Reads the claims of Edge. Nothing of the body is read before they are complete.
fn check(headers: &HeaderMap, max_archive_bytes: u64) -> Result<Delivery, Refusal> {
    if headers.contains_key(AUTHORIZATION) {
        return Err(Refusal::Credential);
    }
    if one(headers, CONTENT_TYPE.as_str()) != Some(ARCHIVE_MEDIA_TYPE) {
        return Err(Refusal::NotAZip);
    }
    let claim = |name| one(headers, name).ok_or(Refusal::InvalidClaims);
    let id = |name| Uuid::try_parse(claim(name)?).map_err(|_| Refusal::InvalidClaims);
    if !(1..=200).contains(&claim(HEADER_CORRELATION_ID)?.len()) {
        return Err(Refusal::InvalidClaims);
    }
    let delivery = Delivery {
        owner: id(HEADER_USER_ID)?,
        operation_id: id(HEADER_OPERATION_ID)?,
        archive_sha256: DigestHex::parse(claim(HEADER_ARCHIVE_SHA256)?)
            .ok()
            .filter(|digest| digest.as_str().len() == 64)
            .ok_or(Refusal::InvalidClaims)?,
        byte_size: decimal(claim(HEADER_ARCHIVE_BYTE_SIZE)?).ok_or(Refusal::InvalidClaims)?,
    };
    if headers.contains_key(CONTENT_LENGTH)
        && one(headers, CONTENT_LENGTH.as_str()).and_then(decimal) != Some(delivery.byte_size)
    {
        return Err(Refusal::InvalidClaims);
    }
    if delivery.byte_size > max_archive_bytes {
        return Err(Refusal::TooLarge);
    }
    Ok(delivery)
}

/// The value of a header that occurs exactly once.
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// A decimal integer above zero, without a sign.
fn decimal(value: &str) -> Option<u64> {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| value.parse().ok())
        .flatten()
        .filter(|number| *number > 0)
}

/// Why a delivery was not taken. A `4xx` ends the operation, except `401` and `408`.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    Credential,
    NotAZip,
    InvalidClaims,
    TooLarge,
    Incomplete,
    Mismatch,
    OperationConflict,
    Disabled,
    /// The service cannot store now, with the class for the metric.
    Unavailable(DataExportFailure),
}

impl From<&ReceiptError> for Refusal {
    fn from(error: &ReceiptError) -> Self {
        match error {
            ReceiptError::BodyStream => Self::Incomplete,
            ReceiptError::BodyLimit => Self::TooLarge,
            ReceiptError::ClaimMismatch => Self::Mismatch,
            ReceiptError::OperationConflict => Self::OperationConflict,
            ReceiptError::RawStorage => Self::Unavailable(DataExportFailure::RawStorage),
            ReceiptError::ImmutableConflict => {
                Self::Unavailable(DataExportFailure::ImmutableConflict)
            }
            ReceiptError::Persistence(_)
            | ReceiptError::CorruptEvidence
            | ReceiptError::BlobContract
            | ReceiptError::Report(_) => Self::Unavailable(DataExportFailure::Persistence),
        }
    }
}

impl Refusal {
    const fn failure(self) -> DataExportFailure {
        match self {
            Self::Credential => DataExportFailure::Authentication,
            Self::NotAZip | Self::InvalidClaims | Self::Mismatch | Self::OperationConflict => {
                DataExportFailure::Claims
            }
            Self::TooLarge => DataExportFailure::BodyLimit,
            Self::Incomplete => DataExportFailure::BodyStream,
            Self::Disabled => DataExportFailure::Disabled,
            Self::Unavailable(failure) => failure,
        }
    }

    const fn parts(self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Self::Credential => (
                StatusCode::UNAUTHORIZED,
                "instagram.request.unauthenticated",
                "The route takes no credential.",
            ),
            Self::NotAZip => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "instagram.data_export.not_a_zip",
                "The body must be application/zip.",
            ),
            Self::InvalidClaims => (
                StatusCode::BAD_REQUEST,
                "instagram.data_export.invalid_claims",
                "A header of the delivery is missing or invalid.",
            ),
            Self::TooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "instagram.data_export.too_large",
                "The archive is above the limit.",
            ),
            Self::Incomplete => (
                StatusCode::REQUEST_TIMEOUT,
                "instagram.data_export.incomplete",
                "The body broke off.",
            ),
            Self::Mismatch => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "instagram.data_export.mismatch",
                "The body does not have the stated digest or size.",
            ),
            Self::OperationConflict => (
                StatusCode::CONFLICT,
                "instagram.data_export.operation_conflict",
                "The operation already delivered another archive.",
            ),
            Self::Disabled => (
                StatusCode::SERVICE_UNAVAILABLE,
                "instagram.data_export.disabled",
                "The service takes no Data Export now.",
            ),
            Self::Unavailable(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "instagram.archive.unavailable",
                "The archive cannot answer now.",
            ),
        }
    }

    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        let retryable = matches!(
            self,
            Self::Incomplete | Self::Disabled | Self::Unavailable(_)
        );
        let answer = envelope(status, code, message, retryable);
        ([(CACHE_CONTROL, "no-store")], answer).into_response()
    }
}
