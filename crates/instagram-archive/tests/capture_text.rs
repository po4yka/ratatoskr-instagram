//! What a capture command leaves behind: the text of the owner, one fact and one report.

#![allow(
    clippy::expect_used,
    reason = "the disposable database assertions are the integration contract"
)]

#[path = "capture_text/recapture.rs"]
mod recapture;

use ratatoskr_instagram_archive::source_identity;
use ratatoskr_instagram_archive::test_support::TestDatabase;
use ratatoskr_instagram_archive::{BROWSER_CAPTURE_CONSUMER, BrowserCaptureHandler};
use ratatoskr_service_runtime::{Disposition, InboxProcessor, Incoming, Processor as _};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

const USER_ID: &str = "01991000-0000-7000-8000-000000000003";
const PERMALINK: &str = "https://www.instagram.com/p/Capture123/";

fn command(sequence: u8, permalink: &str) -> Vec<u8> {
    command_at(
        sequence,
        permalink,
        "2026-08-27T11:59:00Z",
        "2026-08-27T12:00:00Z",
    )
}

/// A command with the time by the clock of the browser, and the time at which Platform issued it.
fn command_at(sequence: u8, permalink: &str, captured_at: &str, issued_at: &str) -> Vec<u8> {
    build(sequence, permalink, captured_at, issued_at, &json!({}))
}

/// A command of the extension with the text of the open post. Platform issued it `sequence` minutes
/// after noon.
fn with_text(sequence: u8, text: &str, captured_at: &str) -> Vec<u8> {
    let issued_at = format!("2026-08-27T12:{sequence:02}:00Z");
    issued_with_text(sequence, text, captured_at, &issued_at)
}

fn issued_with_text(sequence: u8, text: &str, captured_at: &str, issued_at: &str) -> Vec<u8> {
    build(
        sequence,
        PERMALINK,
        captured_at,
        issued_at,
        &json!({ "text": text }),
    )
}

/// A command whose payload has the members of `more` too.
fn build(
    sequence: u8,
    permalink: &str,
    captured_at: &str,
    issued_at: &str,
    more: &Value,
) -> Vec<u8> {
    let command_id = format!("01991000-0000-7000-8000-0000000001{sequence:02}");
    let operation_id = format!("01991000-0000-7000-8000-0000000002{sequence:02}");
    let mut command = json!({
        "command_id": command_id,
        "command_type": "social.capture.requested.v1",
        "issued_at": issued_at,
        "producer": "ratatoskr-platform",
        "aggregate_id": format!("operation:{operation_id}"),
        "correlation_id": format!("operation:{operation_id}"),
        "tenant_id": format!("user:{USER_ID}"),
        "schema_version": 1,
        "payload": {
            "operation_id": operation_id,
            "idempotency_key": {
                "algorithm": "sha256",
                "hex": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            },
            "original_permalink": permalink,
            "captured_at": captured_at,
            "provider": "instagram",
            "acquisition": "browser_extension",
            "saved_authority": "explicit_user_capture"
        }
    });
    let payload = command
        .get_mut("payload")
        .and_then(Value::as_object_mut)
        .expect("the payload is an object");
    for (key, value) in more.as_object().expect("the members are an object") {
        payload.insert(key.clone(), value.clone());
    }
    serde_json::to_vec(&command).expect("the fixed command serializes")
}

async fn ingest(test: &TestDatabase, sequence: u8) {
    deliver(test, command(sequence, PERMALINK)).await;
}

async fn deliver(test: &TestDatabase, command: Vec<u8>) {
    assert_eq!(process(test, command).await, Disposition::Done);
}

async fn process(test: &TestDatabase, command: Vec<u8>) -> Disposition {
    let processor = InboxProcessor::new(
        test.database.pool().clone(),
        test.database.inbox().expect("the inbox"),
        BROWSER_CAPTURE_CONSUMER,
        BrowserCaptureHandler,
    );
    let message = Incoming::new("cmd.instagram.capture.requested.v1", command);
    processor.process(&message).await
}

/// Every envelope under a subject, oldest first.
async fn envelopes(test: &TestDatabase, subject: &str) -> Vec<Value> {
    sqlx::query_scalar(
        "select payload from instagram_archive.outbox where subject like $1 order by position",
    )
    .bind(subject)
    .fetch_all(test.database.pool())
    .await
    .expect("the outbox is readable")
}

/// Every operation report, oldest first.
async fn reports(test: &TestDatabase) -> Vec<Value> {
    envelopes(test, "evt.platform.operation.reported.v1").await
}

/// Every captured and updated fact, oldest first.
async fn facts(test: &TestDatabase) -> Vec<Value> {
    let mut facts = envelopes(test, "evt.social.source.%").await;
    facts.retain(|fact| fact.get("event_type") != Some(&json!("social.source.removed.v1")));
    facts
}

async fn fact_count(test: &TestDatabase, event_type: &str) -> usize {
    envelopes(test, &format!("evt.{event_type}")).await.len()
}

/// The statuses that the operation of one command was reported with.
async fn ends(test: &TestDatabase, sequence: u8) -> Vec<String> {
    let operation = json!(format!("01991000-0000-7000-8000-0000000002{sequence:02}"));
    reports(test)
        .await
        .iter()
        .filter(|report| report.pointer("/payload/operation_id") == Some(&operation))
        .filter_map(|report| report.pointer("/payload/status"))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// What a fact says: its type, its text, its time, and the operation that it hands over.
fn said(fact: &Value) -> (&str, Option<&str>, &str, Option<&str>) {
    let member = |path: &str| fact.pointer(path).and_then(Value::as_str);
    (
        member("/event_type").expect("a type"),
        member("/payload/source/text"),
        member("/payload/source/captured_at").expect("a time"),
        member("/payload/operation_id"),
    )
}

fn digest(fact: &Value) -> Option<&Value> {
    fact.pointer("/payload/source/content_digest")
}

const FIRST: Option<&str> = Some("01991000-0000-7000-8000-000000000201");
const SECOND: Option<&str> = Some("01991000-0000-7000-8000-000000000202");
const THIRD: Option<&str> = Some("01991000-0000-7000-8000-000000000203");
const CAPTURED: &str = "social.source.captured.v1";
const UPDATED: &str = "social.source.updated.v1";

async fn capture_status(test: &TestDatabase) -> String {
    sqlx::query_scalar("select status from instagram_archive.captures")
        .fetch_one(test.database.pool())
        .await
        .expect("the capture is readable")
}

async fn cleanup(test: TestDatabase) {
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn a_capture_with_a_text_hands_the_operation_over() {
    let test = TestDatabase::create().await.expect("a disposable database");
    deliver(
        &test,
        with_text(1, "A synthetic caption", "2026-08-27T11:59:00Z"),
    )
    .await;

    let facts = facts(&test).await;
    let all: Vec<_> = facts.iter().map(said).collect();
    assert_eq!(
        all,
        [(
            CAPTURED,
            Some("A synthetic caption"),
            "2026-08-27T11:59:00Z",
            FIRST
        )]
    );
    let source = &facts[0]["payload"]["source"];
    assert_eq!(source["acquisition"], "browser_extension");
    assert_eq!(source["saved_authority"], "explicit_user_capture");
    assert_eq!(source["upstream_availability"], "available");
    assert_eq!(source.get("raw_blob"), None, "no provider answered");

    let reports = reports(&test).await;
    assert_eq!(reports.len(), 1, "Knowledge ends the operation");
    let report = &reports[0];
    assert_eq!(report["tenant_id"], format!("user:{USER_ID}"));
    assert_eq!(report["payload"]["status"], "running");
    assert_eq!(report["payload"]["stage"], "analysis");
    let identity = source_identity(Uuid::parse_str(USER_ID).expect("fixed user"), PERMALINK);
    let result = &report["payload"]["results"][0];
    assert_eq!(result["result_kind"], "social.post");
    assert_eq!(result["target"], format!("social_source:{identity}"));
    cleanup(test).await;
}

#[tokio::test]
async fn a_link_without_a_text_ends_at_once() {
    for more in [
        json!({}),
        json!({ "text": " \n\t\u{a0} " }),
        json!({ "acquisition": "sent_link" }),
        // Only the extension reads a post, so a text from anywhere else is not one.
        json!({ "acquisition": "sent_link", "text": "a text from elsewhere" }),
    ] {
        let test = TestDatabase::create().await.expect("a disposable database");
        let captured_at = "2026-08-27T11:59:00Z";
        deliver(
            &test,
            build(1, PERMALINK, captured_at, "2026-08-27T12:00:00Z", &more),
        )
        .await;

        let written = facts(&test).await;
        let all: Vec<_> = written.iter().map(said).collect();
        assert_eq!(all, [(CAPTURED, None, captured_at, None)], "{more}");
        let reports = reports(&test).await;
        assert_eq!(reports.len(), 1, "{more}");
        let payload = &reports[0]["payload"];
        assert_eq!(payload["status"], "succeeded", "{more}");
        assert_eq!(payload["stage"], "capture_preserved");
        assert_eq!(payload["results"][0]["result_kind"], "social.post");

        // A second link changes nothing and says nothing new.
        deliver(&test, command(2, PERMALINK)).await;
        assert_eq!(fact_count(&test, "social.source.%").await, 1, "{more}");
        assert_eq!(ends(&test, 2).await, ["succeeded"]);
        cleanup(test).await;
    }
}

#[tokio::test]
async fn the_same_text_again_hands_the_new_operation_over_with_the_same_digest() {
    let test = TestDatabase::create().await.expect("a disposable database");
    deliver(&test, with_text(1, "one text", "2026-08-27T11:59:00Z")).await;
    deliver(&test, with_text(2, "one text", "2026-08-27T12:30:00Z")).await;

    let facts = facts(&test).await;
    let all: Vec<_> = facts.iter().map(said).collect();
    assert_eq!(
        all,
        [
            (CAPTURED, Some("one text"), "2026-08-27T11:59:00Z", FIRST),
            (UPDATED, Some("one text"), "2026-08-27T12:30:00Z", SECOND),
        ]
    );
    assert_eq!(digest(&facts[0]), digest(&facts[1]));
    assert_ne!(facts[0]["event_id"], facts[1]["event_id"]);
    assert_eq!(ends(&test, 2).await, ["running"]);
    cleanup(test).await;
}

/// The text of the one post, as the read route shows it, and the time beside it.
async fn shown(test: &TestDatabase) -> (Option<String>, Option<String>) {
    let owner = Uuid::parse_str(USER_ID).expect("a fixed owner");
    let post = test
        .database
        .post(owner, source_identity(owner, PERMALINK))
        .await
        .expect("the archive answers")
        .expect("the post is listed");
    let observed_at = post.facts.availability.observed_at;
    (
        post.text,
        observed_at.map(ratatoskr_identifiers::WireTimestamp::to_wire),
    )
}

#[tokio::test]
async fn a_clock_that_is_ahead_does_not_hide_a_later_text() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let ahead = "2026-08-28T12:01:00Z";
    deliver(&test, with_text(1, "the first text", ahead)).await;
    let right = "2026-08-27T12:02:00Z";
    deliver(&test, with_text(2, "the edited text", right)).await;

    let facts = facts(&test).await;
    let all: Vec<_> = facts.iter().map(said).collect();
    assert_eq!(
        all,
        [
            (CAPTURED, Some("the first text"), ahead, FIRST),
            (UPDATED, Some("the edited text"), right, SECOND),
        ]
    );
    assert_ne!(digest(&facts[0]), digest(&facts[1]));
    assert_eq!(
        shown(&test).await,
        (Some("the edited text".to_owned()), Some(right.to_owned()))
    );
    cleanup(test).await;
}

/// The list has the order in which Platform accepted the posts, not the one of the clocks.
#[tokio::test]
async fn a_clock_that_is_ahead_does_not_hold_its_post_at_the_top() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let ahead = "2026-08-28T12:01:00Z";
    deliver(&test, with_text(1, "one", ahead)).await;
    let other = "https://www.instagram.com/p/Another456/";
    let right = "2026-08-27T12:01:59Z";
    let two = json!({ "text": "two" });
    let second = build(2, other, right, "2026-08-27T12:02:00Z", &two);
    deliver(&test, second).await;
    // The same link again does not move its post.
    deliver(&test, with_text(3, "one", ahead)).await;

    let owner = Uuid::parse_str(USER_ID).expect("a fixed owner");
    let page = test.database.posts_page(owner, None, 5).await;
    let items = page.expect("the archive answers").items;
    let listed: Vec<_> = items
        .iter()
        .map(|post| {
            let seen = post.facts.availability.observed_at;
            (
                post.facts.permalink.as_str(),
                post.facts.collected_at.to_wire(),
                seen.map(ratatoskr_identifiers::WireTimestamp::to_wire),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (
                other,
                "2026-08-27T12:02:00Z".to_owned(),
                Some(right.to_owned())
            ),
            (
                PERMALINK,
                "2026-08-27T12:01:00Z".to_owned(),
                Some(ahead.to_owned())
            ),
        ]
    );
    cleanup(test).await;
}

#[tokio::test]
async fn an_older_command_that_arrives_late_is_history() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let at = "2026-08-27T12:02:00Z";
    deliver(&test, with_text(2, "the newer text", at)).await;
    // By the clock of its browser it is the newer one.
    let late = with_text(1, "a text that waited", "2026-08-27T13:00:00Z");
    deliver(&test, late).await;

    let last = facts(&test).await.pop().expect("a fact");
    assert_eq!(said(&last), (UPDATED, Some("the newer text"), at, FIRST));
    assert_eq!(shown(&test).await.0.as_deref(), Some("the newer text"));
    let kept: Vec<String> =
        sqlx::query_scalar("select body from instagram_archive.capture_texts order by body")
            .fetch_all(test.database.pool())
            .await
            .expect("the texts are readable");
    assert_eq!(kept, ["a text that waited", "the newer text"]);
    cleanup(test).await;
}

/// A late command cannot take the time of a text back either.
#[tokio::test]
async fn a_known_text_keeps_the_time_of_its_newest_command() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let at = "2026-08-27T12:00:00Z";
    deliver(&test, with_text(3, "one", at)).await;
    deliver(&test, with_text(1, "one", "2026-08-27T13:00:00Z")).await;
    deliver(&test, with_text(2, "two", "2026-08-27T14:00:00Z")).await;
    assert_eq!(
        shown(&test).await,
        (Some("one".to_owned()), Some(at.to_owned()))
    );
    cleanup(test).await;
}

#[tokio::test]
async fn two_texts_of_one_time_have_a_fixed_order() {
    let mut winners = Vec::new();
    for [first, second] in [["one", "two"], ["two", "one"]] {
        let test = TestDatabase::create().await.expect("a disposable database");
        let at = "2026-08-27T12:00:00Z";
        deliver(&test, issued_with_text(1, first, at, at)).await;
        deliver(&test, issued_with_text(2, second, at, at)).await;
        winners.push(shown(&test).await);
        cleanup(test).await;
    }
    assert_eq!(winners[0], winners[1]);
}

#[tokio::test]
async fn a_text_that_returns_is_the_newest_again() {
    let test = TestDatabase::create().await.expect("a disposable database");
    // Three devices, whose clocks tell the opposite order.
    deliver(&test, with_text(1, "original", "2026-08-27T13:00:00Z")).await;
    deliver(&test, with_text(2, "edited", "2026-08-27T12:00:00Z")).await;
    deliver(&test, with_text(3, "original", "2026-08-27T11:00:00Z")).await;
    let edited = facts(&test).await.swap_remove(1);
    assert_eq!(
        said(&edited),
        (UPDATED, Some("edited"), "2026-08-27T12:00:00Z", SECOND)
    );
    let last = facts(&test).await.pop().expect("a fact");
    assert_eq!(
        said(&last),
        (UPDATED, Some("original"), "2026-08-27T11:00:00Z", THIRD)
    );
    cleanup(test).await;
}

#[tokio::test]
async fn a_link_never_erases_a_known_text() {
    let test = TestDatabase::create().await.expect("a disposable database");
    deliver(&test, with_text(1, "a known text", "2026-08-27T11:59:00Z")).await;
    let link = json!({ "acquisition": "sent_link" });
    deliver(
        &test,
        build(
            2,
            PERMALINK,
            "2026-08-27T14:00:00Z",
            "2026-08-27T14:00:00Z",
            &link,
        ),
    )
    .await;

    let last = facts(&test).await.pop().expect("a fact");
    assert_eq!(
        said(&last),
        (
            UPDATED,
            Some("a known text"),
            "2026-08-27T11:59:00Z",
            SECOND
        )
    );
    assert_eq!(
        ends(&test, 2).await,
        ["running"],
        "the user gets the analysis"
    );
    cleanup(test).await;
}

#[tokio::test]
async fn a_text_can_be_added_to_a_saved_link() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let link = json!({ "acquisition": "sent_link" });
    let at = "2026-08-27T12:00:00Z";
    deliver(&test, build(1, PERMALINK, at, at, &link)).await;
    // The clock of the browser is behind the one of Platform.
    deliver(&test, with_text(2, "added later", "2026-08-27T11:58:00Z")).await;

    let last = facts(&test).await.pop().expect("a fact");
    assert_eq!(
        said(&last),
        (UPDATED, Some("added later"), "2026-08-27T11:58:00Z", SECOND)
    );
    assert_eq!(
        last.pointer("/payload/source/acquisition"),
        Some(&json!("browser_extension")),
        "the method that gave the text"
    );
    assert_eq!(ends(&test, 2).await, ["running"]);
    cleanup(test).await;
}

#[tokio::test]
async fn a_text_belongs_to_the_owner_that_sent_it() {
    let test = TestDatabase::create().await.expect("a disposable database");
    deliver(
        &test,
        with_text(1, "a private view", "2026-08-27T11:59:00Z"),
    )
    .await;
    let other = String::from_utf8(command(2, PERMALINK))
        .expect("the command is text")
        .replace(USER_ID, "01991000-0000-7000-8000-000000000099");
    deliver(&test, other.into_bytes()).await;

    let last = facts(&test).await.pop().expect("a fact");
    assert_eq!(said(&last), (CAPTURED, None, "2026-08-27T11:59:00Z", None));
    assert_eq!(ends(&test, 2).await, ["succeeded"]);
    cleanup(test).await;
}

#[tokio::test]
async fn a_known_operation_is_answered_once() {
    let test = TestDatabase::create().await.expect("a disposable database");
    deliver(&test, with_text(1, "one text", "2026-08-27T11:59:00Z")).await;
    // The same operation in a new command, with an id that the inbox does not know.
    let again = String::from_utf8(with_text(1, "one text", "2026-08-27T11:59:00Z"))
        .expect("the command is text")
        .replace(
            "01991000-0000-7000-8000-000000000101",
            "01991000-0000-7000-8000-000000000199",
        );
    deliver(&test, again.into_bytes()).await;
    assert_eq!(facts(&test).await.len(), 1);
    assert_eq!(ends(&test, 1).await, ["running"]);
    cleanup(test).await;
}
