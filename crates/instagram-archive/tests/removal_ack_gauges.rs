//! The operator gauges of the outbox: an unacknowledged removal is visible and is not unpublished
//! work (XR-021 CONTRACTS.md R5-11 rule 4). The gauges are process-global, so this test binary
//! holds only this test and installs the only metrics recorder.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "the disposable database assertions are the integration contract"
)]

use metrics_exporter_prometheus::PrometheusBuilder;
use ratatoskr_instagram_archive::publishing::{
    AckOutcome, REMOVAL_SUBJECT, acknowledge, refresh_gauges, unacknowledged_removals,
};
use ratatoskr_instagram_archive::test_support::TestDatabase;
use serde_json::json;
use uuid::Uuid;

fn gauge(rendered: &str, name: &str) -> f64 {
    rendered
        .lines()
        .find(|line| line.starts_with(name))
        .and_then(|line| line.rsplit(' ').next())
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("the gauge {name} is rendered: {rendered}"))
}

#[tokio::test]
async fn an_unacknowledged_removal_is_not_unpublished_work() {
    let recorder = PrometheusBuilder::new()
        .install_recorder()
        .expect("this test binary installs the only recorder");
    let test = TestDatabase::create().await.expect("a disposable database");
    let owner = Uuid::now_v7();
    let removal = Uuid::now_v7();
    let removed_at = time::OffsetDateTime::now_utc() - time::Duration::seconds(120);
    sqlx::query(
        "insert into instagram_archive.outbox (message_id, subject, payload, published_at) \
         values ($1, $2, $3, now())",
    )
    .bind(removal)
    .bind(REMOVAL_SUBJECT)
    .bind(json!({
        "event_id": removal.to_string(),
        "tenant_id": format!("user:{owner}"),
        "occurred_at": removed_at
            .format(&time::format_description::well_known::Rfc3339)
            .expect("a wire instant"),
    }))
    .execute(test.database.pool())
    .await
    .expect("the published removal is inserted");
    sqlx::query(
        "insert into instagram_archive.outbox (message_id, subject, payload, undeliverable_at) \
         values ($1, 'evt.social.source.captured.v1', '{}', now())",
    )
    .bind(Uuid::now_v7())
    .execute(test.database.pool())
    .await
    .expect("the undeliverable fact is inserted");

    refresh_gauges(&test.database)
        .await
        .expect("the gauges are refreshed");
    let rendered = recorder.render();
    assert!(
        gauge(&rendered, "instagram_outbox_unpublished_depth ") < 0.5,
        "neither row is unpublished work: {rendered}"
    );
    assert!(
        (gauge(&rendered, "instagram_outbox_undeliverable ") - 1.0).abs() < 0.5,
        "{rendered}"
    );
    assert!(
        (gauge(&rendered, "instagram_unacknowledged_tombstones ") - 1.0).abs() < 0.5,
        "{rendered}"
    );
    assert!(
        gauge(
            &rendered,
            "instagram_oldest_unacknowledged_tombstone_age_seconds "
        ) >= 119.0,
        "the age counts from the removal, not from the last publish: {rendered}"
    );
    let waiting = unacknowledged_removals(test.database.pool())
        .await
        .expect("the gauges' source answers");
    assert_eq!(waiting.count, 1);

    let mut connection = test.database.pool().acquire().await.expect("a connection");
    acknowledge(
        &mut connection,
        removal,
        &format!("user:{owner}"),
        AckOutcome::Applied,
    )
    .await
    .expect("the acknowledgement is recorded");
    drop(connection);
    refresh_gauges(&test.database)
        .await
        .expect("the gauges are refreshed");
    let rendered = recorder.render();
    for name in [
        "instagram_unacknowledged_tombstones ",
        "instagram_oldest_unacknowledged_tombstone_age_seconds ",
    ] {
        assert!(
            gauge(&rendered, name) < 0.5,
            "the gauge moves down once Knowledge answered: {rendered}"
        );
    }
    test.cleanup().await.expect("cleanup");
}
