//! Contract coverage for Platform's Instagram browser-capture command.

use ratatoskr_instagram_archive::{
    BROWSER_CAPTURE_CONSUMER, BrowserCaptureHandler, decode_browser_capture_command,
    test_support::TestDatabase,
};
use ratatoskr_service_runtime::{Disposition, InboxProcessor, Incoming, Processor as _};
use serde_json::json;
use time::OffsetDateTime;
use time::macros::datetime;

const COMMAND_ID: &str = "01991000-0000-7000-8000-000000000001";
const OPERATION_ID: &str = "01991000-0000-7000-8000-000000000002";
const USER_ID: &str = "01991000-0000-7000-8000-000000000003";
const SECOND_COMMAND_ID: &str = "01991000-0000-7000-8000-000000000004";
const SECOND_OPERATION_ID: &str = "01991000-0000-7000-8000-000000000005";

fn instagram_command(provider: &str, permalink: &str) -> Vec<u8> {
    command_with_ids(COMMAND_ID, OPERATION_ID, provider, permalink)
}

#[expect(
    clippy::expect_used,
    reason = "the fixed JSON fixture is authored in this test and failure is a test setup error"
)]
fn command_with_ids(
    command_id: &str,
    operation_id: &str,
    provider: &str,
    permalink: &str,
) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "command_id": command_id,
        "command_type": "social.capture.requested.v1",
        "issued_at": "2026-08-27T12:00:00Z",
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
            "captured_at": "2026-08-27T11:59:00Z",
            "provider": provider,
            "acquisition": "browser_extension",
            "saved_authority": "explicit_user_capture"
        }
    }))
    .expect("the fixed synthetic command serializes")
}

/// Delivers one command as the consumer of the durable does, and returns the answer to the bus.
#[expect(
    clippy::expect_used,
    reason = "the schema name of the service is valid"
)]
async fn deliver(test: &TestDatabase, command: &[u8]) -> Disposition {
    InboxProcessor::new(
        test.database.pool().clone(),
        test.database.inbox().expect("the inbox"),
        BROWSER_CAPTURE_CONSUMER,
        BrowserCaptureHandler,
    )
    .process(&Incoming::new(
        "cmd.instagram.capture.requested.v1",
        command,
    ))
    .await
}

/// The outcomes that the inbox recorded.
#[expect(
    clippy::expect_used,
    reason = "a database that cannot answer is the failure under test"
)]
async fn inbox_outcomes(test: &TestDatabase) -> Vec<String> {
    sqlx::query_scalar(
        "select outcome from instagram_archive.inbox \
         where consumer = 'ratatoskr-instagram-browser-capture' order by consumed_at",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("the inbox is readable")
}

#[test]
fn instagram_command_retains_closed_browser_provenance() {
    let command = decode_browser_capture_command(
        "cmd.instagram.capture.requested.v1",
        &instagram_command("instagram", "https://www.instagram.com/p/Capture123/"),
    )
    .expect("the Instagram command is accepted");

    assert_eq!(command.user_ref.to_string(), USER_ID);
    assert_eq!(command.operation_id.to_string(), OPERATION_ID);
    assert_eq!(
        command.original_permalink,
        "https://www.instagram.com/p/Capture123/"
    );
    assert_eq!(command.client_source.wire_value(), "browser_extension");
}

/// The command with another acquisition method.
#[expect(
    clippy::expect_used,
    reason = "the fixed JSON fixture is authored in this test and failure is a test setup error"
)]
fn command_with_acquisition(acquisition: &str) -> Vec<u8> {
    String::from_utf8(instagram_command(
        "instagram",
        "https://www.instagram.com/p/Capture123/",
    ))
    .expect("the fixture is text")
    .replace("browser_extension", acquisition)
    .into_bytes()
}

#[tokio::test]
async fn a_sent_link_is_a_capture_that_keeps_its_method() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let command = command_with_acquisition("sent_link");
    assert_eq!(deliver(&test, &command).await, Disposition::Done);
    let stored: (String, String, OffsetDateTime) = sqlx::query_as(
        "select acquisition_method, saved_authority, captured_at from instagram_archive.captures",
    )
    .fetch_one(test.database.pool())
    .await
    .expect("one capture exists");
    assert_eq!(
        stored,
        (
            "sent_link".to_owned(),
            "explicit_user_capture".to_owned(),
            datetime!(2026-08-27 11:59 UTC)
        )
    );
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn every_other_acquisition_method_is_rejected() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    for method in [
        "official_api",
        "share_extension",
        "public_resolution",
        "data_export",
        "legacy_import",
        "carrier_pigeon",
    ] {
        decode_browser_capture_command(
            "cmd.instagram.capture.requested.v1",
            &command_with_acquisition(method),
        )
        .expect_err(method);
    }
    assert_eq!(
        deliver(&test, &command_with_acquisition("carrier_pigeon")).await,
        Disposition::Reject("rejected_by_handler")
    );
    assert_eq!(report_rows(&test).await.len(), 0);
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[test]
fn instagram_consumer_rejects_a_command_for_another_provider() {
    let error = decode_browser_capture_command(
        "cmd.instagram.capture.requested.v1",
        &instagram_command("threads", "https://www.instagram.com/p/Capture123/"),
    )
    .expect_err("a Threads command must not reach Instagram");

    assert!(error.to_string().contains("Instagram"));
}

#[tokio::test]
async fn failed_capture_rolls_back_its_inbox_claim_for_redelivery() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let valid = instagram_command("instagram", "https://www.instagram.com/p/Capture123/");
    // A storage fault, not a bad command: the capture table is unreachable.
    sqlx::query("alter table instagram_archive.captures rename to captures_unreachable")
        .execute(test.database.pool())
        .await
        .expect("the fault is injected");
    assert_eq!(
        deliver(&test, &valid).await,
        Disposition::Retry,
        "a storage fault is transient"
    );

    assert!(
        inbox_outcomes(&test).await.is_empty(),
        "a failed capture must not consume redelivery"
    );
    assert!(
        report_rows(&test).await.is_empty(),
        "a failed capture queues no report"
    );

    sqlx::query("alter table instagram_archive.captures_unreachable rename to captures")
        .execute(test.database.pool())
        .await
        .expect("the fault is cleared");
    assert_eq!(
        deliver(&test, &valid).await,
        Disposition::Done,
        "the same delivery can be retried after rollback"
    );
    assert_eq!(inbox_outcomes(&test).await, ["applied"]);
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn an_unmappable_permalink_is_reported_inaccessible_instead_of_dropped() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let invalid = instagram_command("instagram", "https://www.instagram.com/example");
    assert_eq!(
        deliver(&test, &invalid).await,
        Disposition::Reject("rejected_by_handler"),
        "the permalink cannot be mapped"
    );
    assert_eq!(inbox_outcomes(&test).await, ["rejected"]);

    let reports = report_rows(&test).await;
    assert_eq!(reports.len(), 1, "exactly one terminal report");
    let envelope = &reports[0];
    assert_eq!(envelope["tenant_id"], format!("user:{USER_ID}"));
    assert_eq!(
        envelope["correlation_id"],
        format!("operation:{OPERATION_ID}")
    );
    assert_eq!(envelope["causation_id"], format!("command:{COMMAND_ID}"));
    assert_eq!(
        envelope["aggregate_id"],
        format!("operation:{OPERATION_ID}")
    );
    assert_eq!(envelope["payload"]["status"], "failed");
    assert_eq!(envelope["payload"]["stage"], "capture_unavailable");
    assert_eq!(
        envelope["payload"]["error"]["code"],
        "social.source.unavailable"
    );
    assert_eq!(envelope["payload"]["error"]["retryable"], false);
    assert!(operation_rows(&test).await.is_empty(), "no capture exists");

    assert_eq!(deliver(&test, &invalid).await, Disposition::Done);
    assert_eq!(
        report_rows(&test).await.len(),
        1,
        "redelivery adds no report"
    );
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn duplicate_delivery_reuses_one_capture_and_one_inbox_claim() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let command = instagram_command("instagram", "https://www.instagram.com/p/Capture123/");
    assert_eq!(deliver(&test, &command).await, Disposition::Done);
    assert_eq!(deliver(&test, &command).await, Disposition::Done);

    let captures: i64 = sqlx::query_scalar("select count(*) from instagram_archive.captures")
        .fetch_one(test.database.pool())
        .await
        .expect("the capture count query answers");
    assert_eq!(captures, 1);
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

/// One stored operation row: `(operation_id, command_id, capture_id, user_ref, reported)`.
type OperationRow = (uuid::Uuid, uuid::Uuid, uuid::Uuid, uuid::Uuid, bool);

#[expect(
    clippy::expect_used,
    reason = "a database that cannot answer is the failure under test"
)]
async fn operation_rows(test: &TestDatabase) -> Vec<OperationRow> {
    sqlx::query_as(
        "select operation_id, command_id, capture_id, user_ref, reported_at is not null \
         from instagram_archive.capture_operations order by created_at, operation_id",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("the operation rows are readable")
}

#[expect(
    clippy::expect_used,
    reason = "a database that cannot answer is the failure under test"
)]
async fn report_rows(test: &TestDatabase) -> Vec<serde_json::Value> {
    sqlx::query_scalar(
        "select payload from instagram_archive.outbox \
         where subject = 'evt.platform.operation.reported.v1' order by position",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("the report rows are readable")
}

#[tokio::test]
async fn ingest_records_the_operation_and_queues_a_report() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let command = instagram_command("instagram", "https://www.instagram.com/p/Capture123/");
    assert_eq!(deliver(&test, &command).await, Disposition::Done);
    let capture_id: uuid::Uuid =
        sqlx::query_scalar("select capture_id from instagram_archive.captures")
            .fetch_one(test.database.pool())
            .await
            .expect("one capture is stored");

    let operations = operation_rows(&test).await;
    assert_eq!(
        operations,
        vec![(
            uuid::Uuid::parse_str(OPERATION_ID).expect("fixed operation UUID"),
            uuid::Uuid::parse_str(COMMAND_ID).expect("fixed command UUID"),
            capture_id,
            uuid::Uuid::parse_str(USER_ID).expect("fixed user UUID"),
            false,
        )],
        "intake records the operation, unreported"
    );
    let due: bool = sqlx::query_scalar(
        "select next_resolution_at is not null from instagram_archive.captures \
         where capture_id = $1",
    )
    .bind(capture_id)
    .fetch_one(test.database.pool())
    .await
    .expect("the capture is readable");
    assert!(due, "intake makes the capture due for resolution");

    let reports = report_rows(&test).await;
    assert_eq!(reports.len(), 1, "exactly one queued report");
    let envelope = &reports[0];
    assert_eq!(envelope["tenant_id"], format!("user:{USER_ID}"));
    assert_eq!(
        envelope["correlation_id"],
        format!("operation:{OPERATION_ID}")
    );
    assert_eq!(envelope["causation_id"], format!("command:{COMMAND_ID}"));
    assert_eq!(envelope["aggregate_id"], format!("capture:{capture_id}"));
    assert_eq!(envelope["producer"], "ratatoskr-instagram");
    assert_eq!(envelope["payload"]["status"], "queued");
    assert_eq!(envelope["payload"]["stage"], "capture_queued");
    assert_eq!(envelope["payload"]["operation_id"], OPERATION_ID);

    let (aggregate_type, aggregate_id): (String, uuid::Uuid) = sqlx::query_as(
        "select aggregate_type, aggregate_id from instagram_archive.outbox \
         where subject = 'evt.platform.operation.reported.v1'",
    )
    .fetch_one(test.database.pool())
    .await
    .expect("the outbox row is readable");
    assert_eq!(aggregate_type, "capture");
    assert_eq!(aggregate_id, capture_id);

    assert_eq!(deliver(&test, &command).await, Disposition::Done);
    assert_eq!(
        operation_rows(&test).await.len(),
        1,
        "redelivery adds no operation"
    );
    assert_eq!(
        report_rows(&test).await.len(),
        1,
        "redelivery adds no report"
    );
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn a_second_operation_shares_the_capture_and_resets_an_unavailable_one() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let permalink = "https://www.instagram.com/p/Capture123/";
    assert_eq!(
        deliver(&test, &instagram_command("instagram", permalink)).await,
        Disposition::Done
    );
    sqlx::query(
        "update instagram_archive.captures \
         set status = 'unavailable', resolution_attempts = 3, next_resolution_at = null",
    )
    .execute(test.database.pool())
    .await
    .expect("the capture is forced unavailable");

    assert_eq!(
        deliver(
            &test,
            &command_with_ids(
                SECOND_COMMAND_ID,
                SECOND_OPERATION_ID,
                "instagram",
                permalink,
            )
        )
        .await,
        Disposition::Done
    );

    let operations = operation_rows(&test).await;
    assert_eq!(operations.len(), 2, "one row per operation id");
    assert_eq!(operations[0].2, operations[1].2, "both bind to one capture");
    assert_eq!(
        operations[1].0.to_string(),
        SECOND_OPERATION_ID,
        "the second operation is recorded"
    );
    let (status, attempts, due): (String, i32, bool) = sqlx::query_as(
        "select status, resolution_attempts, next_resolution_at is not null \
         from instagram_archive.captures",
    )
    .fetch_one(test.database.pool())
    .await
    .expect("the capture is readable");
    assert_eq!(status, "accepted", "a new acquisition reopens the capture");
    assert_eq!(attempts, 0);
    assert!(due);
    assert_eq!(
        report_rows(&test).await.len(),
        2,
        "each operation is queued"
    );
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}

#[tokio::test]
async fn a_command_that_can_never_succeed_is_rejected_once_and_leaves_no_capture() {
    let test = TestDatabase::create()
        .await
        .expect("a disposable Instagram archive database");
    let foreign = instagram_command("threads", "https://www.instagram.com/p/Capture123/");
    assert_eq!(
        deliver(&test, &foreign).await,
        Disposition::Reject("rejected_by_handler")
    );
    assert_eq!(
        deliver(&test, b"not json").await,
        Disposition::Reject("no_message_identity")
    );
    assert_eq!(inbox_outcomes(&test).await, ["rejected"]);
    let captures: i64 = sqlx::query_scalar("select count(*) from instagram_archive.captures")
        .fetch_one(test.database.pool())
        .await
        .expect("the capture count query answers");
    assert_eq!(captures, 0);
    assert_eq!(report_rows(&test).await.len(), 0);
    test.cleanup()
        .await
        .expect("the disposable database is removed");
}
