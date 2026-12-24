//! A post that the owner removed and then captures again.

use ratatoskr_instagram_archive::TombstoneOutcome;
use ratatoskr_instagram_archive::privacy_deletion::{
    DeletionRequest, DeletionStore, DeletionTarget,
};
use ratatoskr_social_contracts::RemovalReason;
use time::macros::datetime;

use super::*;

const REMOVED_AT: OffsetDateTime = datetime!(2026-08-28 12:00 UTC);

async fn capture_id(test: &TestDatabase) -> Uuid {
    sqlx::query_scalar("select capture_id from instagram_archive.captures")
        .fetch_one(test.database.pool())
        .await
        .expect("one capture exists")
}

async fn remove(test: &TestDatabase, removed_at: OffsetDateTime) -> TombstoneOutcome {
    test.database
        .tombstone_capture(
            capture_id(test).await,
            RemovalReason::UserRequested,
            removed_at,
        )
        .await
        .expect("the capture is removed")
}

/// `collected_at` of every post in the list.
async fn listed(test: &TestDatabase) -> Vec<OffsetDateTime> {
    sqlx::query_scalar("select collected_at from instagram_archive.library_posts")
        .fetch_all(test.database.pool())
        .await
        .expect("the list is readable")
}

/// `captured_at` of every captured fact, oldest first.
async fn captured_facts(test: &TestDatabase) -> Vec<String> {
    sqlx::query_scalar(
        "select payload #>> '{payload,source,captured_at}' from instagram_archive.outbox \
         where subject = 'evt.social.source.captured.v1' order by position",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("the outbox is readable")
}

#[tokio::test]
async fn a_removed_post_that_is_captured_again_comes_back() {
    let test = TestDatabase::create().await.expect("a disposable database");
    ingest(&test, 1).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    assert_eq!(
        remove(&test, REMOVED_AT).await,
        TombstoneOutcome::Tombstoned
    );
    assert_eq!(listed(&test).await.len(), 0);

    deliver(&test, command_at(2, PERMALINK, "2026-08-29T10:00:00Z")).await;
    assert_eq!(listed(&test).await, [datetime!(2026-08-29 10:00 UTC)]);
    assert_eq!(capture_state(&test).await.0, "accepted");

    let surface = ScriptedSurface::new([payload()]);
    let summary = run(&test, &surface, base()).await;
    assert_eq!((summary.fetched, summary.reported), (1, 1));
    assert_eq!(capture_state(&test).await.0, "resolved");
    let reports = terminal_reports(&test).await;
    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[1]["payload"]["status"], "succeeded",
        "{}",
        reports[1]
    );
    // Knowledge deleted what it had, and accepts only a fact that is later than the removal.
    assert_eq!(captured_facts(&test).await, ["2026-08-29T10:00:00Z"]);
    assert_eq!(fact_count(&test, "social.source.removed.v1").await, 1);

    assert_eq!(
        remove(&test, datetime!(2026-08-30 12:00 UTC)).await,
        TombstoneOutcome::Tombstoned,
        "the post can be removed again"
    );
    assert_eq!(fact_count(&test, "social.source.removed.v1").await, 2);
    cleanup(test).await;
}

#[tokio::test]
async fn a_capture_from_before_the_removal_does_not_bring_the_post_back() {
    let test = TestDatabase::create().await.expect("a disposable database");
    ingest(&test, 1).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    remove(&test, REMOVED_AT).await;

    deliver(&test, command_at(2, PERMALINK, "2026-08-28T11:59:59Z")).await;
    run(&test, &ScriptedSurface::new([]), base()).await;
    assert_eq!(listed(&test).await.len(), 0);
    assert_eq!(capture_state(&test).await.0, "tombstoned");
    assert_eq!(
        terminal_reports(&test).await[1]["payload"]["status"],
        "failed"
    );
    cleanup(test).await;
}

#[tokio::test]
async fn a_post_captured_again_after_a_privacy_deletion_can_be_removed_again() {
    let test = TestDatabase::create().await.expect("a disposable database");
    ingest(&test, 1).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    DeletionStore::new(&test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: Uuid::parse_str(USER_ID).expect("a fixed owner"),
            target: DeletionTarget::Capture(capture_id(&test).await),
        })
        .await
        .expect("the capture is erased");

    // The deletion stamps its own clock, so the second capture is far in the future.
    deliver(&test, command_at(2, PERMALINK, "2100-01-01T00:00:00Z")).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    assert_eq!(listed(&test).await.len(), 1);
    assert_eq!(
        remove(&test, datetime!(2100-01-02 00:00 UTC)).await,
        TombstoneOutcome::Tombstoned
    );
    assert_eq!(fact_count(&test, "social.source.removed.v1").await, 2);
    cleanup(test).await;
}

/// The `event_id` of every fact, oldest first. Each one holds the time at which it was written.
async fn fact_ids(test: &TestDatabase) -> Vec<Uuid> {
    let rows: Vec<(Uuid, OffsetDateTime)> = sqlx::query_as(
        "select (payload ->> 'event_id')::uuid, enqueued_at from instagram_archive.outbox \
         where subject like 'evt.social.source.%' order by position",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("the outbox is readable");
    rows.into_iter()
        .map(|(id, written_at)| {
            assert_eq!(id.get_version_num(), 7, "{id}");
            let (seconds, _) = id.get_timestamp().expect("a time").to_unix();
            let minted_at = i64::try_from(seconds).expect("a time of this era");
            let distance = (minted_at - written_at.unix_timestamp()).abs();
            assert!(distance < 60, "{id} was minted {distance} s from its row");
            id
        })
        .collect()
}

/// Knowledge orders a removal against a capture by the time inside `event_id`, because
/// `captured_at` can be the clock of a browser.
#[tokio::test]
async fn every_fact_has_a_new_id_with_the_time_of_its_recording() {
    let test = TestDatabase::create().await.expect("a disposable database");
    ingest(&test, 1).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    let first = fact_ids(&test).await;
    remove(&test, REMOVED_AT).await;
    deliver(&test, command_at(2, PERMALINK, "2026-08-29T10:00:00Z")).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;

    let later = fact_ids(&test).await;
    assert_eq!((first.len(), later.len()), (1, 2), "removed, captured");
    assert!(first[0] < later[0] && later[0] < later[1]);
    cleanup(test).await;
}

#[tokio::test]
async fn a_capture_without_a_text_leaves_a_stored_text_alone() {
    let test = TestDatabase::create().await.expect("a disposable database");
    sqlx::query(
        "insert into instagram_archive.media \
         (media_id, permalink, media_type, caption, acquisition_method, saved_authority, \
          upstream_status) \
         values ($1, $2, 'reel', 'a text from an official source', 'official_api', \
                 'authoritative_platform_state', 'available')",
    )
    .bind(Uuid::now_v7())
    .bind(PERMALINK)
    .execute(test.database.pool())
    .await
    .expect("a media row with a text");

    ingest(&test, 1).await;
    run(&test, &ScriptedSurface::new([payload()]), base()).await;
    assert_eq!(capture_state(&test).await.0, "resolved");
    let caption: Option<String> = sqlx::query_scalar("select caption from instagram_archive.media")
        .fetch_one(test.database.pool())
        .await
        .expect("one media row exists");
    assert_eq!(caption.as_deref(), Some("a text from an official source"));
    cleanup(test).await;
}
