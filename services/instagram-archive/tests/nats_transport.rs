//! A broker that refuses a publish is visible in the readiness answer (XR-021 CONTRACTS.md R2-03).

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "the isolated broker assertions are the integration contract; the bodies are JSON documents asserted field by field"
)]

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_nats::jetstream;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt as _;
use ratatoskr_instagram_archive::PublisherConfig;
use ratatoskr_instagram_archive::test_support::TestDatabase;
use ratatoskr_instagram_archive_service::bus::relay;
use ratatoskr_instagram_archive_service::{RuntimeState, admin_router};
use ratatoskr_service_runtime::Supervisor;
use serde_json::{Value, json};
use support::{AuthBroker, FIXTURE_USER, INSTAGRAM_USER};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;
use uuid::Uuid;

async fn ready_status(runtime: &Arc<RuntimeState>) -> (StatusCode, Value) {
    let response = admin_router(Arc::clone(runtime), String::new)
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .expect("a valid request"),
        )
        .await
        .expect("the router answers");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("a collectible body")
        .to_bytes();
    (status, serde_json::from_slice(&body).expect("a JSON body"))
}

async fn wait_for_ready(
    runtime: &Arc<RuntimeState>,
    want: StatusCode,
    mut nudge: impl AsyncFnMut(),
) -> Value {
    let deadline = Instant::now() + Duration::from_mins(1);
    loop {
        nudge().await;
        let (status, body) = ready_status(runtime).await;
        if status == want {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "readiness never became {want}: {body}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn connect_as(url: &str, (user, password): (&str, &str)) -> async_nats::Client {
    async_nats::ConnectOptions::with_user_and_password(user.to_owned(), password.to_owned())
        .connect(url)
        .await
        .expect("the private broker accepts the configured user")
}

#[tokio::test]
async fn a_refused_publish_flips_readiness_until_a_clean_pass() {
    const PERMITTED: [&str; 3] = [
        "evt.platform.operation.reported.v1",
        "evt.social.source.updated.v1",
        "evt.social.source.removed.v1",
    ];
    let broker = AuthBroker::start(&PERMITTED);
    let privileged = jetstream::new(connect_as(&broker.url(), FIXTURE_USER).await);
    privileged
        .get_or_create_stream(jetstream::stream::Config {
            name: "ratatoskr_events".to_owned(),
            subjects: vec!["evt.>".to_owned()],
            ..jetstream::stream::Config::default()
        })
        .await
        .expect("the privileged identity creates the events stream");
    let client = connect_as(&broker.url(), INSTAGRAM_USER).await;

    let test = TestDatabase::create().await.expect("a disposable database");
    let event_id = Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.outbox (message_id, subject, payload) \
         values ($1, 'evt.social.source.captured.v1', $2)",
    )
    .bind(event_id)
    .bind(json!({"event_id": event_id.to_string()}))
    .execute(test.database.pool())
    .await
    .expect("the outbox row is inserted");

    let runtime = Arc::new(RuntimeState::new());
    runtime.mark_startup_complete();
    let mut supervisor = Supervisor::new(runtime.tasks().clone(), CancellationToken::new());
    let publisher = PublisherConfig {
        poll_interval_ms: 50,
        ..PublisherConfig::default()
    };
    supervisor.spawn_relay(relay(&test.database, client, &publisher).expect("the relay"));
    // The test moves the clock instead of waiting for the backoff of the relay.
    let make_due = async || {
        sqlx::query(
            "update instagram_archive.outbox set next_attempt_at = now() \
             where message_id = $1 and published_at is null",
        )
        .bind(event_id)
        .execute(test.database.pool())
        .await
        .expect("the row is made due");
    };

    // The check is down with another reason until the relay runs.
    wait_for_ready(&runtime, StatusCode::OK, async || {}).await;
    let failing = wait_for_ready(&runtime, StatusCode::SERVICE_UNAVAILABLE, make_due).await;
    let attempts: i32 = sqlx::query_scalar(
        "select attempt_count from instagram_archive.outbox where message_id = $1",
    )
    .bind(event_id)
    .fetch_one(test.database.pool())
    .await
    .expect("the attempt count is readable");
    assert!(
        attempts >= 3,
        "readiness flips only from the third failed attempt, saw {attempts}"
    );
    let check = failing["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "outbox"))
        .expect("an outbox check is reported");
    assert_eq!(check["state"], "fail", "{failing}");
    assert_eq!(check["reason"], "publish_failed", "{failing}");

    broker.reload(&[
        "evt.platform.operation.reported.v1",
        "evt.social.source.captured.v1",
        "evt.social.source.updated.v1",
        "evt.social.source.removed.v1",
    ]);
    let healthy = wait_for_ready(&runtime, StatusCode::OK, make_due).await;
    let check = healthy["checks"]
        .as_array()
        .and_then(|checks| checks.iter().find(|check| check["name"] == "outbox"))
        .expect("the outbox check stays reported");
    assert_eq!(check["state"], "pass", "{healthy}");
    let delivered: bool = sqlx::query_scalar(
        "select published_at is not null from instagram_archive.outbox where message_id = $1",
    )
    .bind(event_id)
    .fetch_one(test.database.pool())
    .await
    .expect("the row is readable");
    assert!(delivered, "the row publishes once the subject is permitted");

    supervisor
        .drain(Duration::from_secs(10))
        .await
        .expect("the relay stops cleanly");
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}
