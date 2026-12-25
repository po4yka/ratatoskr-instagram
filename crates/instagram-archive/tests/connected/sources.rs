//! One post is one source, whether the owner captured it, published it, or both.

use ratatoskr_instagram_archive::capture::{CaptureRequest, ClientSource};
use ratatoskr_instagram_archive::privacy_deletion::{
    DeletionRequest, DeletionStore, DeletionTarget,
};
use ratatoskr_instagram_archive::test_support::own_post;
use ratatoskr_instagram_archive::{
    BROWSER_CAPTURE_CONSUMER, BrowserCaptureHandler, StatedText, source_identity,
};
use ratatoskr_service_runtime::{Disposition, InboxProcessor, Incoming, Processor as _};
use ratatoskr_social_contracts::RemovalReason;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{Lane, START, USER, hours};

const LINK: &str = "https://www.instagram.com/p/Own1/";
const REEL: &str = "https://www.instagram.com/reel/Own1/";

fn own1(caption: Option<&str>) -> Vec<Value> {
    vec![own_post("Own1", "2026-08-01T10:00:00+0000", caption)]
}

impl Lane {
    async fn capture(&self, url: &str, text: Option<&str>, at: OffsetDateTime) -> Uuid {
        let submission = self
            .test
            .database
            .submit_capture(&CaptureRequest {
                user_ref: USER,
                url: url.to_owned(),
                captured_at: at,
                issued_at: at,
                client_source: if text.is_some() {
                    ClientSource::BrowserExtension
                } else {
                    ClientSource::SentLink
                },
                text: text.and_then(StatedText::new),
                note: None,
                client_idempotency_key: None,
            })
            .await
            .expect("the capture stores");
        submission.record().capture_id
    }

    async fn read(&self) -> Value {
        let post = self
            .test
            .database
            .post(USER, source_identity(USER, LINK))
            .await
            .expect("the query answers")
            .expect("the post exists");
        serde_json::to_value(post).expect("the post serializes")
    }
}

#[test]
fn every_form_of_a_link_is_one_source() {
    assert_eq!(source_identity(USER, LINK), source_identity(USER, REEL));
    assert_ne!(
        source_identity(USER, LINK),
        source_identity(USER, "https://www.instagram.com/p/own1/")
    );
}

#[tokio::test]
async fn a_second_capture_by_another_form_of_the_link_is_the_same_capture() {
    let lane = Lane::new().await;
    let first = lane.capture(LINK, None, START).await;
    let second = lane.capture(REEL, Some("read"), START + hours(1)).await;
    assert_eq!(first, second);
    assert_eq!(lane.captured().await.len(), 1);
    assert_eq!(lane.updated().await.len(), 1);
    lane.end().await;
}

#[tokio::test]
async fn a_captured_own_post_keeps_its_capture_and_gets_the_text_of_meta() {
    let lane = Lane::connected().await;
    lane.capture(REEL, Some("read from the page"), START).await;
    lane.meta.set_posts(own1(Some("stated by Meta")));
    lane.pass(START + hours(1)).await;

    let (captured, updated) = (lane.captured().await, lane.updated().await);
    assert_eq!((captured.len(), updated.len()), (1, 1));
    assert_eq!(
        captured[0]["social_source_id"],
        updated[0]["social_source_id"]
    );
    assert_eq!(updated[0]["text"], "stated by Meta");
    assert_eq!(updated[0]["acquisition"], "official_api");
    assert_eq!(updated[0]["published_at"], "2026-08-01T10:00:00Z");
    assert_eq!(lane.count("captures").await, 1);
    assert_eq!(lane.count("library_posts").await, 1);
    let post = lane.read().await;
    assert_eq!(post["text"], "stated by Meta");
    assert_eq!(post["acquisition"]["method"], "official_api");

    // A later capture does not bring the text of the page back.
    lane.capture(LINK, Some("read from the page"), START + hours(2))
        .await;
    let updated = lane.updated().await;
    assert_eq!(updated.len(), 2);
    assert_eq!(updated[1]["text"], "stated by Meta");
    assert_eq!(updated[0]["content_digest"], updated[1]["content_digest"]);
    lane.end().await;
}

#[tokio::test]
async fn the_text_of_the_page_stays_when_meta_states_no_caption() {
    let lane = Lane::connected().await;
    lane.capture(LINK, Some("read from the page"), START).await;
    lane.meta.set_posts(own1(None));
    lane.pass(START + hours(1)).await;
    let updated = lane.updated().await;
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["text"], "read from the page");
    assert_eq!(updated[0]["acquisition"], "browser_extension");
    assert_eq!(updated[0]["saved_authority"], "explicit_user_capture");
    assert_eq!(lane.read().await["text"], "read from the page");
    lane.end().await;
}

#[tokio::test]
async fn an_own_post_reads_like_any_other_post() {
    let lane = Lane::connected().await;
    let mut reel = own1(Some("stated by Meta"));
    reel[0]["media_product_type"] = json!("REELS");
    lane.meta.set_posts(reel);
    lane.pass(START).await;
    let post = lane.read().await;
    assert_eq!(
        post,
        json!({
            "source_id": source_identity(USER, LINK),
            "permalink": LINK,
            "author": null,
            "collected_at": "2026-08-01T10:00:00Z",
            "media": [{"type": "reel", "archived": false}],
            "acquisition": {
                "method": "official_api",
                "saved_authority": "authoritative_platform_state",
                "data_export_id": null
            },
            "availability": {"state": "available", "observed_at": "2026-09-01T08:00:00Z"},
            "text": "stated by Meta"
        })
    );
    // A capture later adds no second row, and does not move the row in the list.
    lane.capture(LINK, None, START + hours(1)).await;
    assert_eq!(lane.count("library_posts").await, 1);
    assert_eq!(lane.read().await["collected_at"], "2026-08-01T10:00:00Z");
    lane.end().await;
}

#[tokio::test]
async fn a_link_of_an_own_post_hands_its_operation_to_the_analysis() {
    let lane = Lane::connected().await;
    let mut both = own1(Some("stated by Meta"));
    both.insert(0, own_post("Newer", "2026-08-02T10:00:00+0000", None));
    lane.meta.set_posts(both);
    lane.pass_with(1, START).await;

    let operation_id = "01991000-0000-7000-8000-000000000201";
    let command = json!({
        "command_id": "01991000-0000-7000-8000-000000000101",
        "command_type": "social.capture.requested.v1",
        "issued_at": "2026-09-01T09:00:00Z",
        "producer": "ratatoskr-platform",
        "aggregate_id": format!("operation:{operation_id}"),
        "correlation_id": format!("operation:{operation_id}"),
        "tenant_id": format!("user:{USER}"),
        "schema_version": 1,
        "payload": {
            "operation_id": operation_id,
            "idempotency_key": {"algorithm": "sha256", "hex": "a".repeat(64)},
            "original_permalink": LINK,
            "captured_at": "2026-09-01T09:00:00Z",
            "provider": "instagram",
            "acquisition": "sent_link",
            "saved_authority": "explicit_user_capture"
        }
    });
    let disposition = InboxProcessor::new(
        lane.test.database.pool().clone(),
        lane.test.database.inbox().expect("the inbox"),
        BROWSER_CAPTURE_CONSUMER,
        BrowserCaptureHandler,
    )
    .process(&Incoming::new(
        "cmd.instagram.capture.requested.v1",
        serde_json::to_vec(&command).expect("JSON"),
    ))
    .await;
    assert_eq!(disposition, Disposition::Done);

    let facts = lane.facts("evt.social.source.captured.v1").await;
    assert_eq!(facts.len(), 2);
    assert_eq!(facts[1]["payload"]["operation_id"], operation_id);
    assert_eq!(facts[1]["payload"]["source"]["text"], "stated by Meta");
    let reports = lane.facts("evt.platform.operation.reported.v1").await;
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["payload"]["status"], "running");
    // The capture published the post, so the pass does not do it again.
    assert_eq!(lane.pass(START + hours(1)).await.published, 0);
    lane.end().await;
}

#[tokio::test]
async fn a_source_that_the_owner_removed_does_not_come_back_with_a_pass() {
    let lane = Lane::connected().await;
    let capture = lane.capture(LINK, None, START).await;
    lane.meta.set_posts(own1(Some("stated by Meta")));
    lane.pass(START).await;
    lane.test
        .database
        .tombstone_capture(capture, RemovalReason::UserRequested, START + hours(1))
        .await
        .expect("the source is removed");
    assert_eq!(lane.facts("evt.social.source.removed.v1").await.len(), 1);
    assert_eq!(lane.count("own_posts").await, 0);
    assert_eq!(lane.captured().await.len() + lane.updated().await.len(), 0);
    lane.pass(START + hours(2)).await;
    assert_eq!(lane.count("own_posts").await, 0);
    assert_eq!(lane.captured().await.len(), 0);

    // A new capture is a new decision of the owner.
    lane.capture(LINK, None, START + hours(3)).await;
    lane.pass(START + hours(4)).await;
    assert_eq!(lane.updated().await[0]["text"], "stated by Meta");
    lane.end().await;
}

#[tokio::test]
async fn deleting_a_capture_deletes_what_meta_stated_about_the_post() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(own1(Some("stated by Meta")));
    lane.pass(START).await;
    let capture = lane.capture(LINK, None, START + hours(1)).await;
    DeletionStore::new(&lane.test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: USER,
            target: DeletionTarget::Capture(capture),
        })
        .await
        .expect("the capture is deleted");
    for table in ["captures", "own_posts", "library_posts"] {
        assert_eq!(lane.count(table).await, 0, "{table}");
    }
    // Only the removal is left in the outbox.
    assert_eq!(lane.count("outbox").await, 1);
    lane.pass(START + hours(2)).await;
    assert_eq!(lane.count("own_posts").await, 0);
    lane.end().await;
}

#[tokio::test]
async fn deleting_the_connection_removes_its_posts_but_no_capture() {
    let lane = Lane::connected().await;
    let mut both = own1(Some("stated by Meta"));
    both.push(own_post("Own2", "2026-07-01T10:00:00+0000", Some("two")));
    lane.meta.set_posts(both);
    lane.capture(LINK, Some("read from the page"), START).await;
    lane.pass(START).await;
    let account_id: Uuid = sqlx::query_scalar("select account_id from instagram_archive.accounts")
        .fetch_one(lane.test.database.pool())
        .await
        .expect("one account");
    DeletionStore::new(&lane.test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: USER,
            target: DeletionTarget::Connection(account_id),
        })
        .await
        .expect("the connection is deleted");
    for table in [
        "accounts",
        "credentials",
        "account_credential_audit",
        "own_posts",
    ] {
        assert_eq!(lane.count(table).await, 0, "{table}");
    }
    let removed = lane.facts("evt.social.source.removed.v1").await;
    assert_eq!(removed.len(), 1);
    assert_eq!(
        removed[0]["payload"]["social_source_id"],
        source_identity(USER, "https://www.instagram.com/p/Own2/").to_string()
    );
    // What Meta said about the captured post is gone, so its fact is the one of the capture again.
    let updated = lane.updated().await;
    assert_eq!(
        updated.last().expect("a fact")["text"],
        "read from the page"
    );
    assert_eq!(lane.read().await["text"], "read from the page");

    // The owner can connect again, and the posts come back.
    lane.connect(USER).await.expect("the account connects");
    lane.pass(START + hours(1)).await;
    assert_eq!(lane.count("own_posts").await, 2);
    lane.end().await;
}
