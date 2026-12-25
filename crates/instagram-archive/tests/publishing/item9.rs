//! Item-9 publication and privacy-resurrection integration tests.

use super::*;

#[tokio::test]
async fn late_knowledge_completion_cannot_resurrect_a_privacy_removed_source() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let owner = Uuid::now_v7();
    let capture_id =
        submitted_capture(&test.database, owner, ClientSource::IosShareExtension).await;
    let (captured, _) = decoded_captured_payload(&test, capture_id).await;
    DeletionStore::new(&test.database)
        .apply(DeletionRequest {
            operation_id: Uuid::now_v7(),
            user_ref: owner,
            target: DeletionTarget::Capture(capture_id),
        })
        .await
        .expect("privacy deletion commits");
    let replacement_capture = Uuid::now_v7();
    sqlx::query(
        "insert into instagram_archive.captures \
         (capture_id, user_ref, canonical_url, acquisition_method, saved_authority, \
          client_source, status, captured_at) values ($1, $2, $3, 'share_extension', \
          'explicit_user_capture', 'ios_share_extension', 'preserved', now())",
    )
    .bind(replacement_capture)
    .bind(owner)
    .bind(REEL_PERMALINK)
    .execute(test.database.pool())
    .await
    .expect("late local intake recreates only a candidate row");

    let late_completion = completion_envelope(
        &SocialSourceAnalysisCompleted {
            owner: captured.source.owner,
            social_source_id: captured.source.social_source_id,
            content_digest: captured.source.content_digest,
            completed_at: captured.source.captured_at,
            extensions: Extensions::default(),
        },
        Uuid::now_v7(),
    );
    let outcome = test
        .database
        .ingest_analysis_completed(&late_completion)
        .await
        .expect("late completion remains a valid delivery");
    assert_eq!(
        outcome,
        ratatoskr_instagram_archive::AnalysisCompletionOutcome::Skipped
    );
    let links: i64 = sqlx::query_scalar(
        "select count(*) from instagram_archive.capture_analysis_links \
         where capture_id = $1",
    )
    .bind(replacement_capture)
    .fetch_one(test.database.pool())
    .await
    .expect("replacement linkage count reads");
    assert_eq!(links, 0, "privacy removal guard blocks resurrection");

    test.cleanup().await.expect("cleanup");
}
