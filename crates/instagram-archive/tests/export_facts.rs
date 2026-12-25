//! What an import publishes: the facts in portions, and the end of the operation.

#![expect(
    clippy::expect_used,
    reason = "synthetic archives and disposable databases fail immediately on broken setup"
)]

use std::convert::Infallible;
use std::path::PathBuf;

use futures_util::stream;
use ratatoskr_event_envelope::EventEnvelope;
use ratatoskr_instagram_archive::Config;
use ratatoskr_instagram_archive::data_export::{
    DataExportStore, DataExportWorker, Delivery, ReceiptError, ReceiptOutcome,
};
use ratatoskr_instagram_archive::publishing::{export_source_identity, snapshot_content_digest};
use ratatoskr_instagram_archive::test_support::{TestDatabase, data_export_zip, delivery};
use ratatoskr_operation_contracts::{OperationReported, OperationStatus};
use ratatoskr_social_contracts::{
    AcquisitionMethod, PostText, SavedAuthority, SocialSourceSnapshot,
};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use zip::CompressionMethod;

const OWNER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a5b);
const OTHER: Uuid = Uuid::from_u128(0x018f_1a2b_3c4d_7e6f_8a9b_0c1d_2e3f_4a6c);
const SAVED_AT: i64 = 1_700_000_000;

struct Lane {
    test: TestDatabase,
    root: PathBuf,
    store: DataExportStore,
    worker: DataExportWorker,
}

impl Lane {
    async fn new() -> Self {
        let test = TestDatabase::create().await.expect("a test database");
        let root = std::env::temp_dir().join(format!("instagram-export-facts-{}", Uuid::now_v7()));
        let path = |name: &str| root.join(name).display().to_string();
        let config = Config::from_environment([
            (
                "RATATOSKR__BUS__URL".to_owned(),
                "nats://127.0.0.1:4222".to_owned(),
            ),
            (
                "RATATOSKR__DATA_EXPORT__ENABLED".to_owned(),
                "true".to_owned(),
            ),
            (
                "RATATOSKR__DATA_EXPORT__BLOB_ROOT".to_owned(),
                path("blobs"),
            ),
            (
                "RATATOSKR__DATA_EXPORT__STAGING_ROOT".to_owned(),
                path("staging"),
            ),
        ])
        .expect("a valid configuration")
        .data_export;
        let store = DataExportStore::new(&test.database, &config).expect("a store");
        let worker = DataExportWorker::new(&test.database, &config).expect("a worker");
        Self {
            test,
            root,
            store,
            worker,
        }
    }

    async fn deliver(
        &self,
        delivery: &Delivery,
        archive: &[u8],
    ) -> Result<ReceiptOutcome, ReceiptError> {
        let body = stream::iter([Ok::<Vec<u8>, Infallible>(archive.to_vec())]);
        self.store.receive(delivery, body).await
    }

    /// Imports `archive` and returns the run and the operation.
    async fn import(&self, owner: Uuid, archive: &[u8]) -> (Uuid, Uuid) {
        let delivery = delivery(owner, archive);
        let outcome = self.deliver(&delivery, archive).await.expect("a receipt");
        self.worker.run_once().await.expect("a worker pass");
        (outcome.receipt().run_id, delivery.operation_id)
    }

    async fn envelopes(&self, subject: &str) -> Vec<EventEnvelope> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "select payload from instagram_archive.outbox where subject like $1 order by position",
        )
        .bind(subject)
        .fetch_all(self.test.database.pool())
        .await
        .expect("the outbox reads");
        rows.iter()
            .map(|row| EventEnvelope::from_json(row.to_string().as_bytes()).expect("an envelope"))
            .collect()
    }

    /// The kind and the snapshot of every queued fact.
    async fn facts(&self) -> Vec<(String, SocialSourceSnapshot)> {
        self.envelopes("evt.social.source.%")
            .await
            .into_iter()
            .map(|envelope| {
                let source = envelope.payload.get("source").expect("a source").clone();
                (
                    envelope.event_type.to_string(),
                    serde_json::from_value(source).expect("a snapshot"),
                )
            })
            .collect()
    }

    async fn reports(&self, operation: Uuid) -> Vec<OperationReported> {
        self.envelopes("evt.platform.operation.reported.v1")
            .await
            .into_iter()
            .map(|envelope| {
                assert_eq!(
                    envelope.tenant_id.as_ref().map(ToString::to_string),
                    Some(format!("user:{OWNER}"))
                );
                serde_json::from_value(Value::Object(envelope.payload)).expect("a report")
            })
            .filter(|report: &OperationReported| report.operation_id.0 == operation)
            .collect()
    }

    async fn done(self) {
        let _ = std::fs::remove_dir_all(&self.root);
        self.test.cleanup().await.expect("cleanup");
    }
}

/// An export with `(shortcode, seconds, caption label, caption)` for each post.
fn export(posts: &[(&str, i64, &str, &str)]) -> Vec<u8> {
    let entries = posts
        .iter()
        .map(|(shortcode, seconds, label, caption)| {
            let link = format!("https://www.instagram.com/p/{shortcode}/");
            json!({"timestamp": SAVED_AT + seconds, "label_values": [
                {"label": "URL", "value": link, "href": link},
                {"label": label, "value": caption}]})
        })
        .collect::<Value>();
    zip(
        "your_instagram_activity/saved/saved_posts.json",
        &entries.to_string(),
    )
}

fn zip(path: &str, body: &str) -> Vec<u8> {
    data_export_zip(&[(path, body.as_bytes())], CompressionMethod::Deflated).expect("a ZIP")
}

/// The one item of `items`.
fn only<T: std::fmt::Debug>(items: &[T]) -> &T {
    assert_eq!(items.len(), 1, "{items:?}");
    items.first().expect("one item")
}

fn texts(facts: &[(String, SocialSourceSnapshot)]) -> Vec<Option<&str>> {
    facts
        .iter()
        .map(|(_, source)| source.text.as_ref().map(PostText::as_str))
        .collect()
}

#[tokio::test]
async fn an_import_goes_to_analysis_in_portions_and_the_newest_posts_go_first() {
    let lane = Lane::new().await;
    let archive = export(&[
        ("P1", 1, "Caption", "one"),
        ("P3", 3, "Caption", "three"),
        ("P2", 2, "Caption", "two"),
    ]);
    lane.import(OWNER, &archive).await;
    lane.import(OTHER, &export(&[("P9", 9, "Caption", "nine")]))
        .await;
    assert!(lane.facts().await.is_empty(), "an import itself sends none");

    let now = OffsetDateTime::UNIX_EPOCH;
    let publish = async |at| lane.store.publish_portion(2, at).await.expect("a portion");
    assert_eq!(publish(now).await, 3, "two of one owner, one of the other");
    assert_eq!(publish(now + Duration::minutes(59)).await, 0);
    let facts = lane.facts().await;
    let mut sent = texts(&facts);
    sent.sort_unstable();
    assert_eq!(sent, [Some("nine"), Some("three"), Some("two")]);
    for (kind, source) in &facts {
        assert_eq!(kind, "social.source.captured.v1");
        assert_eq!(source.acquisition, AcquisitionMethod::DataExport);
        assert_eq!(source.saved_authority, SavedAuthority::ExportObservation);
        assert_eq!(source.content_digest, snapshot_content_digest(source));
        assert!(source.raw_blob.is_some());
    }
    assert_eq!(publish(now + Duration::minutes(61)).await, 1);
    assert_eq!(texts(&lane.facts().await).last(), Some(&Some("one")));
    assert_eq!(publish(now + Duration::hours(9)).await, 0, "nothing is due");
    lane.done().await;
}

#[tokio::test]
async fn the_newest_text_wins_and_a_missing_text_erases_none() {
    let lane = Lane::new().await;
    let id = export_source_identity(OWNER, "P1");
    let mut hour = OffsetDateTime::UNIX_EPOCH;
    let mut sent = Vec::new();
    for (seconds, label, caption, shown) in [
        (0, "Caption", "one", "one"),
        (5, "Caption", "one", "one"),
        (0, "Bijschrift", "een", "one"),
        (0, "Caption", "two", "two"),
        (1, "Caption", "one", "one"),
    ] {
        lane.import(OWNER, &export(&[("P1", seconds, label, caption)]))
            .await;
        hour += Duration::hours(2);
        sent.push(
            lane.store
                .publish_portion(20, hour)
                .await
                .expect("a portion"),
        );
        let post = lane.test.database.post(OWNER, id).await.expect("a query");
        let post = post.expect("the post is listed");
        assert_eq!(post.text.as_deref(), Some(shown));
        assert_eq!(post.facts.acquisition.method, "data_export");
        assert_eq!(post.facts.availability.state, "unknown");
    }
    assert_eq!(sent, [1, 0, 0, 1, 1], "only another text is another fact");
    let facts = lane.facts().await;
    assert_eq!(texts(&facts), [Some("one"), Some("two"), Some("one")]);
    let kinds: Vec<&str> = facts.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "social.source.captured.v1",
            "social.source.updated.v1",
            "social.source.updated.v1"
        ]
    );
    let page = lane.test.database.posts_page(OWNER, None, 5).await;
    let page = page.expect("a page");
    assert_eq!(
        page.items.first().and_then(|post| post.excerpt.as_deref()),
        Some("one")
    );
    lane.done().await;
}

#[tokio::test]
async fn every_operation_gets_one_end_that_names_the_data_export() {
    let lane = Lane::new().await;
    let archive = export(&[("P1", 0, "Bijschrift", "een")]);
    let first = delivery(OWNER, &archive);
    lane.deliver(&first, &archive).await.expect("a receipt");
    assert_eq!(lane.reports(first.operation_id).await, []);
    lane.worker.run_once().await.expect("a worker pass");

    let again = delivery(OWNER, &archive);
    let outcome = lane.deliver(&again, &archive).await.expect("a receipt");
    assert!(matches!(outcome, ReceiptOutcome::Replayed(_)));
    lane.deliver(&first, &archive).await.expect("a repeat");
    for operation in [first.operation_id, again.operation_id] {
        let reports = lane.reports(operation).await;
        let report = only(&reports);
        assert_eq!(report.status, OperationStatus::Succeeded);
        let result = only(&report.results);
        assert_eq!(result.result_kind.as_str(), "social_export.import");
        assert_eq!(
            result.target.to_string(),
            format!("data_export:{}", outcome.receipt().run_id)
        );
        let codes: Vec<&str> = report
            .warnings
            .iter()
            .map(|warning| warning.code.as_str())
            .collect();
        assert_eq!(codes, ["social_export.texts_not_read"]);
    }
    lane.done().await;
}

#[tokio::test]
async fn a_failed_import_tells_the_user_what_to_do() {
    let lane = Lane::new().await;
    for (archive, code, advice) in [
        (
            zip("your_instagram_activity/saved/saved_posts.html", "page"),
            "social_export.html_format",
            "JSON",
        ),
        (
            zip("your_instagram_activity/likes/liked_posts.json", "[]"),
            "social_export.saved_posts_missing",
            "Saved",
        ),
        (b"no ZIP".to_vec(), "social_export.damaged", "again"),
        (
            zip("saved/saved_posts.json", "{}"),
            "social_export.unsupported",
            "JSON",
        ),
    ] {
        let (_, operation) = lane.import(OWNER, &archive).await;
        let reports = lane.reports(operation).await;
        let report = only(&reports);
        assert_eq!(report.status, OperationStatus::Failed);
        let error = report.error.as_ref().expect("an error");
        assert_eq!(error.code.as_str(), code);
        assert!(error.message.as_str().contains(advice), "{error:?}");
        assert!(!error.retryable);
    }
    lane.done().await;
}

#[tokio::test]
async fn an_operation_delivers_one_archive_and_the_bytes_must_be_the_stated_ones() {
    let lane = Lane::new().await;
    let archive = export(&[("P1", 0, "Caption", "one")]);
    let other = export(&[("P2", 0, "Caption", "two")]);
    let first = delivery(OWNER, &archive);
    lane.deliver(&first, &archive).await.expect("a receipt");
    for owner in [OWNER, OTHER] {
        let second_archive = Delivery {
            operation_id: first.operation_id,
            ..delivery(owner, &other)
        };
        let refused = lane.deliver(&second_archive, &other).await;
        assert!(
            matches!(refused, Err(ReceiptError::OperationConflict)),
            "{refused:?}"
        );
    }
    for stated in [
        delivery(OWNER, &other),
        Delivery {
            byte_size: 1,
            ..delivery(OWNER, &archive)
        },
        Delivery {
            byte_size: archive.len() as u64 + 1,
            ..delivery(OWNER, &archive)
        },
    ] {
        let refused = lane.deliver(&stated, &archive).await;
        assert!(
            matches!(refused, Err(ReceiptError::ClaimMismatch)),
            "{refused:?}"
        );
    }
    let runs: i64 = sqlx::query_scalar("select count(*) from instagram_archive.import_runs")
        .fetch_one(lane.test.database.pool())
        .await
        .expect("a count");
    assert_eq!(runs, 1);
    lane.done().await;
}

#[tokio::test]
async fn a_run_that_can_never_finish_ends_its_operation_and_stops_no_other() {
    let lane = Lane::new().await;
    let broken = export(&[("P1", 0, "Caption", "one")]);
    let first = delivery(OWNER, &broken);
    let outcome = lane.deliver(&first, &broken).await.expect("a receipt");
    sqlx::query(
        "update instagram_archive.export_snapshots set archive_blob_ref = 'no reference'
         where snapshot_id = (select snapshot_id from instagram_archive.import_runs
                              where run_id = $1)",
    )
    .bind(outcome.receipt().run_id)
    .execute(lane.test.database.pool())
    .await
    .expect("the evidence is damaged");
    let (_, second) = lane
        .import(OWNER, &export(&[("P2", 0, "Caption", "two")]))
        .await;
    let status = async |operation| {
        let reports = lane.reports(operation).await;
        reports
            .iter()
            .map(|report| report.status)
            .collect::<Vec<_>>()
    };
    assert_eq!(status(first.operation_id).await, [OperationStatus::Failed]);
    assert_eq!(status(second).await, [OperationStatus::Succeeded]);
    lane.done().await;
}
