//! The outbox and the inbox of `schema.sql` are the tables that `ratatoskr-service-runtime` reads
//! and writes. The crate never applies its definition, so a new revision of it must be copied.

#![allow(
    clippy::expect_used,
    reason = "the disposable database assertions are the integration contract"
)]

use ratatoskr_instagram_archive::test_support::TestDatabase;
use ratatoskr_service_runtime::SchemaName;
use sqlx::AssertSqlSafe;
use sqlx::postgres::PgPool;

/// What this service adds to the outbox. Each added column accepts null or has a default.
const OWN_OUTBOX: [&str; 12] = [
    "column outbox.acknowledged_at ",
    "column outbox.ack_outcome ",
    "column outbox.aggregate_id ",
    "column outbox.aggregate_type ",
    "column outbox.resend_count ",
    "constraint outbox.outbox_ack_outcome_is_known ",
    "constraint outbox.outbox_ack_is_whole ",
    "constraint outbox.outbox_aggregate_type_is_known ",
    "constraint outbox.outbox_only_a_removal_is_acknowledged ",
    "constraint outbox.outbox_resend_count_is_not_negative ",
    "constraint outbox.outbox_subject_is_published_here ",
    "INDEX outbox_unacknowledged_removal_idx ",
];

/// The other two indexes this service adds.
const OWN_INDEXES: [&str; 2] = [
    "INDEX outbox_own_media_content_key ",
    "INDEX outbox_unfinished_idx ",
];

/// The columns, the constraints and the indexes of the two tables in `schema`, without its name.
async fn definition(pool: &PgPool, schema: &str) -> Vec<String> {
    let lines: Vec<String> = sqlx::query_scalar(
        "select format('column %s.%s %s null=%s default=%s identity=%s', table_name, column_name, \
         data_type, is_nullable, column_default, is_identity) from information_schema.columns \
         where table_schema = $1 and table_name in ('outbox', 'inbox') \
         union all \
         select format('constraint %s.%s %s', r.relname, c.conname, pg_get_constraintdef(c.oid)) \
         from pg_constraint c join pg_class r on r.oid = c.conrelid \
         join pg_namespace n on n.oid = r.relnamespace \
         where n.nspname = $1 and r.relname in ('outbox', 'inbox') and c.contype <> 'n' \
         union all \
         select indexdef from pg_indexes where schemaname = $1 \
         and tablename in ('outbox', 'inbox') \
         order by 1",
    )
    .bind(schema)
    .fetch_all(pool)
    .await
    .expect("the catalog answers");
    lines
        .into_iter()
        .map(|line| line.replace(&format!("{schema}."), ""))
        .collect()
}

#[tokio::test]
async fn the_schema_holds_the_tables_of_the_runtime_crate() {
    let test = TestDatabase::create().await.expect("a disposable database");
    let pool = test.database.pool();
    let reference = SchemaName::parse("reference").expect("a schema name");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "create schema {reference}; {}",
        reference.table_definitions()
    )))
    .execute(pool)
    .await
    .expect("the reference tables are created");

    let mut stored = definition(pool, "instagram_archive").await;
    let own = stored.len();
    stored.retain(|line| {
        !OWN_OUTBOX
            .iter()
            .chain(&OWN_INDEXES)
            .any(|added| line.contains(added))
    });
    let wanted = definition(pool, "reference").await;
    assert!(wanted.len() > 20, "the reference tables exist: {wanted:?}");
    assert_eq!(stored, wanted);
    assert_eq!(
        own,
        stored.len() + OWN_OUTBOX.len() + OWN_INDEXES.len(),
        "every addition of this service exists once"
    );
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn the_outbox_refuses_a_subject_that_this_service_does_not_publish() {
    let test = TestDatabase::create().await.expect("a disposable database");
    for (subject, allowed) in [
        ("evt.platform.operation.reported.v1", true),
        ("evt.social.source.captured.v1", true),
        ("evt.social.source.updated.v1", true),
        ("evt.social.source.removed.v1", true),
        ("evt.knowledge.analysis.completed.v1", false),
    ] {
        let inserted = sqlx::query(
            "insert into instagram_archive.outbox (message_id, subject, payload) \
             values ($1, $2, '{}')",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(subject)
        .execute(test.database.pool())
        .await;
        match inserted {
            Ok(_) => assert!(allowed, "{subject} is refused"),
            Err(error) => assert!(
                !allowed
                    && error
                        .to_string()
                        .contains("outbox_subject_is_published_here"),
                "{subject}: {error}"
            ),
        }
    }
    test.cleanup().await.expect("cleanup");
}
