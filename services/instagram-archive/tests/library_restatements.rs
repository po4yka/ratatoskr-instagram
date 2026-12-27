//! `POST /internal/library/restatements`: a source whose content did not change goes to Knowledge
//! again, and the rules that keep a source away from it still hold.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "the disposable database and the in-process router are the integration contract"
)]

use std::convert::Infallible;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request};
use futures_util::stream;
use http_body_util::BodyExt as _;
use ratatoskr_event_envelope::EventEnvelope;
use ratatoskr_instagram_archive::capture::{CaptureRequest, ClientSource};
use ratatoskr_instagram_archive::data_export::{DataExportStore, DataExportWorker};
use ratatoskr_instagram_archive::publishing::export_source_identity;
use ratatoskr_instagram_archive::test_support::{TestDatabase, data_export_zip, delivery};
use ratatoskr_instagram_archive::{Config, StatedText, source_identity};
use ratatoskr_instagram_archive_service::product_router;
use ratatoskr_social_contracts::{RemovalReason, SocialSourceCaptured, SocialSourceUpdated};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use tower::ServiceExt as _;
use uuid::Uuid;

const ROUTE: &str = "/internal/library/restatements";
const LOOPBACK: &str = "127.0.0.1:40000";
const OWNER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a5b);
const POST: &str = "https://www.instagram.com/p/Cabc123/";
/// 2026-08-17T06:30:00Z.
const CAPTURED_AT: i64 = 1_786_948_200;

fn at(offset_seconds: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(CAPTURED_AT + offset_seconds).expect("a valid instant")
}

struct Archive {
    test: TestDatabase,
    router: Router,
}

impl Archive {
    async fn new() -> Self {
        let test = TestDatabase::create().await.expect("a test database");
        let router = product_router(test.database.clone());
        Self { test, router }
    }

    /// Captures [`POST`] and returns the capture and its source.
    async fn capture(&self, client_source: ClientSource, text: Option<&str>) -> (Uuid, Uuid) {
        let submission = self
            .test
            .database
            .submit_capture(&CaptureRequest {
                user_ref: OWNER,
                url: POST.to_owned(),
                captured_at: at(0),
                issued_at: at(0),
                client_source,
                text: text.and_then(StatedText::new),
                note: Some("a private note".to_owned()),
                client_idempotency_key: None,
            })
            .await
            .expect("the capture is accepted");
        (
            submission.record().capture_id,
            source_identity(OWNER, &submission.record().canonical_url),
        )
    }

    /// Imports a data export with one saved post, and returns the store and the source.
    async fn import(&self) -> (DataExportStore, Uuid) {
        let root = std::env::temp_dir().join(format!("instagram-restatement-{}", Uuid::now_v7()));
        let path = |name: &str| root.join(name).display().to_string();
        let config = Config::from_environment(
            [
                ("BUS__URL", "nats://127.0.0.1:4222".to_owned()),
                ("DATA_EXPORT__ENABLED", "true".to_owned()),
                ("DATA_EXPORT__BLOB_ROOT", path("blobs")),
                ("DATA_EXPORT__STAGING_ROOT", path("staging")),
            ]
            .map(|(key, value)| (format!("RATATOSKR__{key}"), value)),
        )
        .expect("a valid configuration")
        .data_export;
        let store = DataExportStore::new(&self.test.database, &config).expect("a store");
        let worker = DataExportWorker::new(&self.test.database, &config).expect("a worker");
        let link = "https://www.instagram.com/p/P1/";
        let saved = json!([{"timestamp": CAPTURED_AT, "label_values": [
            {"label": "URL", "value": link, "href": link},
            {"label": "Caption", "value": "An invented caption."}]}])
        .to_string();
        let archive = data_export_zip(
            &[(
                "your_instagram_activity/saved/saved_posts.json",
                saved.as_bytes(),
            )],
            zip::CompressionMethod::Deflated,
        )
        .expect("a ZIP");
        let body = stream::iter([Ok::<Vec<u8>, Infallible>(archive.clone())]);
        store
            .receive(&delivery(OWNER, &archive), body)
            .await
            .expect("a receipt");
        worker.run_once().await.expect("a worker pass");
        std::fs::remove_dir_all(&root).expect("the scratch directory is removed");
        (store, export_source_identity(OWNER, "P1"))
    }

    async fn send(&self, method: Method, uri: &str, peer: Option<&str>, body: &str) -> Answer {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .expect("the request builds");
        if let Some(peer) = peer {
            let peer: SocketAddr = peer.parse().expect("a literal address");
            request.extensions_mut().insert(ConnectInfo(peer));
        }
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        let status = response.status().as_u16();
        let body = response.into_body().collect().await.expect("a body");
        (
            status,
            serde_json::from_slice(&body.to_bytes()).unwrap_or(Value::Null),
        )
    }

    async fn restate(&self, owner: Uuid, source_id: Uuid) -> Answer {
        let body = body(owner, "social", source_id);
        self.send(Method::POST, ROUTE, Some(LOOPBACK), &body).await
    }

    /// The facts about `source_id` that carry a snapshot, oldest first.
    async fn facts(&self, source_id: Uuid) -> Vec<EventEnvelope> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "select payload from instagram_archive.outbox \
             where payload ->> 'aggregate_id' = $1 \
               and subject <> 'evt.social.source.removed.v1' order by position",
        )
        .bind(format!("social_source:{source_id}"))
        .fetch_all(self.test.database.pool())
        .await
        .expect("the outbox reads");
        rows.iter()
            .map(|row| EventEnvelope::from_json(row.to_string().as_bytes()).expect("an envelope"))
            .collect()
    }

    /// Every row that a restatement leaves as it is.
    async fn stored(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select to_jsonb(c)::text from instagram_archive.captures c \
             union all select to_jsonb(t)::text from instagram_archive.capture_texts t \
             union all select to_jsonb(p)::text from instagram_archive.library_posts p \
             union all select to_jsonb(e)::text from instagram_archive.export_posts e \
             union all select to_jsonb(r)::text from instagram_archive.media_revisions r \
             order by 1",
        )
        .fetch_all(self.test.database.pool())
        .await
        .expect("the archive reads")
    }

    /// States `source_id` twice and compares each fact with the ordinary one.
    async fn assert_stated_each_time(&self, source_id: Uuid) {
        let before = self.stored().await;
        for _ in 0..2 {
            assert_eq!(self.restate(OWNER, source_id).await, state("stated"));
        }
        let facts = self.facts(source_id).await;
        assert_eq!(facts.len(), 3);
        let ordinary: SocialSourceCaptured = facts[0].payload_as().expect("the ordinary fact");
        for pair in facts.windows(2) {
            assert!(pair[0].event_id < pair[1].event_id, "each event id is new");
            assert_eq!(pair[0].tenant_id, pair[1].tenant_id);
            let again: SocialSourceUpdated = pair[1].payload_as().expect("the restated fact");
            assert_eq!(again.source, ordinary.source);
            assert_eq!(again.operation_id, None, "no operation waits for it");
        }
        assert_eq!(self.stored().await, before);
    }

    async fn done(self) {
        self.test.cleanup().await.expect("cleanup");
    }
}

/// The status, and the body or null when it is not JSON.
type Answer = (u16, Value);

fn body(owner: Uuid, family: &str, source_id: Uuid) -> String {
    json!({"owner": owner, "family": family, "source_id": source_id}).to_string()
}

fn state(name: &str) -> Answer {
    (200, json!({"state": name}))
}

fn assert_refused((status, body): &Answer, expected: u16, code: &str) {
    assert_eq!(*status, expected, "{body}");
    assert_eq!(body["code"], code, "{body}");
}

#[tokio::test]
async fn an_unchanged_capture_is_stated_again_each_time() {
    let archive = Archive::new().await;
    let (_, source) = archive
        .capture(ClientSource::BrowserExtension, Some("A synthetic text"))
        .await;
    archive.assert_stated_each_time(source).await;
    archive.done().await;
}

#[tokio::test]
async fn a_link_without_a_text_is_stated_as_its_ordinary_fact_is() {
    let archive = Archive::new().await;
    let (_, source) = archive.capture(ClientSource::SentLink, None).await;
    archive.assert_stated_each_time(source).await;
    archive.done().await;
}

#[tokio::test]
async fn an_export_post_is_stated_again_after_its_portion_and_not_before() {
    let archive = Archive::new().await;
    let (store, source) = archive.import().await;
    assert_eq!(archive.restate(OWNER, source).await, state("unavailable"));
    assert_eq!(archive.facts(source).await.len(), 0);

    let now = OffsetDateTime::UNIX_EPOCH;
    assert_eq!(store.publish_portion(20, now).await.expect("a portion"), 1);
    archive.assert_stated_each_time(source).await;
    let later = now + Duration::hours(2);
    let due = store.publish_portion(20, later).await.expect("a portion");
    assert_eq!(due, 0, "a restatement makes nothing due");
    archive.done().await;
}

#[tokio::test]
async fn unknown_foreign_and_removed_sources_look_the_same() {
    let archive = Archive::new().await;
    let (capture_id, captured) = archive
        .capture(ClientSource::BrowserExtension, Some("A synthetic text"))
        .await;
    let (_, imported) = archive.import().await;
    let unknown = archive.restate(OWNER, Uuid::now_v7()).await;
    assert_refused(&unknown, 404, "instagram.library.source_not_found");
    for source in [captured, imported] {
        assert_eq!(archive.restate(Uuid::now_v7(), source).await, unknown);
    }

    archive
        .test
        .database
        .tombstone_capture(capture_id, RemovalReason::UserRequested, at(60))
        .await
        .expect("the capture is removed");
    assert_eq!(archive.restate(OWNER, captured).await, unknown);
    assert_eq!(archive.facts(captured).await.len(), 0);
    archive.done().await;
}

#[tokio::test]
async fn a_wrong_body_is_refused_and_other_peers_see_no_route() {
    let archive = Archive::new().await;
    let (_, source) = archive.capture(ClientSource::SentLink, None).await;
    let good = body(OWNER, "social", source);
    let mut extra: Value = serde_json::from_str(&good).expect("the body is JSON");
    extra["note"] = json!("x");
    for wrong in [
        String::new(),
        "{".to_owned(),
        json!({"owner": OWNER, "family": "social"}).to_string(),
        body(OWNER, "note", source),
        json!({"owner": OWNER, "family": "social", "source_id": "Cabc123"}).to_string(),
        extra.to_string(),
    ] {
        let answer = archive
            .send(Method::POST, ROUTE, Some(LOOPBACK), &wrong)
            .await;
        assert_refused(&answer, 400, "instagram.library.invalid_request");
    }

    let unknown = archive
        .send(Method::POST, "/internal/nothing", Some(LOOPBACK), &good)
        .await;
    assert_eq!(unknown.0, 404);
    for peer in [Some("192.0.2.7:40000"), Some("[2001:db8::7]:40000"), None] {
        for method in [Method::POST, Method::GET] {
            assert_eq!(archive.send(method, ROUTE, peer, &good).await, unknown);
        }
    }
    assert_eq!(archive.facts(source).await.len(), 1);

    let mapped = Some("[::ffff:127.0.0.1]:1");
    let answer = archive.send(Method::POST, ROUTE, mapped, &good).await;
    assert_eq!(answer, state("stated"));
    archive.done().await;
}

#[tokio::test]
async fn a_failed_database_asks_for_another_try() {
    let archive = Archive::new().await;
    archive.test.database.pool().close().await;
    let refused = archive.restate(OWNER, Uuid::now_v7()).await;
    assert_refused(&refused, 503, "instagram.archive.unavailable");
    assert_eq!(refused.1["retryable"], true);
    archive.done().await;
}
