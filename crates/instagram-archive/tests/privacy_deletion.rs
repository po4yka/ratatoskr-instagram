//! Owner privacy-deletion completeness and behavior tests.

#![allow(
    clippy::expect_used,
    reason = "disposable privacy fixtures and assertions require immediate test failure"
)]

use std::collections::BTreeSet;

use ratatoskr_instagram_archive::privacy_deletion::{
    CAPTURE_DELETION_CLASSIFICATIONS, CONNECTION_DELETION_CLASSIFICATIONS, DeletionRequest,
    DeletionStore, DeletionTarget, OWNED_DATA_CLASSES, PrivacyDeletionError,
};
use ratatoskr_instagram_archive::test_support::TestDatabase;

#[tokio::test]
async fn deletion_classifies_every_owned_data_and_blob_class() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let table_names: Vec<(String,)> = sqlx::query_as(
        "select table_name from information_schema.tables \
         where table_schema = 'instagram_archive' and table_type = 'BASE TABLE' \
         order by table_name",
    )
    .fetch_all(test.database.pool())
    .await
    .expect("owned table inventory query must answer");

    let mut authoritative = table_names
        .into_iter()
        .map(|(name,)| format!("table:{name}"))
        .collect::<BTreeSet<_>>();
    authoritative.extend(["blob:data_export_archive".to_owned()]);

    let declared = OWNED_DATA_CLASSES
        .iter()
        .map(|class| class.key().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        declared, authoritative,
        "closed inventory must equal schema plus BlobStore classes"
    );
    assert_eq!(
        OWNED_DATA_CLASSES.len(),
        declared.len(),
        "closed inventory must not contain duplicates"
    );

    for (target, classifications) in [
        ("capture", CAPTURE_DELETION_CLASSIFICATIONS),
        ("connection", CONNECTION_DELETION_CLASSIFICATIONS),
    ] {
        let classified = classifications
            .iter()
            .map(|entry| entry.class.key().to_owned())
            .collect::<BTreeSet<_>>();
        let missing = declared
            .difference(&classified)
            .cloned()
            .collect::<Vec<_>>();
        let unknown = classified
            .difference(&declared)
            .cloned()
            .collect::<Vec<_>>();
        assert!(
            missing.is_empty() && unknown.is_empty() && classifications.len() == classified.len(),
            "{target} deletion classification is not total: missing={missing:?} unknown={unknown:?} duplicates={}",
            classifications.len().saturating_sub(classified.len())
        );
    }

    test.cleanup().await.expect("cleanup must drop");
}

async fn target_row_counts(pool: &sqlx::PgPool) -> (i64, i64, i64) {
    sqlx::query_as(
        "select \
           (select count(*) from instagram_archive.captures), \
           (select count(*) from instagram_archive.accounts), \
           (select count(*) from instagram_archive.deletion_operations)",
    )
    .fetch_one(pool)
    .await
    .expect("target count snapshot reads")
}

#[tokio::test]
async fn preview_matches_apply_counts_for_unchanged_state() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let owner = uuid::Uuid::now_v7();
    let capture_id = uuid::Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.captures \
         (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
          client_source, status, captured_at) \
         values ($1, $2, 'https://www.instagram.com/p/PREVIEW01/', 'share_extension', \
          'explicit_user_capture', 'ios_share_extension', 'preserved', now())",
    )
    .bind(capture_id)
    .bind(owner)
    .execute(test.database.pool())
    .await
    .expect("capture target stores");
    let account_id = uuid::Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.accounts \
         (account_id, user_ref, provider_account_id, username, account_type, connection_status, \
          connected_at, updated_at, sync_due_at) \
         values ($1, $2, $3, 'redacted', 'business', 'connected', now(), now(), now())",
    )
    .bind(account_id)
    .bind(owner)
    .bind(format!("provider-{account_id}"))
    .execute(test.database.pool())
    .await
    .expect("connection target stores");
    let store = DeletionStore::new(&test.database);

    for (target, expected_class) in [
        (DeletionTarget::Capture(capture_id), "table:captures"),
        (DeletionTarget::Connection(account_id), "table:accounts"),
    ] {
        let request = DeletionRequest {
            operation_id: uuid::Uuid::now_v7(),
            user_ref: owner,
            target,
        };
        let before = target_row_counts(test.database.pool()).await;
        let plan = store.preview(request).await.expect("preview answers");
        assert_eq!(
            target_row_counts(test.database.pool()).await,
            before,
            "preview must be read-only"
        );
        assert_eq!(
            plan.effects
                .iter()
                .find(|effect| effect.class.key() == expected_class)
                .map(|effect| effect.affected_count),
            Some(1),
            "preview must enumerate the owned target row"
        );
        let applied = store.apply(request).await.expect("apply succeeds");
        assert_eq!(
            applied.effects, plan.effects,
            "apply must recompute the same counts under lock"
        );
    }

    test.cleanup().await.expect("cleanup must drop");
}

async fn lifecycle_counts(pool: &sqlx::PgPool) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "select \
           (select count(*) from instagram_archive.captures), \
           (select count(*) from instagram_archive.deletion_operations), \
           (select count(*) from instagram_archive.outbox), \
           (select count(*) from instagram_archive.deletion_effects)",
    )
    .fetch_one(pool)
    .await
    .expect("lifecycle count snapshot reads")
}

#[tokio::test]
async fn cross_owner_or_unknown_target_refuses_without_mutation() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let owner = uuid::Uuid::now_v7();
    let capture_id = uuid::Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.captures \
         (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
          client_source, status, captured_at) \
         values ($1, $2, 'https://www.instagram.com/p/PRIVACY01/', 'share_extension', \
          'explicit_user_capture', 'ios_share_extension', 'preserved', now())",
    )
    .bind(capture_id)
    .bind(owner)
    .execute(test.database.pool())
    .await
    .expect("owned capture stores");
    let before = lifecycle_counts(test.database.pool()).await;
    let store = DeletionStore::new(&test.database);

    for request in [
        DeletionRequest {
            operation_id: uuid::Uuid::now_v7(),
            user_ref: uuid::Uuid::now_v7(),
            target: DeletionTarget::Capture(capture_id),
        },
        DeletionRequest {
            operation_id: uuid::Uuid::now_v7(),
            user_ref: owner,
            target: DeletionTarget::Capture(uuid::Uuid::now_v7()),
        },
    ] {
        assert!(matches!(
            store.apply(request).await,
            Err(PrivacyDeletionError::TargetNotFound)
        ));
        assert_eq!(lifecycle_counts(test.database.pool()).await, before);
    }

    test.cleanup().await.expect("cleanup must drop");
}

#[tokio::test]
async fn deleting_a_capture_commits_complete_erasure_audit_and_one_removal() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let pool = test.database.pool();
    let owner = uuid::Uuid::now_v7();
    let capture_id = uuid::Uuid::now_v7();
    let operation_id = uuid::Uuid::now_v7();
    let private_note = "private-note-must-disappear-42";
    sqlx::query(
        "insert into instagram_archive.captures \
         (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
          client_source, status, note, captured_at) values ($1, $2, \
          'https://www.instagram.com/p/FINAL001/', 'share_extension', \
          'explicit_user_capture', 'ios_share_extension', 'preserved', $3, now())",
    )
    .bind(capture_id)
    .bind(owner)
    .bind(private_note)
    .execute(pool)
    .await
    .expect("final capture stores");
    sqlx::query(
        "insert into instagram_archive.capture_notes \
         (note_id, capture_id, body, created_at) values ($1, $2, $3, now())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(capture_id)
    .bind(private_note)
    .execute(pool)
    .await
    .expect("private note stores");
    sqlx::query(
        "insert into instagram_archive.library_posts \
         (source_id, user_ref, capture_id, canonical_url, collected_at) \
         values ($1, $2, $3, 'https://www.instagram.com/p/FINAL001/', now())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(owner)
    .bind(capture_id)
    .execute(pool)
    .await
    .expect("library post stores");
    sqlx::query(
        "insert into instagram_archive.capture_analysis_links \
         (capture_id, content_digest, completed_at) values ($1, $2, now())",
    )
    .bind(capture_id)
    .bind("synthetic-analysis-digest")
    .execute(pool)
    .await
    .expect("analysis link stores");
    sqlx::query(
        "insert into instagram_archive.capture_texts \
         (capture_id, text_hash, body, captured_at, received_at) \
         values ($1, $2, 'private caption', now(), now())",
    )
    .bind(capture_id)
    .bind(vec![0x33_u8; 32])
    .execute(pool)
    .await
    .expect("text stores");

    DeletionStore::new(&test.database)
        .apply(DeletionRequest {
            operation_id,
            user_ref: owner,
            target: DeletionTarget::Capture(capture_id),
        })
        .await
        .expect("final capture deletion succeeds");

    let counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "select \
           (select count(*) from instagram_archive.captures where capture_id = $1), \
           (select count(*) from instagram_archive.capture_notes where capture_id = $1), \
           (select count(*) from instagram_archive.capture_analysis_links where capture_id = $1), \
           (select count(*) from instagram_archive.capture_texts where capture_id = $1), \
           (select count(*) from instagram_archive.local_source_removals where operation_id = $2), \
           (select count(*) from instagram_archive.outbox \
            where subject = 'evt.social.source.removed.v1' and aggregate_id = $1)",
    )
    .bind(capture_id)
    .bind(operation_id)
    .fetch_one(pool)
    .await
    .expect("erasure counts read");
    assert_eq!(counts, (0, 0, 0, 0, 1, 1));
    let audit_json: String = sqlx::query_scalar(
        "select jsonb_build_object(\
           'operation', row_to_json(o), \
           'effects', coalesce(jsonb_agg(row_to_json(e)) filter (where e.operation_id is not null), '[]'))::text \
         from instagram_archive.deletion_operations o \
         left join instagram_archive.deletion_effects e using (operation_id) \
         where o.operation_id = $1 group by o.operation_id",
    )
    .bind(operation_id)
    .fetch_one(pool)
    .await
    .expect("content-free audit reads");
    for forbidden in ["instagram.com", "private caption", private_note] {
        assert!(!audit_json.contains(forbidden), "audit leaked {forbidden}");
    }

    test.cleanup().await.expect("cleanup must drop");
}
