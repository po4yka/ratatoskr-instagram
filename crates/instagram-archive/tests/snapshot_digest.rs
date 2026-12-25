//! The content digest and the observation time of an Instagram fact describe the post
//! (XR-021 CONTRACTS.md R5-09): a changed text is a new fact that Knowledge admits as current, and
//! a completion links only the digest that is current.
//!
//! Every test runs against a disposable `PostgreSQL` database.

use std::path::Path;

use ratatoskr_event_envelope::EventEnvelope;
use ratatoskr_identifiers::Extensions;
use ratatoskr_instagram_archive::capture::{CaptureRequest, CaptureSubmission, ClientSource};
use ratatoskr_instagram_archive::publishing::snapshot_content_digest;
use ratatoskr_instagram_archive::test_support::TestDatabase;
use ratatoskr_instagram_archive::{AnalysisCompletionOutcome, Database, StatedText};
use ratatoskr_social_contracts::{
    PostText, SocialSourceAnalysisCompleted, SocialSourceCaptured, SocialSourceSnapshot,
    SocialSourceUpdated, UpstreamAvailability,
};
use sha2::Digest as _;
use time::OffsetDateTime;
use uuid::Uuid;

const REEL_PERMALINK: &str = "https://www.instagram.com/reel/Csynthetic1/";

/// The golden preimage of the digest of the captured text: the canonical JSON of what the
/// snapshot states, pinned byte for byte so a change to the rendering fails here instead of
/// silently re-keying every analysis.
const GOLDEN_PREIMAGE: &str = "{\n  \"domain\": \"instagram.snapshot-content\",\n  \"permalink\": \"https://www.instagram.com/reel/Csynthetic1/\",\n  \"external_post_id\": \"Csynthetic1\",\n  \"caption\": \"The first text\",\n  \"upstream\": \"available\",\n  \"media\": []\n}\n";

/// One published fact of a capture, decoded.
struct Fact {
    source: SocialSourceSnapshot,
}

fn after_epoch(seconds: i64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds)
}

#[expect(
    clippy::expect_used,
    reason = "integration-test helper: an intake refusal fails the test"
)]
async fn submitted(database: &Database, owner: Uuid, text: &str, at: i64) -> Uuid {
    let submission = database
        .submit_capture(&CaptureRequest {
            user_ref: owner,
            url: REEL_PERMALINK.to_owned(),
            captured_at: after_epoch(at),
            issued_at: OffsetDateTime::UNIX_EPOCH,
            client_source: ClientSource::BrowserExtension,
            text: StatedText::new(text),
            note: None,
            client_idempotency_key: None,
        })
        .await
        .expect("intake accepts a canonical reel permalink");
    match submission {
        CaptureSubmission::Created(record) | CaptureSubmission::Reused(record) => record.capture_id,
    }
}

/// Captures the post with its first text and returns the capture.
async fn captured_post(test: &TestDatabase, owner: Uuid) -> Uuid {
    submitted(&test.database, owner, "The first text", 0).await
}

/// Every fact of the capture, oldest first.
#[expect(
    clippy::expect_used,
    reason = "integration-test helper: a malformed fact fails the test"
)]
async fn facts(test: &TestDatabase, capture_id: Uuid) -> Vec<Fact> {
    let rows: Vec<(serde_json::Value,)> = sqlx::query_as(
        "select payload from instagram_archive.outbox \
         where aggregate_type = 'capture' and aggregate_id = $1 order by position",
    )
    .bind(capture_id)
    .fetch_all(test.database.pool())
    .await
    .expect("the outbox answers");
    rows.into_iter()
        .map(|(payload,)| {
            let bytes = serde_json::to_vec(&payload).expect("the payload re-serializes");
            let envelope = EventEnvelope::from_json(&bytes).expect("a stored envelope parses");
            let event_type = envelope.event_type.to_string();
            let source = if event_type == "social.source.captured.v1" {
                envelope
                    .payload_as::<SocialSourceCaptured>()
                    .expect("a captured fact decodes")
                    .source
            } else {
                envelope
                    .payload_as::<SocialSourceUpdated>()
                    .expect("an updated fact decodes")
                    .source
            };
            Fact { source }
        })
        .collect()
}

#[expect(
    clippy::expect_used,
    reason = "test helper: a valid canonical envelope is required by the contract"
)]
fn completion_envelope(payload: &SocialSourceAnalysisCompleted) -> Vec<u8> {
    let owner = payload.owner.to_string();
    let template = serde_json::json!({
        "event_id": Uuid::now_v7().to_string(),
        "event_type": "knowledge.analysis.completed.v1",
        "occurred_at": payload.completed_at.to_wire(),
        "producer": "ratatoskr-knowledge",
        "aggregate_id": format!("social_source:{}", payload.social_source_id),
        "correlation_id": owner,
        "tenant_id": payload.owner.to_string(),
        "schema_version": 1,
        "payload": {}
    });
    let mut envelope = EventEnvelope::from_json(
        serde_json::to_vec(&template)
            .expect("template serializes")
            .as_slice(),
    )
    .expect("template parses");
    envelope.set_payload(payload).expect("typed payload sets");
    envelope
        .to_canonical_json()
        .expect("canonical envelope renders")
        .into_bytes()
}

fn completion_for(fact: &Fact) -> SocialSourceAnalysisCompleted {
    SocialSourceAnalysisCompleted {
        owner: fact.source.owner,
        social_source_id: fact.source.social_source_id,
        content_digest: fact.source.content_digest.clone(),
        completed_at: fact.source.captured_at,
        extensions: Extensions::default(),
    }
}

#[tokio::test]
async fn the_digest_describes_the_post() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let capture_id = captured_post(&test, Uuid::now_v7()).await;
    let published = facts(&test, capture_id).await;
    let source = &published[0].source;

    let mut other_caption = source.clone();
    other_caption.text = Some(PostText::parse("The caption was edited").expect("a caption"));
    let mut deleted = source.clone();
    deleted.upstream_availability = UpstreamAvailability::DeletedUpstream;

    let original = snapshot_content_digest(source);
    let edited = snapshot_content_digest(&other_caption);
    let removed = snapshot_content_digest(&deleted);
    assert_ne!(original, edited, "a changed caption is a different digest");
    assert_ne!(
        original, removed,
        "a post deleted upstream is a different digest"
    );
    assert_ne!(
        edited, removed,
        "the caption and the deletion are different facts"
    );
    assert_eq!(
        original,
        snapshot_content_digest(&source.clone()),
        "two builds of the same stored rows have equal digests"
    );
    assert_eq!(
        source.content_digest, original,
        "the published digest is the digest of the published snapshot"
    );
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn the_preimage_bytes_are_fixed() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let capture_id = captured_post(&test, Uuid::now_v7()).await;
    let published = facts(&test, capture_id).await;

    let expected: String = sha2::Sha256::digest(GOLDEN_PREIMAGE.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
            hex
        });
    assert_eq!(
        published[0].source.content_digest.hex.to_string(),
        expected,
        "the digest is the SHA-256 of the golden canonical JSON preimage"
    );
    test.cleanup().await.expect("cleanup");
}

#[tokio::test]
async fn a_stale_completion_does_not_link_and_the_new_digest_does() {
    let test = TestDatabase::create().await.expect("a fresh test database");
    let owner = Uuid::now_v7();
    let capture_id = captured_post(&test, owner).await;
    submitted(&test.database, owner, "The edited text", 90).await;
    let published = facts(&test, capture_id).await;

    let stale = test
        .database
        .ingest_analysis_completed(&completion_envelope(&completion_for(&published[0])))
        .await
        .expect("a stale completion is accepted and skipped");
    assert_eq!(stale, AnalysisCompletionOutcome::Skipped);
    let current = test
        .database
        .ingest_analysis_completed(&completion_envelope(&completion_for(&published[1])))
        .await
        .expect("the current completion is accepted");
    assert_eq!(current, AnalysisCompletionOutcome::Linked);

    let links: Vec<(String,)> = sqlx::query_as(
        "select content_digest from instagram_archive.capture_analysis_links where capture_id = $1",
    )
    .bind(capture_id)
    .fetch_all(test.database.pool())
    .await
    .expect("the links answer");
    assert_eq!(
        links,
        vec![(published[1].source.content_digest.hex.to_string(),)],
        "only the current digest is linked, and it is the one stored"
    );
    test.cleanup().await.expect("cleanup");
}

#[test]
fn no_constant_digest_remains() {
    fn scan(directory: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(directory).expect("the source directory reads") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                scan(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).expect("a source file reads");
                if text.contains("oembed-metadata-only") || text.contains("fn content_digest(") {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    let mut found = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.is_empty(), "a constant digest remains in {found:?}");
}
