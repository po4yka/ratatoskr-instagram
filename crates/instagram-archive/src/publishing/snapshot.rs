//! The snapshot of one source, read back from the rows of its capture and of its own post.
//!
//! A source can have both rows: the owner captured a post that is also theirs. Then the caption that
//! Meta states wins over the text that a browser read from the page, because Meta is the better
//! evidence about a post of the connected account. The text of the page stays when Meta states no
//! caption.

use ratatoskr_error_contracts::{ErrorCode, WarningEnvelope};
use ratatoskr_identifiers::{
    ContentDigest, DigestAlgorithm, DigestHex, EntityLocalId, Extensions, SafeMessage,
};
use ratatoskr_social_contracts::{
    AcquisitionMethod, CaptureCompleteness, Platform, PostPermalink, PostText, SavedAuthority,
    SocialSourceSnapshot, UpstreamAvailability,
};
use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgConnection, Row as _};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    PublishError, SOCIAL_PLATFORM, instant_from_time, owner_ref, parse_source_id,
    snapshot_content_digest, source_identity, violation,
};
use crate::capture_text;

/// The rows of one source. At least one of the two lanes has its members.
struct SourceRows {
    user_ref: Uuid,
    permalink: String,
    acquisition_method: Option<String>,
    captured_at: Option<OffsetDateTime>,
    caption: Option<String>,
    published_at: Option<OffsetDateTime>,
    observed_at: Option<OffsetDateTime>,
}

impl FromRow<'_, PgRow> for SourceRows {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            user_ref: row.try_get("user_ref")?,
            permalink: row.try_get("permalink")?,
            acquisition_method: row.try_get("acquisition_method")?,
            captured_at: row.try_get("captured_at")?,
            caption: row.try_get("caption")?,
            published_at: row.try_get("published_at")?,
            observed_at: row.try_get("observed_at")?,
        })
    }
}

/// What a snapshot says about the text, and what proves it.
struct Evidence {
    text: Option<String>,
    acquisition: AcquisitionMethod,
    authority: SavedAuthority,
}

/// Whether the snapshot of `capture_id` has a text, so that Knowledge has something to analyse.
pub(crate) async fn has_text(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "select exists (select 1 from instagram_archive.capture_texts where capture_id = $1) \
             or exists (select 1 from instagram_archive.own_posts own \
                        join instagram_archive.captures capture \
                          on capture.user_ref = own.user_ref and capture.shortcode = own.shortcode \
                        where capture.capture_id = $1 and own.caption is not null)",
    )
    .bind(capture_id)
    .fetch_one(connection)
    .await
}

/// The snapshot of a captured source, with what Meta stated about the post when it is an own post.
pub(super) async fn of_capture(
    connection: &mut PgConnection,
    capture_id: Uuid,
) -> Result<SocialSourceSnapshot, PublishError> {
    let rows: SourceRows = sqlx::query_as(
        "select capture.user_ref, coalesce(own.permalink, capture.canonical_url) as permalink, \
                capture.acquisition_method, capture.captured_at, own.caption, own.published_at, \
                own.observed_at \
         from instagram_archive.captures capture \
         left join instagram_archive.own_posts own \
           on own.user_ref = capture.user_ref and own.shortcode = capture.shortcode \
         where capture.capture_id = $1",
    )
    .bind(capture_id)
    .fetch_one(&mut *connection)
    .await?;
    let text = capture_text::current(connection, capture_id).await?;
    build(rows, text, capture_id)
}

/// The snapshot of an own post that has no capture.
pub(super) async fn of_own_post(
    connection: &mut PgConnection,
    own_post_id: Uuid,
) -> Result<SocialSourceSnapshot, PublishError> {
    let rows: SourceRows = sqlx::query_as(
        "select user_ref, permalink, null::text as acquisition_method, \
                null::timestamptz as captured_at, caption, published_at, observed_at \
         from instagram_archive.own_posts where own_post_id = $1",
    )
    .bind(own_post_id)
    .fetch_one(connection)
    .await?;
    build(rows, None, own_post_id)
}

fn build(
    rows: SourceRows,
    captured_text: Option<capture_text::CurrentText>,
    aggregate_id: Uuid,
) -> Result<SocialSourceSnapshot, PublishError> {
    let permalink = crate::permalink::canonicalize(&rows.permalink)
        .map_err(|_| PublishError::InvalidStoredPermalink(aggregate_id))?;
    let observed_at = [
        rows.captured_at,
        rows.observed_at,
        captured_text.as_ref().map(|text| text.captured_at),
    ]
    .into_iter()
    .flatten()
    .max()
    .ok_or(PublishError::InvalidStoredPermalink(aggregate_id))?;
    let is_own_post = rows.observed_at.is_some();
    let evidence = weigh(
        rows.caption,
        captured_text.map(|text| text.body),
        is_own_post,
        rows.acquisition_method.as_deref(),
        aggregate_id,
    )?;
    let mut warnings = vec![media_warning()];
    // Meta stated that an own post without a caption has none, so no text is missing there.
    if evidence.text.is_none() && !is_own_post {
        warnings.push(text_warning());
    }

    let refused = |error| violation(aggregate_id, &error);
    let mut snapshot = SocialSourceSnapshot {
        social_source_id: parse_source_id(
            source_identity(rows.user_ref, &permalink.url),
            aggregate_id,
        )?,
        platform: Platform::parse(SOCIAL_PLATFORM).map_err(refused)?,
        external_post_id: EntityLocalId::parse(&permalink.shortcode).map_err(refused)?,
        permalink: Some(PostPermalink::parse(&permalink.url).map_err(refused)?),
        owner: owner_ref(rows.user_ref, aggregate_id)?,
        author: None,
        published_at: rows
            .published_at
            .map(|published_at| instant_from_time(published_at, aggregate_id))
            .transpose()?,
        captured_at: instant_from_time(observed_at, aggregate_id)?,
        text: evidence
            .text
            .map(|text| PostText::parse(&text))
            .transpose()
            .map_err(|_| {
                PublishError::ContractViolation(aggregate_id, "the stored text".to_owned())
            })?,
        media: Vec::new(),
        relations: Vec::new(),
        folders: Vec::new(),
        // Replaced below by the digest of the snapshot itself, which needs every other field.
        content_digest: ContentDigest {
            algorithm: DigestAlgorithm::Sha256,
            hex: DigestHex::parse(&crate::hex_encode(&[0; 32])).map_err(refused)?,
        },
        // The answer of Meta stays in this service, and no other lane has one.
        raw_blob: None,
        acquisition: evidence.acquisition,
        saved_authority: evidence.authority,
        completeness: CaptureCompleteness::Partial,
        // Nobody asks the provider about a captured post. The contract has no value for that, and no
        // value of it says that the post is gone; the warning of a link without a text states the
        // gap.
        upstream_availability: UpstreamAvailability::Available,
        checkpoint: None,
        warnings,
        extensions: Extensions::default(),
    };
    snapshot.content_digest = snapshot_content_digest(&snapshot);
    Ok(snapshot)
}

/// Decides which text the snapshot states. The read routes make the same decision in SQL.
fn weigh(
    caption: Option<String>,
    captured_text: Option<String>,
    is_own_post: bool,
    capture_method: Option<&str>,
    aggregate_id: Uuid,
) -> Result<Evidence, PublishError> {
    Ok(match (caption, captured_text) {
        // The extension of the owner read the text from the open post, so the text is what this
        // capture proves then, whatever the way of the first link was.
        (None, Some(text)) => Evidence {
            text: Some(text),
            acquisition: AcquisitionMethod::BrowserExtension,
            authority: SavedAuthority::ExplicitUserCapture,
        },
        (caption, _) if is_own_post => Evidence {
            text: caption,
            acquisition: AcquisitionMethod::OfficialApi,
            authority: SavedAuthority::AuthoritativePlatformState,
        },
        _ => Evidence {
            text: None,
            acquisition: acquisition_from_token(aggregate_id, capture_method.unwrap_or_default())?,
            authority: SavedAuthority::ExplicitUserCapture,
        },
    })
}

/// Maps the stored acquisition token to the contract vocabulary; an unknown token fails
/// construction rather than being coerced.
fn acquisition_from_token(
    aggregate_id: Uuid,
    token: &str,
) -> Result<AcquisitionMethod, PublishError> {
    Ok(match token {
        "official_api" => AcquisitionMethod::OfficialApi,
        "share_extension" => AcquisitionMethod::ShareExtension,
        "browser_extension" => AcquisitionMethod::BrowserExtension,
        "sent_link" => AcquisitionMethod::SentLink,
        "public_resolution" => AcquisitionMethod::PublicResolution,
        "data_export" => AcquisitionMethod::DataExport,
        "legacy_import" => AcquisitionMethod::LegacyImport,
        other => {
            return Err(PublishError::ContractViolation(
                aggregate_id,
                format!("unknown acquisition token {other}"),
            ));
        }
    })
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals; a typo fails this test loudly instead of publishing"
)]
fn media_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.media_not_archived")
            .expect("a static code literal parses"),
        message: SafeMessage::parse(
            "Metadata-only capture: media bytes are not archived under the current media policy.",
        )
        .expect("a static message literal parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "static contract literals; a typo fails every publishing test"
)]
fn text_warning() -> WarningEnvelope {
    WarningEnvelope {
        code: ErrorCode::parse("social.source.text_not_captured")
            .expect("a static code literal parses"),
        message: SafeMessage::parse(
            "Saved link: the text and the current availability of the post are not verified.",
        )
        .expect("a static message literal parses"),
        field_path: None,
        extensions: Extensions::default(),
    }
}
