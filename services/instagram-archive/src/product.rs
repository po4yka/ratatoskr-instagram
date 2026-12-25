//! The product plane.
//!
//! The product plane serves the read routes and the disabled-by-default
//! owner-authenticated Data Export intake. Refusals are
//! typed JSON bodies (`{"error": code}`), never
//! driver messages or internal details: a caller needs the class of the
/// refusal to fix its request, and nothing else.
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use uuid::Uuid;

use ratatoskr_instagram_archive::data_export::{DataExportStore, ReceiptError, ReceiptOutcome};
use ratatoskr_instagram_archive::telemetry::{
    DataExportFailure, DataExportOutcome, record_data_export_failure, record_data_export_receipt,
};
use ratatoskr_instagram_archive::{DataExportConfig, Database};

struct ProductState {
    database: Database,
    data_export: Option<Arc<DataExportRuntime>>,
}

/// Injected, disabled-by-default Data Export intake policy.
#[derive(Debug)]
pub struct DataExportRuntime {
    config: DataExportConfig,
}

impl DataExportRuntime {
    /// Creates an enabled Data Export route runtime from validated configuration.
    #[must_use]
    pub fn new(config: DataExportConfig) -> Self {
        Self { config }
    }
}

/// Builds the product router without the optional runtimes.
pub fn product_router(database: Database) -> Router {
    product_router_with_data_exports(database, None)
}

/// Builds the product router with optional authenticated Data Export intake.
pub fn product_router_with_data_exports(
    database: Database,
    data_export: Option<DataExportRuntime>,
) -> Router {
    let read_routes = crate::read_api::router(database.clone());
    let state = Arc::new(ProductState {
        database,
        data_export: data_export.map(Arc::new),
    });
    Router::new()
        .route("/v1/data-exports", post(data_export_intake))
        .route("/v1/data-exports/{run_id}", get(data_export_status))
        .with_state(state)
        .merge(read_routes)
}

async fn data_export_intake(State(state): State<Arc<ProductState>>, request: Request) -> Response {
    let started = Instant::now();
    let Some(runtime) = state.data_export.as_ref() else {
        return data_export_refusal(StatusCode::SERVICE_UNAVAILABLE, "data_export_unavailable");
    };
    if !runtime.config.enabled {
        return data_export_refusal(StatusCode::SERVICE_UNAVAILABLE, "data_export_unavailable");
    }
    let Some(user_ref) = data_export_owner(request.headers(), &runtime.config) else {
        record_data_export_failure(DataExportFailure::Authentication);
        record_data_export_receipt(DataExportOutcome::Refused, started.elapsed());
        return data_export_refusal(StatusCode::UNAUTHORIZED, "invalid_data_export_credential");
    };
    if request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        != Some("application/zip")
    {
        return data_export_refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE, "archive_type_refused");
    }
    if request
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > runtime.config.max_body_bytes)
    {
        record_data_export_failure(DataExportFailure::BodyLimit);
        record_data_export_receipt(DataExportOutcome::Refused, started.elapsed());
        return data_export_refusal(StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large");
    }
    let store = match DataExportStore::new(&state.database, &runtime.config) {
        Ok(store) => store,
        Err(error) => return data_export_error(&error),
    };
    match store
        .receive(user_ref, request.into_body().into_data_stream())
        .await
    {
        Ok(ReceiptOutcome::Created(receipt)) => {
            record_data_export_receipt(DataExportOutcome::Accepted, started.elapsed());
            data_export_no_store((StatusCode::ACCEPTED, Json(receipt)).into_response())
        }
        Ok(ReceiptOutcome::Replayed(receipt)) => {
            record_data_export_receipt(DataExportOutcome::Replayed, started.elapsed());
            data_export_no_store((StatusCode::OK, Json(receipt)).into_response())
        }
        Err(error) => {
            record_data_export_failure(receipt_failure(&error));
            record_data_export_receipt(DataExportOutcome::Refused, started.elapsed());
            data_export_error(&error)
        }
    }
}

async fn data_export_status(
    State(state): State<Arc<ProductState>>,
    Path(run_id): Path<Uuid>,
    headers: HeaderMap,
) -> Response {
    let Some(runtime) = state.data_export.as_ref() else {
        return data_export_refusal(StatusCode::SERVICE_UNAVAILABLE, "data_export_unavailable");
    };
    if !runtime.config.enabled {
        return data_export_refusal(StatusCode::SERVICE_UNAVAILABLE, "data_export_unavailable");
    }
    let Some(user_ref) = data_export_owner(&headers, &runtime.config) else {
        return data_export_refusal(StatusCode::UNAUTHORIZED, "invalid_data_export_credential");
    };
    let store = match DataExportStore::new(&state.database, &runtime.config) {
        Ok(store) => store,
        Err(error) => return data_export_error(&error),
    };
    match store.status(user_ref, run_id).await {
        Ok(Some(status)) => data_export_no_store(Json(status).into_response()),
        Ok(None) => data_export_refusal(StatusCode::NOT_FOUND, "data_export_not_found"),
        Err(error) => data_export_error(&error),
    }
}

fn data_export_owner(headers: &HeaderMap, config: &DataExportConfig) -> Option<Uuid> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let token = value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty() && !value.contains(char::is_whitespace));
    token.and_then(|token| config.authenticate(token))
}

fn data_export_error(error: &ReceiptError) -> Response {
    let (status, code) = match error {
        ReceiptError::BodyStream => (StatusCode::BAD_REQUEST, "archive_stream_failed"),
        ReceiptError::BodyLimit => (StatusCode::PAYLOAD_TOO_LARGE, "archive_too_large"),
        ReceiptError::ImmutableConflict => (StatusCode::CONFLICT, "immutable_blob_conflict"),
        ReceiptError::RawStorage => (StatusCode::SERVICE_UNAVAILABLE, "archive_storage_failed"),
        ReceiptError::Persistence(_)
        | ReceiptError::CorruptEvidence
        | ReceiptError::BlobContract => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };
    tracing::error!(error_class = error.class(), "Data Export receipt failed");
    data_export_refusal(status, code)
}

const fn receipt_failure(error: &ReceiptError) -> DataExportFailure {
    match error {
        ReceiptError::BodyStream => DataExportFailure::BodyStream,
        ReceiptError::BodyLimit => DataExportFailure::BodyLimit,
        ReceiptError::RawStorage => DataExportFailure::RawStorage,
        ReceiptError::ImmutableConflict => DataExportFailure::ImmutableConflict,
        ReceiptError::Persistence(_)
        | ReceiptError::CorruptEvidence
        | ReceiptError::BlobContract => DataExportFailure::Persistence,
    }
}

fn data_export_refusal(status: StatusCode, code: &'static str) -> Response {
    data_export_no_store((status, Json(serde_json::json!({"error": code}))).into_response())
}

fn data_export_no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
