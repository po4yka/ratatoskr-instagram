//! `POST /internal/library/restatements`: states one source to Knowledge again, after its owner
//! brought the deleted item back to the library.
//!
//! The caller is Edge, on the same host, after it told Knowledge that the item returns. Knowledge
//! only consumes the fact. Edge proxies only the `/v1/` prefixes, so no user
//! reaches the route, and the body names the owner. A peer that is not loopback, and a request whose
//! peer is not known, get the answer of an unknown route, so a listener that is bound wider by
//! mistake does not disclose it.

use std::net::SocketAddr;

use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse as _, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use ratatoskr_instagram_archive::{Database, Restatement};

use crate::read_api::{envelope, unavailable};

const ROUTE: &str = "/internal/library/restatements";

/// The families of sources that this service owns.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Family {
    Social,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestatementRequest {
    owner: Uuid,
    #[serde(rename = "family")]
    _family: Family,
    source_id: Uuid,
}

#[derive(Serialize)]
struct RestatementAnswer {
    state: &'static str,
}

/// Builds the route for callers on this host.
pub(crate) fn router(database: Database) -> Router {
    Router::new()
        .route(
            ROUTE,
            post(restate).layer(middleware::from_fn(loopback_only)),
        )
        .with_state(database)
}

/// Answers any peer but a loopback one as an unknown route of this listener does.
async fn loopback_only(request: Request, next: Next) -> Response {
    let loopback = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(peer)| peer.ip().to_canonical().is_loopback());
    if loopback {
        next.run(request).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn restate(
    State(database): State<Database>,
    payload: Result<Json<RestatementRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(request)) = payload else {
        return envelope(
            StatusCode::BAD_REQUEST,
            "instagram.library.invalid_request",
            "The body does not name one source of this service.",
            false,
        );
    };
    let state = match database
        .restate_source(request.owner, request.source_id)
        .await
    {
        Ok(Restatement::Stated) => "stated",
        Ok(Restatement::Unavailable) => "unavailable",
        Ok(Restatement::NotFound) => {
            return envelope(
                StatusCode::NOT_FOUND,
                "instagram.library.source_not_found",
                "The source does not exist.",
                false,
            );
        }
        Err(error) => {
            // The text of this error is a fixed sentence without content.
            tracing::error!(error_class = "restatement", %error, "a source could not be stated again");
            return unavailable();
        }
    };
    Json(RestatementAnswer { state }).into_response()
}
