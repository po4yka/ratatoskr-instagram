//! Owner-scoped `SocialSource` facts built from Data Export observations.

use ratatoskr_error_contracts::{ErrorCode, WarningEnvelope};
use ratatoskr_identifiers::{
    BlobRef, ContentDigest, DigestAlgorithm, DigestHex, EntityLocalId, Extensions, IdentifierError,
    SafeMessage,
};
use ratatoskr_social_contracts::{
    AcquisitionMethod, CaptureCompleteness, Platform, PostPermalink, PostText, SavedAuthority,
    SocialSourceCaptured, SocialSourceSnapshot, SocialSourceUpdated, UpstreamAvailability,
};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    FactKind, PublishError, SOCIAL_PLATFORM, envelope_value_at, export_source_identity,
    instant_from_time, owner_ref, parse_source_id, snapshot_content_digest, text_violation,
    violation,
};

/// What the exports of one owner say about a post.
#[derive(Debug, Clone)]
pub(crate) struct ObservedPost {
    pub(crate) owner: Uuid,
    pub(crate) media_id: Uuid,
    pub(crate) provider_id: String,
    pub(crate) permalink: String,
    pub(crate) text: Option<String>,
    /// The archive that gave the observation.
    pub(crate) archive: BlobRef,
    /// When the service received that archive.
    pub(crate) observed_at: time::OffsetDateTime,
}

impl ObservedPost {
    /// The digest of what a fact about this post states.
    pub(crate) fn digest(&self) -> Result<String, PublishError> {
        Ok(self.snapshot()?.content_digest.hex.to_string())
    }

    /// Queues the fact in the caller's transaction.
    pub(crate) async fn append_fact(
        &self,
        transaction: &mut PgConnection,
        kind: FactKind,
    ) -> Result<(), PublishError> {
        let source = self.snapshot()?;
        let source_id = export_source_identity(self.owner, &self.provider_id);
        let source_uuid = source_id.to_string();
        let owner = self.owner.to_string();
        let occurred_at = source.captured_at;
        let extensions = Extensions::default();
        let envelope = match kind {
            FactKind::Captured => envelope_value_at(
                &SocialSourceCaptured {
                    source,
                    operation_id: None,
                    extensions,
                },
                &source_uuid,
                &owner,
                occurred_at,
            ),
            FactKind::Updated => envelope_value_at(
                &SocialSourceUpdated {
                    source,
                    operation_id: None,
                    extensions,
                },
                &source_uuid,
                &owner,
                occurred_at,
            ),
        }?;
        super::outbox::append(transaction, "media", source_id, envelope).await?;
        Ok(())
    }

    fn snapshot(&self) -> Result<SocialSourceSnapshot, PublishError> {
        let media_id = self.media_id;
        let refused = |error: IdentifierError| violation(media_id, &error);
        let source_id = export_source_identity(self.owner, &self.provider_id);
        let mut snapshot = SocialSourceSnapshot {
            social_source_id: parse_source_id(source_id, media_id)?,
            platform: Platform::parse(SOCIAL_PLATFORM).map_err(refused)?,
            external_post_id: EntityLocalId::parse(&self.provider_id).map_err(refused)?,
            permalink: Some(PostPermalink::parse(&self.permalink).map_err(refused)?),
            owner: owner_ref(self.owner, media_id)?,
            author: None,
            published_at: None,
            captured_at: instant_from_time(self.observed_at, media_id)?,
            text: self
                .text
                .as_deref()
                .map(PostText::parse)
                .transpose()
                .map_err(refused)?,
            media: Vec::new(),
            relations: Vec::new(),
            folders: Vec::new(),
            // Replaced below, as for a capture.
            content_digest: ContentDigest {
                algorithm: DigestAlgorithm::Sha256,
                hex: DigestHex::parse(&crate::hex_encode(&[0; 32])).map_err(refused)?,
            },
            raw_blob: Some(self.archive.clone()),
            acquisition: AcquisitionMethod::DataExport,
            saved_authority: SavedAuthority::ExportObservation,
            completeness: CaptureCompleteness::Partial,
            upstream_availability: UpstreamAvailability::Available,
            checkpoint: None,
            warnings: vec![partial_warning()],
            extensions: Extensions::default(),
        };
        snapshot.content_digest = snapshot_content_digest(&snapshot);
        snapshot
            .validate()
            .map_err(|error| text_violation(media_id, error))?;
        Ok(snapshot)
    }
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals fail loudly if their grammar changes"
)]
fn partial_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.export_observation_partial")
            .expect("static warning code parses"),
        message: SafeMessage::parse(
            "Data Export observation: media bytes and current upstream availability are not verified.",
        )
        .expect("static warning message parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}
