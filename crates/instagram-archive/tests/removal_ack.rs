//! A `social.source.removed.v1` fact is kept and queued again until Knowledge acknowledges it
//! (XR-021 CONTRACTS.md R5-11 rule 4): the state of the outbox row, the repeats through the relay of
//! the runtime crate and the deletion of finished rows, against a disposable `PostgreSQL` database.

#![allow(
    clippy::expect_used,
    reason = "the disposable database assertions are the integration contract"
)]

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ratatoskr_instagram_archive::privacy_deletion::{
    DeletionRequest, DeletionStore, DeletionTarget,
};
use ratatoskr_instagram_archive::publishing::{
    AckOutcome, KEEP_FINISHED, REMOVAL_SUBJECT, ResendPolicy, acknowledge, delete_finished,
    queue_due_removals,
};
use ratatoskr_instagram_archive::test_support::TestDatabase;
use ratatoskr_service_runtime::{PublishError, Publisher, Relay, RelaySettings};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const REPORT_SUBJECT: &str = "evt.platform.operation.reported.v1";
const CAPTURED_SUBJECT: &str = "evt.social.source.captured.v1";

/// The delay and cap every test uses: the 30 second configuration minimum and a 100 second cap.
const POLICY: ResendPolicy = ResendPolicy::new(Duration::from_secs(30), Duration::from_secs(100));

/// A message id and its bytes.
type Delivery = (String, Vec<u8>);

/// Accepts every message and records it.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<Delivery>>>);

impl Recorder {
    fn deliveries(&self) -> Vec<Delivery> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Publisher for Recorder {
    fn publish(
        &self,
        _subject: &str,
        message_id: &str,
        payload: Vec<u8>,
    ) -> impl Future<Output = Result<u64, PublishError>> + Send {
        let mut deliveries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        deliveries.push((message_id.to_owned(), payload));
        std::future::ready(Ok(1))
    }
}

/// One pass of the relay as the service configures it: it keeps every published row.
async fn relay_pass(test: &TestDatabase, publisher: &Recorder) -> u32 {
    let settings = RelaySettings {
        keep_published: None,
        ..RelaySettings::default()
    };
    Relay::new(
        test.database.pool().clone(),
        test.database.outbox().expect("the outbox"),
        publisher.clone(),
        settings,
    )
    .pass(&CancellationToken::new())
    .await
    .expect("the relay pass runs")
    .published
}

async fn queue_due(test: &TestDatabase) -> u64 {
    queue_due_removals(test.database.pool(), POLICY)
        .await
        .expect("the due removals are queued")
}

async fn answer(test: &TestDatabase, id: Uuid, tenant: &str, outcome: AckOutcome) -> bool {
    let mut connection = test.database.pool().acquire().await.expect("a connection");
    acknowledge(&mut connection, id, tenant, outcome)
        .await
        .expect("the acknowledgement is accepted")
}

fn tenant(owner: Uuid) -> String {
    format!("user:{owner}")
}

/// Queues one message on `subject` whose envelope names `owner` as its tenant.
async fn insert_row(test: &TestDatabase, message_id: Uuid, owner: Uuid, subject: &str) {
    sqlx::query(
        "insert into instagram_archive.outbox \
         (message_id, subject, aggregate_type, aggregate_id, payload) \
         values ($1, $2, 'capture', $3, $4)",
    )
    .bind(message_id)
    .bind(subject)
    .bind(Uuid::now_v7())
    .bind(json!({
        "event_id": message_id.to_string(),
        "tenant_id": tenant(owner),
        "payload": {"marker": "the stored bytes"}
    }))
    .execute(test.database.pool())
    .await
    .expect("the outbox row is inserted");
}

/// Moves the last publish of a row into the past instead of waiting.
async fn published_ago(test: &TestDatabase, message_id: Uuid, seconds: f64) {
    sqlx::query(
        "update instagram_archive.outbox \
         set published_at = clock_timestamp() - make_interval(secs => $2) \
         where message_id = $1 and published_at is not null",
    )
    .bind(message_id)
    .bind(seconds)
    .execute(test.database.pool())
    .await
    .expect("the publish time is moved");
}

/// `(published, resend_count, acknowledged, outcome)` of one row.
async fn state(test: &TestDatabase, message_id: Uuid) -> (bool, i32, bool, Option<String>) {
    sqlx::query_as(
        "select published_at is not null, resend_count, acknowledged_at is not null, ack_outcome \
         from instagram_archive.outbox where message_id = $1",
    )
    .bind(message_id)
    .fetch_one(test.database.pool())
    .await
    .expect("the row is readable")
}

#[tokio::test]
async fn a_due_removal_is_published_again_and_the_wait_doubles_to_the_cap() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let removal = Uuid::now_v7();
    insert_row(&test, removal, Uuid::now_v7(), REMOVAL_SUBJECT).await;
    let publisher = Recorder::default();
    assert_eq!(relay_pass(&test, &publisher).await, 1);

    // The waits are 30, 60 and then 100 seconds: the cap, not 120.
    for (repeats, wait) in [(0, 30.0), (1, 60.0), (2, 100.0), (3, 100.0)] {
        published_ago(&test, removal, wait - 2.0).await;
        assert_eq!(queue_due(&test).await, 0, "{wait} s have not passed");
        assert_eq!(state(&test, removal).await, (true, repeats, false, None));

        published_ago(&test, removal, wait + 1.0).await;
        assert_eq!(queue_due(&test).await, 1, "{wait} s have passed");
        assert_eq!(
            state(&test, removal).await,
            (false, repeats + 1, false, None)
        );
        assert_eq!(
            queue_due(&test).await,
            0,
            "a removal that waits for the bus is not queued twice"
        );
        assert_eq!(relay_pass(&test, &publisher).await, 1);
    }

    let deliveries = publisher.deliveries();
    assert_eq!(deliveries.len(), 5, "the first copy and four repeats");
    assert!(
        deliveries.iter().all(|delivery| delivery == &deliveries[0]),
        "every copy carries the same message id and the same stored bytes"
    );
    assert_eq!(deliveries[0].0, removal.to_string());
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn only_a_removal_is_queued_again() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let (report, fact) = (Uuid::now_v7(), Uuid::now_v7());
    insert_row(&test, report, Uuid::now_v7(), REPORT_SUBJECT).await;
    insert_row(&test, fact, Uuid::now_v7(), CAPTURED_SUBJECT).await;
    assert_eq!(relay_pass(&test, &Recorder::default()).await, 2);
    for row in [report, fact] {
        published_ago(&test, row, 1_000_000.0).await;
    }
    assert_eq!(queue_due(&test).await, 0);
    assert!(state(&test, report).await.0 && state(&test, fact).await.0);
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn a_repeated_removal_does_not_look_like_an_old_message_that_waits_for_the_bus() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let removal = Uuid::now_v7();
    insert_row(&test, removal, Uuid::now_v7(), REMOVAL_SUBJECT).await;
    relay_pass(&test, &Recorder::default()).await;
    sqlx::query(
        "update instagram_archive.outbox set enqueued_at = now() - interval '1 day', \
         attempt_count = 2, last_error = 'publish_failed'",
    )
    .execute(test.database.pool())
    .await
    .expect("the first publish was slow");
    published_ago(&test, removal, 31.0).await;
    assert_eq!(queue_due(&test).await, 1);

    let mut connection = test.database.pool().acquire().await.expect("a connection");
    let stats = test
        .database
        .outbox()
        .expect("the outbox")
        .stats(&mut connection)
        .await
        .expect("the outbox is counted");
    assert_eq!((stats.pending, stats.undeliverable), (1, 0));
    assert!(
        stats.oldest_pending_seconds.is_some_and(|age| age < 60),
        "the age starts again with the repeat: {stats:?}"
    );
    let attempts: i32 = sqlx::query_scalar("select attempt_count from instagram_archive.outbox")
        .fetch_one(&mut *connection)
        .await
        .expect("the row is readable");
    assert_eq!(attempts, 0, "the attempts start again too");
    drop(connection);
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn an_applied_or_refused_acknowledgement_ends_the_repeats() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let owner = Uuid::now_v7();
    let (applied, refused) = (Uuid::now_v7(), Uuid::now_v7());
    for removal in [applied, refused] {
        insert_row(&test, removal, owner, REMOVAL_SUBJECT).await;
    }
    relay_pass(&test, &Recorder::default()).await;

    assert!(answer(&test, applied, &tenant(owner), AckOutcome::Applied).await);
    assert!(answer(&test, refused, &tenant(owner), AckOutcome::Refused).await);
    assert_eq!(
        state(&test, applied).await,
        (true, 0, true, Some("applied".to_owned()))
    );
    assert_eq!(
        state(&test, refused).await,
        (true, 0, true, Some("refused".to_owned()))
    );

    for removal in [applied, refused] {
        published_ago(&test, removal, 1_000.0).await;
    }
    assert_eq!(queue_due(&test).await, 0);

    assert!(
        !answer(&test, applied, &tenant(owner), AckOutcome::Refused).await,
        "a second acknowledgement of one row changes nothing"
    );
    assert_eq!(state(&test, applied).await.3, Some("applied".to_owned()));
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn an_acknowledgement_for_another_owner_or_an_unknown_id_changes_nothing() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let owner = Uuid::now_v7();
    let (removal, report) = (Uuid::now_v7(), Uuid::now_v7());
    insert_row(&test, removal, owner, REMOVAL_SUBJECT).await;
    insert_row(&test, report, owner, REPORT_SUBJECT).await;

    for (id, tenant_ref) in [
        (removal, tenant(Uuid::now_v7())),
        (Uuid::now_v7(), tenant(owner)),
        (report, tenant(owner)),
    ] {
        assert!(!answer(&test, id, &tenant_ref, AckOutcome::Applied).await);
    }
    assert!(!state(&test, removal).await.2, "the removal is still open");
    assert!(
        !state(&test, report).await.2,
        "a row that is not a removal is never acknowledged"
    );
    assert!(
        answer(&test, removal, &tenant(owner), AckOutcome::Applied).await,
        "the row was open and only the owner's acknowledgement closes it"
    );
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn only_finished_rows_that_nothing_reads_are_deleted() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let owner = Uuid::now_v7();
    let [report, notification, recent, fact, open, applied, refused] =
        std::array::from_fn::<Uuid, 7, _>(|_| Uuid::now_v7());
    for (id, subject) in [
        (report, REPORT_SUBJECT),
        (notification, "evt.platform.notification.raised.v1"),
        (recent, REPORT_SUBJECT),
        (fact, CAPTURED_SUBJECT),
        (open, REMOVAL_SUBJECT),
        (applied, REMOVAL_SUBJECT),
        (refused, REMOVAL_SUBJECT),
    ] {
        insert_row(&test, id, owner, subject).await;
    }
    relay_pass(&test, &Recorder::default()).await;
    answer(&test, applied, &tenant(owner), AckOutcome::Applied).await;
    answer(&test, refused, &tenant(owner), AckOutcome::Refused).await;
    let old = KEEP_FINISHED.as_secs_f64() + 60.0;
    for id in [report, notification, fact, open, applied, refused] {
        published_ago(&test, id, old).await;
    }
    // A report that the bus never took is not finished, however old it is.
    let pending = Uuid::now_v7();
    insert_row(&test, pending, owner, REPORT_SUBJECT).await;

    let deleted = delete_finished(test.database.pool(), KEEP_FINISHED, 1)
        .await
        .expect("the finished rows are deleted");
    assert_eq!(deleted, 1, "the limit holds");
    let deleted = delete_finished(test.database.pool(), KEEP_FINISHED, 100)
        .await
        .expect("the finished rows are deleted");
    assert_eq!(deleted, 2);

    let mut kept: Vec<Uuid> = sqlx::query_scalar("select message_id from instagram_archive.outbox")
        .fetch_all(test.database.pool())
        .await
        .expect("the outbox is readable");
    kept.sort_unstable();
    let mut wanted = [recent, fact, open, refused, pending];
    wanted.sort_unstable();
    assert_eq!(
        kept, wanted,
        "the old report, the old notification and the applied removal are gone"
    );
    test.cleanup().await.expect("cleanup");
}

/// Inserts a row with explicit acknowledgement columns and returns the database's refusal.
async fn insert_with_ack_columns(
    test: &TestDatabase,
    subject: &str,
    acknowledged: bool,
    outcome: Option<&str>,
) -> Option<String> {
    let result = sqlx::query(
        "insert into instagram_archive.outbox \
         (message_id, subject, aggregate_type, aggregate_id, payload, \
          acknowledged_at, ack_outcome) \
         values ($1, $2, 'capture', $3, '{}', \
                 case when $4 then now() end, $5)",
    )
    .bind(Uuid::now_v7())
    .bind(subject)
    .bind(Uuid::now_v7())
    .bind(acknowledged)
    .bind(outcome)
    .execute(test.database.pool())
    .await;
    result.err().map(|error| error.to_string())
}

#[tokio::test]
async fn the_database_refuses_acknowledgement_state_on_the_wrong_rows() {
    let test = TestDatabase::create().await.expect("a disposable database");

    let other_type = insert_with_ack_columns(&test, REPORT_SUBJECT, true, Some("applied"))
        .await
        .expect("another event type cannot carry an acknowledgement");
    assert!(
        other_type.contains("outbox_only_a_removal_is_acknowledged"),
        "{other_type}"
    );

    let unpaired = insert_with_ack_columns(&test, REMOVAL_SUBJECT, false, Some("applied"))
        .await
        .expect("an outcome needs an acknowledgement");
    assert!(unpaired.contains("outbox_ack_is_whole"), "{unpaired}");
    let unknown = insert_with_ack_columns(&test, REMOVAL_SUBJECT, true, Some("ignored"))
        .await
        .expect("the outcome vocabulary is closed");
    assert!(unknown.contains("outbox_ack_outcome_is_known"), "{unknown}");

    assert_eq!(
        insert_with_ack_columns(&test, REMOVAL_SUBJECT, true, Some("refused")).await,
        None,
        "a removal may carry a complete acknowledgement"
    );
    test.cleanup().await.expect("cleanup");
}

/// Inserts a published row on `subject` for one aggregate, acknowledged or not.
async fn insert_aggregate_row(
    test: &TestDatabase,
    aggregate_type: &str,
    aggregate_id: Uuid,
    subject: &str,
    acknowledged: bool,
) -> Uuid {
    let message_id = Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.outbox \
         (message_id, subject, aggregate_type, aggregate_id, payload, \
          published_at, acknowledged_at, ack_outcome) \
         values ($1, $2, $3, $4, '{}', now(), \
                 case when $5 then now() end, case when $5 then 'applied' end)",
    )
    .bind(message_id)
    .bind(subject)
    .bind(aggregate_type)
    .bind(aggregate_id)
    .bind(acknowledged)
    .execute(test.database.pool())
    .await
    .expect("the aggregate row is inserted");
    message_id
}

async fn surviving(test: &TestDatabase, aggregate_id: Uuid, ids: &[Uuid]) -> Vec<bool> {
    let mut found = Vec::new();
    for id in ids {
        let exists: bool = sqlx::query_scalar(
            "select exists(select 1 from instagram_archive.outbox \
             where message_id = $1 and aggregate_id = $2)",
        )
        .bind(id)
        .bind(aggregate_id)
        .fetch_one(test.database.pool())
        .await
        .expect("the row lookup answers");
        found.push(exists);
    }
    found
}

#[tokio::test]
async fn a_capture_deletion_keeps_the_unacknowledged_removal() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let pool = test.database.pool();
    let owner = Uuid::now_v7();
    let capture_id = Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.captures \
         (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
          client_source, status, captured_at) \
         values ($1, $2, 'https://www.instagram.com/p/KEEPREM1/', 'share_extension', \
          'explicit_user_capture', 'ios_share_extension', 'preserved', now())",
    )
    .bind(capture_id)
    .bind(owner)
    .execute(pool)
    .await
    .expect("the capture is stored");
    let rows = [
        insert_aggregate_row(
            &test,
            "capture",
            capture_id,
            "evt.social.source.captured.v1",
            false,
        )
        .await,
        insert_aggregate_row(&test, "capture", capture_id, REMOVAL_SUBJECT, true).await,
        insert_aggregate_row(&test, "capture", capture_id, REMOVAL_SUBJECT, false).await,
    ];
    DeletionStore::new(&test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: owner,
            target: DeletionTarget::Capture(capture_id),
        })
        .await
        .expect("the capture deletion succeeds");
    assert_eq!(
        surviving(&test, capture_id, &rows).await,
        [false, false, true],
        "the fact and the answered removal go; the unacknowledged removal stays"
    );
    let removals: i64 = sqlx::query_scalar(
        "select count(*) from instagram_archive.outbox \
         where aggregate_id = $1 and subject = $2 and acknowledged_at is null",
    )
    .bind(capture_id)
    .bind(REMOVAL_SUBJECT)
    .fetch_one(pool)
    .await
    .expect("the removal count answers");
    assert_eq!(
        removals, 2,
        "the old unacknowledged removal and the new one"
    );
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn a_connection_deletion_keeps_the_unacknowledged_removal_of_its_posts() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let pool = test.database.pool();
    let owner = Uuid::now_v7();
    let account_id = Uuid::now_v7();
    let own_post_id = Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.accounts \
         (account_id, user_ref, provider_account_id, username, account_type, connection_status, \
          connected_at, updated_at, sync_due_at) values ($1, $2, 'provider-keep-removal', \
          'redacted', 'business', 'connected', now(), now(), now())",
    )
    .bind(account_id)
    .bind(owner)
    .execute(pool)
    .await
    .expect("the account is stored");
    sqlx::query(
        "insert into instagram_archive.own_posts \
         (own_post_id, account_id, user_ref, provider_media_id, permalink, media_type, \
          published_at, answer, observed_at) values ($1, $2, $3, '4242', \
          'https://www.instagram.com/p/KEEPREM2/', 'image', now(), '\\x7b7d', now())",
    )
    .bind(own_post_id)
    .bind(account_id)
    .bind(owner)
    .execute(pool)
    .await
    .expect("the post is stored");
    let rows = [
        insert_aggregate_row(
            &test,
            "own_post",
            own_post_id,
            "evt.social.source.updated.v1",
            false,
        )
        .await,
        insert_aggregate_row(&test, "own_post", own_post_id, REMOVAL_SUBJECT, true).await,
        insert_aggregate_row(&test, "own_post", own_post_id, REMOVAL_SUBJECT, false).await,
    ];
    DeletionStore::new(&test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: owner,
            target: DeletionTarget::Connection(account_id),
        })
        .await
        .expect("the connection deletion succeeds");
    assert_eq!(
        surviving(&test, own_post_id, &rows).await,
        [false, false, true],
        "the same rule holds for an own post"
    );
    test.cleanup().await.expect("cleanup");
}
