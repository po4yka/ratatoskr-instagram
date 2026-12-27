//! The read routes below `/v1/instagram`, which Edge proxies unchanged.
//!
//! Edge authenticates the user and names them in `x-ratatoskr-user-id`. The listener is loopback
//! only, so the header is trusted. Every answer is `no-store`, and every refusal is a contract
//! error envelope, because Edge replaces any other error with its own.

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use ratatoskr_error_contracts::{ErrorCode, ErrorEnvelope};
use ratatoskr_identifiers::SafeMessage;
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use ratatoskr_instagram_archive::library::{DataExport, ListedPost, Page, PageKey, Post};
use ratatoskr_instagram_archive::{Database, PersistenceError};

/// The prefix that Edge routes to this listener.
const PREFIX: &str = "/v1/instagram";
const USER_HEADER: &str = "x-ratatoskr-user-id";
const DEFAULT_LIMIT: u8 = 25;
const MAX_LIMIT: u8 = 100;
/// Which list a cursor belongs to, so that one list refuses the cursor of another.
const POSTS_CURSOR: u8 = b'p';
const EXPORTS_CURSOR: u8 = b'e';

type Parameters = Result<Query<Vec<(String, String)>>, QueryRejection>;
type Identifier = Result<Path<Uuid>, PathRejection>;

/// Builds the read routes with their own fallbacks, so nothing else answers below the prefix.
pub(crate) fn router(database: Database) -> Router {
    let routes = Router::new()
        .route("/posts", get(posts))
        .route("/posts/{source_id}", get(post))
        .route("/data-exports", get(data_exports))
        .route("/data-exports/{data_export_id}", get(data_export))
        .fallback(async || Refusal::NoRoute)
        .method_not_allowed_fallback(async || Refusal::MethodNotAllowed)
        .layer(middleware::map_response(no_store))
        .with_state(database);
    // A nested router does not match its own prefix with a trailing slash.
    let bare = any(async || Refusal::NoRoute).layer(middleware::map_response(no_store));
    Router::new()
        .nest(PREFIX, routes)
        .route(&format!("{PREFIX}/"), bare)
}

async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Serialize)]
struct List<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
}

impl<T> List<T> {
    fn new(page: Page<T>, kind: u8) -> Json<Self> {
        Json(Self {
            items: page.items,
            next_cursor: page.next.map(|key| encode_cursor(kind, key)),
        })
    }
}

async fn posts(
    State(database): State<Database>,
    headers: HeaderMap,
    parameters: Parameters,
) -> Result<Json<List<ListedPost>>, Refusal> {
    let owner = caller(&headers)?;
    let (after, limit) = page_request(parameters, POSTS_CURSOR)?;
    let page = database.posts_page(owner, after, limit).await?;
    Ok(List::new(page, POSTS_CURSOR))
}

async fn post(
    State(database): State<Database>,
    headers: HeaderMap,
    source_id: Identifier,
    parameters: Parameters,
) -> Result<Json<Post>, Refusal> {
    let owner = caller(&headers)?;
    let source_id = object_request(source_id, parameters)?;
    let post = database.post(owner, source_id).await?;
    post.map(Json).ok_or(Refusal::NoPost)
}

async fn data_exports(
    State(database): State<Database>,
    headers: HeaderMap,
    parameters: Parameters,
) -> Result<Json<List<DataExport>>, Refusal> {
    let owner = caller(&headers)?;
    let (after, limit) = page_request(parameters, EXPORTS_CURSOR)?;
    let page = database.data_exports_page(owner, after, limit).await?;
    Ok(List::new(page, EXPORTS_CURSOR))
}

async fn data_export(
    State(database): State<Database>,
    headers: HeaderMap,
    data_export_id: Identifier,
    parameters: Parameters,
) -> Result<Json<DataExport>, Refusal> {
    let owner = caller(&headers)?;
    let data_export_id = object_request(data_export_id, parameters)?;
    let export = database.data_export(owner, data_export_id).await?;
    export.map(Json).ok_or(Refusal::NoDataExport)
}

/// The user that Edge names, exactly once.
fn caller(headers: &HeaderMap) -> Result<Uuid, Refusal> {
    let mut values = headers.get_all(USER_HEADER).iter();
    let value = values.next().ok_or(Refusal::Unauthenticated)?;
    if values.next().is_some() {
        return Err(Refusal::Unauthenticated);
    }
    value
        .to_str()
        .ok()
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(Refusal::Unauthenticated)
}

fn object_request(id: Identifier, parameters: Parameters) -> Result<Uuid, Refusal> {
    let Query(parameters) = parameters.map_err(|_| Refusal::Invalid)?;
    if !parameters.is_empty() {
        return Err(Refusal::Invalid);
    }
    let Path(id) = id.map_err(|_| Refusal::Invalid)?;
    Ok(id)
}

fn page_request(parameters: Parameters, kind: u8) -> Result<(Option<PageKey>, u8), Refusal> {
    let Query(parameters) = parameters.map_err(|_| Refusal::Invalid)?;
    let mut limit = None;
    let mut after = None;
    for (name, value) in parameters {
        match name.as_str() {
            "limit" if limit.is_none() => limit = Some(parse_limit(&value)?),
            "cursor" if after.is_none() => {
                after = Some(decode_cursor(kind, &value).ok_or(Refusal::Invalid)?);
            }
            _ => return Err(Refusal::Invalid),
        }
    }
    Ok((after, limit.unwrap_or(DEFAULT_LIMIT)))
}

fn parse_limit(value: &str) -> Result<u8, Refusal> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Refusal::Invalid);
    }
    value
        .parse()
        .ok()
        .filter(|limit| (1..=MAX_LIMIT).contains(limit))
        .ok_or(Refusal::Invalid)
}

/// The list, the instant in microseconds (the precision of the database) and the identifier.
fn encode_cursor(kind: u8, key: PageKey) -> String {
    let micros = key.at.unix_timestamp_nanos() / 1_000;
    format!("{kind:02x}{micros:x}.{}", key.id.simple())
}

fn decode_cursor(kind: u8, value: &str) -> Option<PageKey> {
    let rest = value.strip_prefix(&format!("{kind:02x}"))?;
    let (micros, id) = rest.split_once('.')?;
    let nanos = i128::from_str_radix(micros, 16).ok()?.checked_mul(1_000)?;
    let key = PageKey {
        at: OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()?,
        id: Uuid::try_parse(id).ok()?,
    };
    // One spelling for each key, so a changed cursor never decodes.
    (encode_cursor(kind, key) == value).then_some(key)
}

/// Why a request got no document.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    Unauthenticated,
    Invalid,
    NoPost,
    NoDataExport,
    NoRoute,
    MethodNotAllowed,
    Unavailable,
}

impl From<PersistenceError> for Refusal {
    fn from(error: PersistenceError) -> Self {
        // The display text of this error is a fixed sentence. The driver text can name a value,
        // so it reaches neither the log nor the answer.
        tracing::error!(error_class = "read_route_query", %error, "a read route failed");
        Self::Unavailable
    }
}

impl Refusal {
    const fn parts(self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Self::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "instagram.request.unauthenticated",
                "The request names no user.",
            ),
            Self::Invalid => (
                StatusCode::BAD_REQUEST,
                "instagram.request.invalid",
                "A parameter is unknown or outside its rule.",
            ),
            Self::NoPost => (
                StatusCode::NOT_FOUND,
                "instagram.post.not_found",
                "The post does not exist.",
            ),
            Self::NoDataExport => (
                StatusCode::NOT_FOUND,
                "instagram.data_export.not_found",
                "The data export does not exist.",
            ),
            Self::NoRoute => (
                StatusCode::NOT_FOUND,
                "instagram.route.not_found",
                "The route does not exist.",
            ),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                "instagram.request.method_not_allowed",
                "The route answers GET only.",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "instagram.archive.unavailable",
                "The archive cannot answer now.",
            ),
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        envelope(status, code, message, matches!(self, Self::Unavailable))
    }
}

/// The answer while the database fails: the caller tries again.
pub(crate) fn unavailable() -> Response {
    Refusal::Unavailable.into_response()
}

/// An answer with a contract error envelope.
pub(crate) fn envelope(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    retryable: bool,
) -> Response {
    match (ErrorCode::parse(code), SafeMessage::parse(message)) {
        (Ok(code), Ok(message)) => {
            let envelope = ErrorEnvelope::new(code, message, retryable);
            (status, Json(envelope)).into_response()
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
