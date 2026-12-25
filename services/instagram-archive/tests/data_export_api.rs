//! The receipt route on which Platform's Edge delivers a Data Export.

use std::convert::Infallible;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderValue, Request, StatusCode};
use futures_util::{StreamExt as _, stream};
use http_body_util::BodyExt as _;
use ratatoskr_error_contracts::ErrorEnvelope;
use ratatoskr_social_contracts::data_export_receipt::{
    CAPABILITIES_PATH, RECEIPT_PATH, is_receipt_capability_document,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tower::ServiceExt as _;
use uuid::Uuid;

use ratatoskr_instagram_archive::Config;
use ratatoskr_instagram_archive::data_export::{DataExportStore, Delivery};
use ratatoskr_instagram_archive::test_support::{
    TestDatabase, delivery, synthetic_saved_posts_export_zip,
};
use ratatoskr_instagram_archive_service::product::product_router_with_data_exports;

const OWNER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a5b);
const OTHER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a6c);
const LIMIT: u64 = 16 * 1024 * 1024;

struct Receiver {
    test: TestDatabase,
    root: PathBuf,
    router: Router,
}

impl Receiver {
    #[expect(clippy::expect_used, reason = "a broken setup fails at once")]
    async fn new() -> Self {
        let test = TestDatabase::create().await.expect("a test database");
        let root = std::env::temp_dir().join(format!("instagram-receipt-{}", Uuid::now_v7()));
        let router =
            product_router_with_data_exports(test.database.clone(), Some(store(&test, &root)));
        Self { test, root, router }
    }

    #[expect(clippy::expect_used, reason = "a broken request fails at once")]
    async fn send(&self, request: Request<Body>) -> (StatusCode, Bytes) {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("an answer");
        let status = response.status();
        if !status.is_success() {
            assert_eq!(
                response
                    .headers()
                    .get("content-type")
                    .map(HeaderValue::as_bytes),
                Some(b"application/json".as_slice())
            );
        }
        let body = response.into_body().collect().await.expect("a body");
        (status, body.to_bytes())
    }

    #[expect(clippy::expect_used, reason = "a refusal must be an envelope")]
    async fn refusal(&self, request: Request<Body>) -> (u16, String, bool) {
        let (status, body) = self.send(request).await;
        let envelope: ErrorEnvelope = serde_json::from_slice(&body).expect("an error envelope");
        (
            status.as_u16(),
            envelope.code.to_string(),
            envelope.retryable,
        )
    }

    #[expect(clippy::expect_used, reason = "a broken query fails at once")]
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select count(*) from instagram_archive.{table}"
        )))
        .fetch_one(self.test.database.pool())
        .await
        .expect("a count")
    }

    fn staged(&self) -> usize {
        std::fs::read_dir(self.root.join("staging")).map_or(0, Iterator::count)
    }

    /// Serves the router on a loopback port and connects to it.
    #[expect(clippy::expect_used, reason = "a broken setup fails at once")]
    async fn connect(&self) -> TcpStream {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("an address");
        let router = self.router.clone();
        tokio::spawn(async move { axum::serve(listener, router).await });
        TcpStream::connect(address).await.expect("a connection")
    }

    #[expect(clippy::expect_used, reason = "a broken cleanup fails at once")]
    async fn done(self) {
        let _ = std::fs::remove_dir_all(&self.root);
        drop(self.router);
        self.test.cleanup().await.expect("cleanup");
    }
}

#[expect(clippy::expect_used, reason = "a broken setup fails at once")]
fn store(test: &TestDatabase, root: &Path) -> DataExportStore {
    let path = |name: &str| root.join(name).display().to_string();
    let config = Config::from_environment(
        [
            ("BUS__URL", "nats://127.0.0.1:4222".to_owned()),
            ("DATA_EXPORT__ENABLED", "true".to_owned()),
            ("DATA_EXPORT__BLOB_ROOT", path("blobs")),
            ("DATA_EXPORT__STAGING_ROOT", path("staging")),
            ("DATA_EXPORT__MAX_BODY_BYTES", LIMIT.to_string()),
            ("DATA_EXPORT__MAX_TOTAL_COMPRESSED_BYTES", LIMIT.to_string()),
        ]
        .map(|(key, value)| (format!("RATATOSKR__{key}"), value)),
    )
    .expect("a valid configuration");
    DataExportStore::new(&test.database, &config.data_export).expect("a store")
}

/// The headers that Edge mints for `delivery`.
fn claims(delivery: &Delivery) -> Vec<(&'static str, String)> {
    vec![
        ("content-type", "application/zip".to_owned()),
        ("x-ratatoskr-user-id", delivery.owner.to_string()),
        ("x-ratatoskr-session-kind", "browser".to_owned()),
        (
            "x-ratatoskr-operation-id",
            delivery.operation_id.to_string(),
        ),
        (
            "x-ratatoskr-archive-sha256",
            delivery.archive_sha256.to_string(),
        ),
        (
            "x-ratatoskr-archive-byte-size",
            delivery.byte_size.to_string(),
        ),
        ("x-correlation-id", "synthetic-correlation".to_owned()),
    ]
}

#[expect(clippy::expect_used, reason = "a broken request fails at once")]
fn post(claims: &[(&'static str, String)], body: Body) -> Request<Body> {
    claims
        .iter()
        .fold(Request::post(RECEIPT_PATH), |request, (name, value)| {
            request.header(*name, value)
        })
        .body(body)
        .expect("a request")
}

fn head(claims: &[(&'static str, String)], extra: &str) -> String {
    let mut head = format!("POST {RECEIPT_PATH} HTTP/1.1\r\nhost: localhost\r\n");
    for (name, value) in claims {
        head.extend([name, ": ", value, "\r\n"]);
    }
    head + extra + "\r\n"
}

fn archive() -> Vec<u8> {
    #[expect(clippy::expect_used, reason = "a broken fixture fails at once")]
    synthetic_saved_posts_export_zip().expect("a synthetic ZIP")
}

#[tokio::test]
async fn an_accepted_archive_is_stored_bound_and_pending() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let first = delivery(OWNER, &bytes);
    let (status, body) = receiver
        .send(post(&claims(&first), Body::from(bytes.clone())))
        .await;
    assert_eq!((status, body.len()), (StatusCode::ACCEPTED, 0));
    let stored = receiver
        .root
        .join("blobs/sha256")
        .join(first.archive_sha256.as_str());
    assert_eq!(std::fs::read(&stored).expect("the archive"), bytes);
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(&stored)
            .expect("the archive")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let bound: (Uuid, Uuid, String) = sqlx::query_as(
        "select o.operation_id, r.user_ref, r.state
         from instagram_archive.export_operations o
         join instagram_archive.import_runs r using (run_id)",
    )
    .fetch_one(receiver.test.database.pool())
    .await
    .expect("one binding");
    assert_eq!(bound, (first.operation_id, OWNER, "received".to_owned()));

    // The same archive under another operation is bound too; another owner gets a run of their own.
    for (owner, runs, operations) in [(OWNER, 1, 2), (OTHER, 2, 3)] {
        let again = claims(&delivery(owner, &bytes));
        let (status, _) = receiver.send(post(&again, Body::from(bytes.clone()))).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(receiver.count("import_runs").await, runs);
        assert_eq!(receiver.count("export_operations").await, operations);
    }
    assert_eq!(receiver.staged(), 0);
    receiver.done().await;
}

#[tokio::test]
async fn a_request_with_wrong_headers_is_refused_with_an_envelope() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let good = claims(&delivery(OWNER, &bytes));
    let changed = |name: &'static str, value: Option<&str>| {
        let mut claims = good.clone();
        claims.retain(|(header, _)| *header != name);
        claims.extend(value.map(|value| (name, value.to_owned())));
        claims
    };
    let invalid = (
        400,
        "instagram.data_export.invalid_claims".to_owned(),
        false,
    );
    let upper = good
        .iter()
        .find(|(name, _)| *name == "x-ratatoskr-archive-sha256")
        .expect("the digest")
        .1
        .to_uppercase();
    for (claims, expected) in [
        (
            changed("authorization", Some("Bearer synthetic")),
            (401, "instagram.request.unauthenticated".to_owned(), false),
        ),
        (
            changed("content-type", Some("application/zip; charset=x")),
            (415, "instagram.data_export.not_a_zip".to_owned(), false),
        ),
        (
            changed("x-ratatoskr-archive-byte-size", Some("16777217")),
            (413, "instagram.data_export.too_large".to_owned(), false),
        ),
        (changed("x-ratatoskr-user-id", None), invalid.clone()),
        (changed("x-ratatoskr-user-id", Some("me")), invalid.clone()),
        (changed("x-ratatoskr-operation-id", None), invalid.clone()),
        (
            changed("x-ratatoskr-archive-sha256", Some(&upper)),
            invalid.clone(),
        ),
        (
            changed("x-ratatoskr-archive-byte-size", Some("0")),
            invalid.clone(),
        ),
        (
            changed("x-ratatoskr-archive-byte-size", Some("+9")),
            invalid.clone(),
        ),
        (changed("x-correlation-id", Some("")), invalid.clone()),
        (
            changed("x-correlation-id", Some(&"x".repeat(201))),
            invalid.clone(),
        ),
        (changed("content-length", Some("1")), invalid.clone()),
        (
            [good.clone(), good.clone()].concat(),
            (415, "instagram.data_export.not_a_zip".to_owned(), false),
        ),
    ] {
        let refusal = receiver
            .refusal(post(&claims, Body::from(bytes.clone())))
            .await;
        assert_eq!(refusal, expected, "{claims:?}");
    }
    assert_eq!(receiver.count("import_runs").await, 0);
    assert!(!receiver.root.exists(), "a refused request stores nothing");
    receiver.done().await;
}

#[tokio::test]
async fn a_body_that_is_not_the_stated_archive_leaves_nothing() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let stated = claims(&delivery(OWNER, &bytes));
    let mut other = bytes.clone();
    *other.last_mut().expect("a byte") ^= 1;
    let mut longer = bytes.clone();
    longer.push(0);
    let shorter = bytes.get(1..).expect("a byte").to_vec();
    for body in [other, longer, shorter] {
        // A stream, so that the size is not known before the end.
        let body = Body::from_stream(stream::iter([Ok::<Bytes, Infallible>(body.into())]));
        assert_eq!(
            receiver.refusal(post(&stated, body)).await,
            (422, "instagram.data_export.mismatch".to_owned(), false)
        );
    }
    let first = delivery(OWNER, &bytes);
    receiver
        .send(post(&claims(&first), Body::from(bytes.clone())))
        .await;
    let reused = Delivery {
        operation_id: first.operation_id,
        ..delivery(OTHER, &bytes)
    };
    assert_eq!(
        receiver
            .refusal(post(&claims(&reused), Body::from(bytes)))
            .await,
        (
            409,
            "instagram.data_export.operation_conflict".to_owned(),
            false
        )
    );
    assert_eq!(receiver.count("import_runs").await, 1);
    assert_eq!(receiver.staged(), 0);
    receiver.done().await;
}

#[tokio::test]
async fn a_failure_of_the_service_keeps_the_operation_open() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let first = delivery(OWNER, &bytes);
    receiver
        .send(post(&claims(&first), Body::from(bytes.clone())))
        .await;
    let stored = receiver
        .root
        .join("blobs/sha256")
        .join(first.archive_sha256.as_str());
    std::fs::remove_file(&stored).expect("the test removes its own object");
    std::fs::create_dir(&stored).expect("a damaged object");
    let refused = receiver
        .refusal(post(&claims(&delivery(OTHER, &bytes)), Body::from(bytes)))
        .await;
    assert_eq!(
        refused,
        (503, "instagram.archive.unavailable".to_owned(), true)
    );
    assert_eq!(receiver.count("import_runs").await, 1);
    assert_eq!(receiver.staged(), 0);
    receiver.done().await;
}

#[tokio::test]
async fn the_capability_is_there_only_while_the_lane_is_enabled() {
    let receiver = Receiver::new().await;
    let ask = || {
        Request::get(CAPABILITIES_PATH)
            .body(Body::empty())
            .expect("a request")
    };
    let (status, body) = receiver.send(ask()).await;
    assert_eq!(status, StatusCode::OK);
    let document: Value = serde_json::from_slice(&body).expect("a document");
    assert_eq!(
        document,
        json!({"service": "instagram", "capabilities": ["social_export.receipt"]})
    );
    assert!(is_receipt_capability_document(&document, "instagram"));

    let disabled = Receiver {
        router: product_router_with_data_exports(receiver.test.database.clone(), None),
        ..receiver
    };
    let (_, body) = disabled.send(ask()).await;
    let document: Value = serde_json::from_slice(&body).expect("a document");
    assert!(!is_receipt_capability_document(&document, "instagram"));
    let bytes = archive();
    let refused = disabled
        .refusal(post(&claims(&delivery(OWNER, &bytes)), Body::from(bytes)))
        .await;
    assert_eq!(
        refused,
        (503, "instagram.data_export.disabled".to_owned(), true)
    );
    let status_route = Request::get(format!("{RECEIPT_PATH}/{}", Uuid::nil()))
        .body(Body::empty())
        .expect("a request");
    let response = disabled.router.clone().oneshot(status_route).await;
    assert_eq!(response.expect("an answer").status(), StatusCode::NOT_FOUND);
    disabled.done().await;
}

/// A client that waits for `100 Continue` gets the refusal instead, before it sends a byte.
#[tokio::test]
async fn a_refusal_of_the_headers_comes_before_the_body_is_asked_for() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let mut refused = claims(&delivery(OWNER, &bytes));
    refused.retain(|(name, _)| *name != "x-ratatoskr-user-id");
    for (claims, expected) in [
        (refused, "HTTP/1.1 400 "),
        (claims(&delivery(OWNER, &bytes)), "HTTP/1.1 100 "),
    ] {
        let mut client = receiver.connect().await;
        let length = bytes.len();
        let extra = format!("content-length: {length}\r\nexpect: 100-continue\r\n");
        client
            .write_all(head(&claims, &extra).as_bytes())
            .await
            .expect("the headers leave");
        let mut start = [0_u8; 13];
        tokio::time::timeout(Duration::from_secs(5), client.read_exact(&mut start))
            .await
            .expect("an answer in time")
            .expect("an answer");
        assert_eq!(String::from_utf8_lossy(&start), expected);
    }
    receiver.done().await;
}

/// A client that sends the whole body before it reads still gets the refusal of its first bytes.
#[tokio::test]
async fn a_refusal_in_the_middle_of_the_body_reaches_the_client() {
    let receiver = Receiver::new().await;
    let small = claims(&delivery(OWNER, b"four"));
    let mut wrong_type = small.clone();
    wrong_type.retain(|(name, _)| *name != "content-type");
    for (claims, expected) in [(small, "HTTP/1.1 422 "), (wrong_type, "HTTP/1.1 415 ")] {
        let mut client = receiver.connect().await;
        client
            .write_all(
                head(
                    &claims,
                    "transfer-encoding: chunked\r\nconnection: close\r\n",
                )
                .as_bytes(),
            )
            .await
            .expect("the headers leave");
        let mut chunk = format!("{:x}\r\n", 1024 * 1024).into_bytes();
        chunk.extend(vec![b'x'; 1024 * 1024]);
        chunk.extend(b"\r\n");
        for _ in 0..12 {
            client.write_all(&chunk).await.expect("the body leaves");
        }
        client.write_all(b"0\r\n\r\n").await.expect("the body ends");
        let mut answer = String::new();
        tokio::time::timeout(Duration::from_secs(20), client.read_to_string(&mut answer))
            .await
            .expect("an answer in time")
            .expect("the whole answer");
        assert!(answer.starts_with(expected), "{answer}");
        assert!(answer.contains("\"code\":\"instagram.data_export."));
    }
    receiver.done().await;
}

/// A broken connection leaves no part of the archive behind.
#[tokio::test]
async fn a_dropped_request_removes_its_staged_bytes() {
    let receiver = Receiver::new().await;
    let bytes = archive();
    let stated = claims(&delivery(OWNER, &bytes));
    let start = Bytes::from(bytes.get(..10).expect("a start").to_vec());
    let body = stream::iter([Ok::<Bytes, Infallible>(start)]).chain(stream::pending());
    let request = receiver.send(post(&stated, Body::from_stream(body)));
    let waited = tokio::time::timeout(Duration::from_millis(300), request).await;
    assert!(waited.is_err(), "the body never ends");
    assert!(receiver.root.join("staging").exists(), "the body was read");
    assert_eq!(receiver.staged(), 0);
    receiver.done().await;
}
