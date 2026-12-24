//! The read routes that Edge proxies under `/v1/instagram`.
//!
//! The examples in `docs/examples/read-routes/` are compared with what the real handlers answer.
//! Set `INSTAGRAM_ARCHIVE_UPDATE_EXAMPLES=1` to write them again after a deliberate change.

#![allow(
    clippy::expect_used,
    reason = "the disposable database and the in-process router are the integration contract"
)]

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures_util::stream;
use http_body_util::BodyExt as _;
use ratatoskr_error_contracts::ErrorEnvelope;
use serde_json::{Value, json};
use sqlx::Row as _;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt as _;
use uuid::Uuid;

use ratatoskr_instagram_archive::capture::{CaptureRequest, ClientSource};
use ratatoskr_instagram_archive::data_export::{ArchiveLimits, DataExportStore};
use ratatoskr_instagram_archive::permalink::CanonicalPermalink;
use ratatoskr_instagram_archive::test_support::{TestDatabase, data_export_zip};
use ratatoskr_instagram_archive::{Config, Database, PublicSurface, SurfaceOutcome};
use ratatoskr_instagram_archive_service::product_router;

const OWNER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a5b);
const OTHER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a6c);
/// 2026-08-17T06:30:00Z.
const CAPTURED_AT: i64 = 1_786_948_200;
const SAVED_POSTS: &str = "your_instagram_activity/saved/saved_posts.json";
const EXAMPLE_RUN_ID: &str = "01991000-0000-7000-8000-0000000000e1";

struct Answers(SurfaceOutcome);

impl PublicSurface for Answers {
    fn fetch(
        &self,
        _permalink: &CanonicalPermalink,
    ) -> impl Future<Output = SurfaceOutcome> + Send {
        std::future::ready(self.0.clone())
    }
}

fn at(offset_seconds: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(CAPTURED_AT + offset_seconds).expect("a valid instant")
}

async fn capture(database: &Database, owner: Uuid, path: &str, offset_seconds: i64) -> Uuid {
    database
        .submit_capture(&CaptureRequest {
            user_ref: owner,
            url: format!("https://www.instagram.com/{path}/"),
            captured_at: at(offset_seconds),
            client_source: ClientSource::BrowserExtension,
            note: Some("a private note".to_owned()),
            client_idempotency_key: None,
        })
        .await
        .expect("the capture is accepted")
        .record()
        .capture_id
}

async fn resolve(database: &Database, capture_id: Uuid, outcome: SurfaceOutcome) {
    database
        .resolve_capture_permalink(capture_id, &Answers(outcome), at(60))
        .await
        .expect("the capture resolves");
}

fn payload(title: &str) -> SurfaceOutcome {
    SurfaceOutcome::Payload {
        body: json!({"title": title, "type": "rich", "html": "<blockquote></blockquote>"})
            .to_string(),
    }
}

/// A saved-posts export with one entry for each `(author, path, saved offset)`.
fn export_archive(entries: &[(String, String, i64)], extra: &[(&str, &[u8])]) -> Vec<u8> {
    let saved = entries
        .iter()
        .map(|(author, path, offset)| {
            json!({"title": author, "string_map_data": {"Saved on": {
                "href": format!("https://www.instagram.com/{path}/"),
                "timestamp": CAPTURED_AT + offset}}})
        })
        .collect::<Vec<_>>();
    let body = json!({"saved_saved_media": saved}).to_string();
    let mut files = vec![(SAVED_POSTS, body.as_bytes())];
    files.extend_from_slice(extra);
    data_export_zip(&files, zip::CompressionMethod::Deflated).expect("the synthetic ZIP builds")
}

struct Importer {
    store: DataExportStore,
    root: PathBuf,
}

impl Importer {
    fn new(database: &Database) -> Self {
        let root = std::env::temp_dir().join(format!("instagram-read-routes-{}", Uuid::now_v7()));
        let entries = [
            ("BUS__URL", "nats://127.0.0.1:4222".to_owned()),
            (
                "PUBLIC_RESOLUTION__ACCESS_TOKEN_PATH",
                "/run/secrets/instagram-oembed-token".to_owned(),
            ),
            ("DATA_EXPORT__ENABLED", "true".to_owned()),
            (
                "DATA_EXPORT__BLOB_ROOT",
                root.join("blobs").display().to_string(),
            ),
            (
                "DATA_EXPORT__STAGING_ROOT",
                root.join("staging").display().to_string(),
            ),
            (
                "DATA_EXPORT__BEARER_TOKENS",
                format!("{OWNER}:synthetic-owner-token-abcdefghijklmnopqrstuvwxyz"),
            ),
        ]
        .map(|(key, value)| (format!("RATATOSKR__{key}"), value));
        let config = Config::from_environment(entries).expect("a valid synthetic configuration");
        let store = DataExportStore::new(database, &config.data_export).expect("the store builds");
        Self { store, root }
    }

    async fn receive(&self, owner: Uuid, archive: Vec<u8>) -> Uuid {
        self.store
            .receive(owner, stream::iter([Ok::<Vec<u8>, Infallible>(archive)]))
            .await
            .expect("the archive is received")
            .receipt()
            .run_id
    }

    async fn import(&self, owner: Uuid, archive: Vec<u8>) -> Uuid {
        let run_id = self.receive(owner, archive).await;
        let limits = ArchiveLimits::default();
        self.store.inspect(run_id, limits).await.expect("inspects");
        self.store.parse(run_id, limits).await.expect("parses");
        self.store.reconcile(run_id).await.expect("reconciles");
        run_id
    }
}

impl Drop for Importer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn send(database: &Database, request: Request<Body>) -> (StatusCode, Value) {
    let response = product_router(database.clone())
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .map(|value| value.to_str().expect("ascii").to_owned())
            .as_deref(),
        Some("no-store"),
        "every answer below the prefix is no-store"
    );
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("a readable body")
        .to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

async fn get_as(database: &Database, owner: Uuid, path: &str) -> (StatusCode, Value) {
    let request = Request::get(format!("/v1/instagram{path}"))
        .header("x-ratatoskr-user-id", owner.to_string())
        .body(Body::empty())
        .expect("the request builds");
    send(database, request).await
}

/// Asserts a contract error envelope and returns its code.
fn code_of(body: &Value) -> String {
    let envelope: ErrorEnvelope =
        serde_json::from_value(body.clone()).expect("the refusal is a contract envelope");
    assert!(
        envelope.extensions.is_empty(),
        "no uncontracted member: {body}"
    );
    envelope.code.to_string()
}

async fn walk(database: &Database, list: &str, key: &str, limit: usize) -> Vec<String> {
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let suffix = cursor.map_or_else(String::new, |cursor| format!("&cursor={cursor}"));
        let (status, page) =
            get_as(database, OWNER, &format!("/{list}?limit={limit}{suffix}")).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let items = page.get("items").and_then(Value::as_array).expect("items");
        assert!(items.len() <= limit);
        seen.extend(
            items
                .iter()
                .map(|item| item[key].as_str().expect("an id").to_owned()),
        );
        match page.get("next_cursor").and_then(Value::as_str) {
            Some(next) => cursor = Some(next.to_owned()),
            None => return seen,
        }
    }
}

#[tokio::test]
async fn posts_come_newest_first_with_their_own_provenance() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    let resolved = capture(database, OWNER, "reel/Resolved1", 100).await;
    resolve(database, resolved, payload("A <b>caption</b> & more")).await;
    let gone = capture(database, OWNER, "p/Gone1", 300).await;
    resolve(database, gone, SurfaceOutcome::Deleted).await;
    capture(database, OWNER, "p/Pending1", 400).await;
    let importer = Importer::new(database);
    let run_id = importer
        .import(
            OWNER,
            export_archive(
                &[("creator".to_owned(), "p/Imported1".to_owned(), 200)],
                &[],
            ),
        )
        .await;

    let (status, page) = get_as(database, OWNER, "/posts").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["next_cursor"], Value::Null);
    let items = page["items"].as_array().expect("items");
    let links = items
        .iter()
        .map(|item| item["permalink"].as_str().expect("a permalink"))
        .collect::<Vec<_>>();
    assert_eq!(
        links,
        [
            "https://www.instagram.com/p/Pending1/",
            "https://www.instagram.com/p/Gone1/",
            "https://www.instagram.com/p/Imported1/",
            "https://www.instagram.com/reel/Resolved1/",
        ]
    );
    assert_eq!(
        items[0]["availability"],
        json!({"state": "unknown", "observed_at": null})
    );
    assert_eq!(items[1]["availability"]["state"], "deleted");
    assert_eq!(items[2]["author"], "creator");
    assert_eq!(items[2]["availability"]["state"], "unknown");
    assert_eq!(
        items[2]["acquisition"],
        json!({"method": "data_export", "saved_authority": "export_observation",
               "data_export_id": run_id})
    );
    assert_eq!(items[3]["excerpt"], "A <b>caption</b> & more");
    assert_eq!(
        items[3]["media"],
        json!([{"type": "reel", "archived": false}])
    );
    assert_eq!(items[3]["collected_at"], "2026-08-17T06:31:40Z");
    assert_eq!(
        items[3]["acquisition"],
        json!({"method": "browser_extension", "saved_authority": "explicit_user_capture",
               "data_export_id": null})
    );
    assert!(!page.to_string().contains("private note"));
    assert!(!page.to_string().contains("blob"));

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn the_source_id_of_a_post_is_the_one_its_facts_carry() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    let captured = capture(database, OWNER, "p/Both1", 0).await;
    resolve(database, captured, payload("captured text")).await;
    let importer = Importer::new(database);
    importer
        .import(
            OWNER,
            export_archive(&[("creator".to_owned(), "p/Both1".to_owned(), 5)], &[]),
        )
        .await;

    let published = sqlx::query(
        "select payload #>> '{payload,source,social_source_id}' as id
         from instagram_archive.outbox where subject = 'evt.social.source.captured.v1'",
    )
    .fetch_all(database.pool())
    .await
    .expect("the outbox reads")
    .iter()
    .map(|row| row.get::<String, _>("id"))
    .collect::<BTreeSet<_>>();
    let listed = walk(database, "posts", "source_id", 25)
        .await
        .into_iter()
        .collect::<BTreeSet<_>>();
    assert_eq!(listed.len(), 2, "each lane keeps its own source");
    assert_eq!(listed, published);

    for source_id in &listed {
        let (status, post) = get_as(database, OWNER, &format!("/posts/{source_id}")).await;
        assert_eq!(status, StatusCode::OK, "{post}");
        let expected = if post["acquisition"]["method"] == "data_export" {
            Value::Null
        } else {
            json!("captured text")
        };
        assert_eq!(post["text"], expected, "an import borrows no captured text");
    }

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_long_text_is_cut_in_the_list_and_whole_in_the_post() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let caption = "ж".repeat(1_000);
    let id = capture(&test.database, OWNER, "p/Long1", 0).await;
    resolve(&test.database, id, payload(&caption)).await;

    let (_, page) = get_as(&test.database, OWNER, "/posts").await;
    let excerpt = page["items"][0]["excerpt"].as_str().expect("an excerpt");
    assert_eq!(excerpt.chars().count(), 280);
    let source_id = page["items"][0]["source_id"].as_str().expect("an id");
    let (_, post) = get_as(&test.database, OWNER, &format!("/posts/{source_id}")).await;
    assert_eq!(post["text"], caption);
    assert!(post.get("excerpt").is_none());

    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_walk_visits_each_post_once_while_an_import_writes() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    // Equal instants, so that only the second half of the key separates the rows.
    let entries = |prefix: &str, count: usize| {
        (0..count)
            .map(|index| ("creator".to_owned(), format!("p/{prefix}{index}"), 0))
            .collect::<Vec<_>>()
    };
    let importer = Importer::new(database);
    importer
        .import(OWNER, export_archive(&entries("First", 7), &[]))
        .await;
    let before = walk(database, "posts", "source_id", 100).await;
    assert_eq!(before.len(), 7);

    let (_, first) = get_as(database, OWNER, "/posts?limit=3").await;
    let mut cursor = first["next_cursor"].as_str().map(str::to_owned);
    let mut seen = first["items"].as_array().expect("items").clone();
    // The second import repeats every known post with another time, and adds new ones.
    let mut second = entries("First", 7);
    for entry in &mut second {
        entry.2 = 9_000;
    }
    second.extend(entries("Second", 5));
    importer.import(OWNER, export_archive(&second, &[])).await;
    while let Some(next) = cursor {
        let (_, page) = get_as(database, OWNER, &format!("/posts?limit=3&cursor={next}")).await;
        seen.extend(page["items"].as_array().expect("items").clone());
        cursor = page["next_cursor"].as_str().map(str::to_owned);
    }
    let seen = seen
        .iter()
        .map(|item| item["source_id"].as_str().expect("an id").to_owned())
        .collect::<Vec<_>>();
    let unique = seen.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(seen.len(), unique.len(), "no post comes twice");
    assert!(before.iter().all(|id| unique.contains(id)), "none is lost");
    assert_eq!(walk(database, "posts", "source_id", 5).await.len(), 12);

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_full_page_without_a_next_row_ends_the_walk() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    for index in 0..4 {
        capture(&test.database, OWNER, &format!("p/Even{index}"), index).await;
    }
    let (_, first) = get_as(&test.database, OWNER, "/posts?limit=2").await;
    let cursor = first["next_cursor"].as_str().expect("a second page");
    let (_, last) = get_as(
        &test.database,
        OWNER,
        &format!("/posts?limit=2&cursor={cursor}"),
    )
    .await;
    assert_eq!(last["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(last["next_cursor"], Value::Null);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn data_exports_show_their_counts_and_their_completeness() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    capture(database, OWNER, "p/Shared1", 0).await;
    capture(database, OWNER, "p/OnlyHere1", 1).await;
    let importer = Importer::new(database);
    let archive = export_archive(
        &[
            ("a".to_owned(), "p/Shared1".to_owned(), 0),
            ("b".to_owned(), "p/OnlyThere1".to_owned(), 1),
            ("c".to_owned(), "someuser".to_owned(), 2),
        ],
        &[("messages/inbox.json", b"{}")],
    );
    let done = importer.import(OWNER, archive).await;
    let waiting = importer.receive(OWNER, vec![1, 2, 3]).await;

    assert_eq!(
        walk(database, "data-exports", "data_export_id", 1).await,
        [waiting.to_string(), done.to_string()]
    );
    let (status, export) = get_as(database, OWNER, &format!("/data-exports/{done}")).await;
    assert_eq!(status, StatusCode::OK, "{export}");
    assert_eq!(export["state"], "reconciled");
    assert_eq!(export["failure"], Value::Null);
    assert_eq!(
        export["records"],
        json!({"posts": 2, "unknown_records": 1, "unknown_sections": 1})
    );
    let completeness = &export["completeness"];
    assert_eq!(completeness["matched"], 1);
    assert_eq!(completeness["export_only"], 1);
    assert_eq!(completeness["capture_only"], 1);
    assert_eq!(completeness["not_comparable"], 0);
    assert_eq!(
        completeness["categories"],
        json!(["saved_posts", "unknown"])
    );
    assert_eq!(
        completeness["warnings"],
        json!(["invalid_saved_permalink", "unknown_archive_section"])
    );
    assert!(
        completeness["disclaimer"]
            .as_str()
            .is_some_and(|text| text.contains("does not prove"))
    );
    let (_, export) = get_as(database, OWNER, &format!("/data-exports/{waiting}")).await;
    assert_eq!(export["state"], "received");
    assert_eq!(export["size_bytes"], 3);
    assert_eq!(export["records"], Value::Null);
    assert_eq!(export["completeness"], Value::Null);

    importer
        .store
        .inspect(waiting, ArchiveLimits::default())
        .await
        .expect_err("three bytes are no archive");
    let (_, export) = get_as(database, OWNER, &format!("/data-exports/{waiting}")).await;
    assert_eq!(export["state"], "failed");
    assert_eq!(export["failure"], "archive_malformed");

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn an_object_of_another_user_answers_like_a_missing_one() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    capture(database, OWNER, "p/Mine1", 0).await;
    let importer = Importer::new(database);
    let run_id = importer.receive(OWNER, vec![1]).await;
    let source_id = walk(database, "posts", "source_id", 25).await.remove(0);

    for (path, code) in [
        ("posts", "instagram.post.not_found"),
        ("data-exports", "instagram.data_export.not_found"),
    ] {
        let id = if path == "posts" {
            source_id.clone()
        } else {
            run_id.to_string()
        };
        let foreign = get_as(database, OTHER, &format!("/{path}/{id}")).await;
        let missing = get_as(database, OTHER, &format!("/{path}/{}", Uuid::now_v7())).await;
        assert_eq!(foreign, missing);
        assert_eq!(foreign.0, StatusCode::NOT_FOUND);
        assert_eq!(code_of(&foreign.1), code);
        let (status, page) = get_as(database, OTHER, &format!("/{path}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page, json!({"items": [], "next_cursor": null}));
    }

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_removed_capture_leaves_the_list() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    let removed = capture(database, OWNER, "p/Removed1", 0).await;
    let source_id = walk(database, "posts", "source_id", 25).await.remove(0);
    database
        .tombstone_capture(
            removed,
            ratatoskr_social_contracts::RemovalReason::UserRequested,
            at(10),
        )
        .await
        .expect("the capture is removed");
    assert!(
        walk(database, "posts", "source_id", 25).await.is_empty(),
        "a removed post is not listed"
    );
    let (status, _) = get_as(database, OWNER, &format!("/posts/{source_id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_request_outside_the_rules_is_refused() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    for index in 0..2 {
        capture(database, OWNER, &format!("p/Rule{index}"), index).await;
    }
    let (_, page) = get_as(database, OWNER, "/posts?limit=1").await;
    let posts_cursor = page["next_cursor"].as_str().expect("a cursor").to_owned();
    let id = Uuid::now_v7();
    for path in [
        "/posts?limit=0".to_owned(),
        "/posts?limit=101".to_owned(),
        "/posts?limit=".to_owned(),
        "/posts?limit=%2B5".to_owned(),
        "/posts?limit=1&limit=2".to_owned(),
        "/posts?offset=1".to_owned(),
        "/posts?cursor=".to_owned(),
        "/posts?cursor=not-a-cursor".to_owned(),
        format!("/posts?cursor={posts_cursor}A"),
        "/data-exports?limit=101".to_owned(),
        format!("/data-exports?cursor={posts_cursor}"),
        format!("/posts/{id}?expand=1"),
        format!("/data-exports/{id}?expand=1"),
        "/posts/not-an-id".to_owned(),
        "/data-exports/not-an-id".to_owned(),
    ] {
        let (status, body) = get_as(database, OWNER, &path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(code_of(&body), "instagram.request.invalid", "{path}");
    }
    for value in [None, Some("someone")] {
        let mut request = Request::get("/v1/instagram/posts");
        if let Some(value) = value {
            request = request.header("x-ratatoskr-user-id", value);
        }
        let request = request.body(Body::empty()).expect("the request builds");
        let (status, body) = send(database, request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(code_of(&body), "instagram.request.unauthenticated");
    }
    test.cleanup().await.expect("cleanup must drop");
}

/// Edge forwards everything below the prefix unchanged, so nothing else may answer there.
#[tokio::test]
async fn only_the_read_routes_answer_below_the_prefix() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let id = Uuid::now_v7();
    for path in [
        String::new(),
        "/".to_owned(),
        "/captures".to_owned(),
        "/v1/captures".to_owned(),
        "/accounts/instagram/oauth/begin".to_owned(),
        "/oauth/begin".to_owned(),
        format!("/{id}/refresh"),
        "/posts/".to_owned(),
        "/../captures".to_owned(),
    ] {
        for method in ["GET", "POST"] {
            let request = Request::builder()
                .method(method)
                .uri(format!("/v1/instagram{path}"))
                .header("x-ratatoskr-user-id", OWNER.to_string())
                .body(Body::empty())
                .expect("the request builds");
            let (status, body) = send(&test.database, request).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
            assert_eq!(code_of(&body), "instagram.route.not_found");
        }
    }
    for path in ["/posts", "/data-exports"] {
        let request = Request::post(format!("/v1/instagram{path}"))
            .header("x-ratatoskr-user-id", OWNER.to_string())
            .body(Body::empty())
            .expect("the request builds");
        let (status, body) = send(&test.database, request).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(code_of(&body), "instagram.request.method_not_allowed");
    }
    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn a_database_failure_answers_without_its_text() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    sqlx::query("alter table instagram_archive.import_runs rename column state to lost")
        .execute(test.database.pool())
        .await
        .expect("the column is renamed");
    let (status, body) = get_as(&test.database, OWNER, "/data-exports").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(code_of(&body), "instagram.archive.unavailable");
    assert_eq!(body["retryable"], true);
    assert!(!body.to_string().contains("state"));
    test.cleanup().await.expect("cleanup must drop");
}

#[expect(
    clippy::disallowed_methods,
    reason = "a developer switch of this test, not process configuration"
)]
fn check_example(name: &str, answer: &Value, run_id: Uuid) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/examples/read-routes")
        .join(name);
    let mut rendered = serde_json::to_string_pretty(answer).expect("the answer renders");
    rendered.push('\n');
    let rendered = rendered.replace(&run_id.to_string(), EXAMPLE_RUN_ID);
    if std::env::var("INSTAGRAM_ARCHIVE_UPDATE_EXAMPLES").is_ok() {
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
        std::fs::write(&path, &rendered).expect("the example is written");
    }
    let stored = std::fs::read_to_string(&path).expect("the example exists");
    assert_eq!(stored, rendered, "{name} is not what the handler answers");
}

#[tokio::test]
async fn the_examples_are_what_the_handlers_answer() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let database = &test.database;
    let captured = capture(database, OWNER, "reel/Example1", 0).await;
    resolve(
        database,
        captured,
        payload("A public reel about composition"),
    )
    .await;
    let importer = Importer::new(database);
    let run_id = importer
        .import(
            OWNER,
            export_archive(
                &[(
                    "example.creator".to_owned(),
                    "p/Example2".to_owned(),
                    -3_600,
                )],
                &[("messages/inbox.json", b"{}")],
            ),
        )
        .await;
    sqlx::query("update instagram_archive.import_runs set received_at = $1")
        .bind(at(0) + Duration::hours(1))
        .execute(database.pool())
        .await
        .expect("the receipt time is fixed");

    let (_, posts) = get_as(database, OWNER, "/posts").await;
    check_example("posts.json", &posts, run_id);
    let source_id = posts["items"][0]["source_id"].as_str().expect("an id");
    let (_, post) = get_as(database, OWNER, &format!("/posts/{source_id}")).await;
    check_example("post.json", &post, run_id);
    let (_, exports) = get_as(database, OWNER, "/data-exports").await;
    check_example("data-exports.json", &exports, run_id);
    let (_, export) = get_as(database, OWNER, &format!("/data-exports/{run_id}")).await;
    check_example("data-export.json", &export, run_id);

    drop(importer);
    test.cleanup().await.expect("cleanup must drop");
}

/// The capture command of the bus is the one way in.
#[tokio::test]
async fn a_capture_has_no_http_route() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let request = Request::builder()
        .method("POST")
        .uri("/v1/captures")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .expect("the request builds");
    let response = ratatoskr_instagram_archive_service::product_router(test.database.clone())
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    test.cleanup().await.expect("cleanup drops the database");
}
