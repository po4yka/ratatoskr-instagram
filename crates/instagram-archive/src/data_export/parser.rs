//! Versioned deterministic parser for the saved posts of an Instagram export.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::archive;
use super::saved_posts::{self, Caption};
use super::{ArchiveError, ArchiveInventory, ArchiveLimits, inspect_archive, read_archive_entry};

/// The end of the path of the one file that this parser reads. The folders above it vary.
const SAVED_POSTS: &str = "saved/saved_posts.json";
const DETECTED_LAYOUT: &str = "instagram-json-saved-posts";

/// Exact identifier persisted with output from the first supported parser.
pub const DATA_EXPORT_PARSER_ID: &str = "instagram-saved-posts-json-v1";

/// One normalized export observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedExportRecord {
    /// Stable Instagram shortcode identity.
    pub shortcode: String,
    /// Canonical Instagram permalink.
    pub canonical_url: String,
    /// Optional bounded display author supplied by the export.
    pub display_author: Option<String>,
    /// The caption, when the export holds a usable one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Provider-export observation timestamp in Unix seconds.
    pub observed_at_unix: i64,
    /// Acquisition method fixed by this adapter.
    pub acquisition_method: &'static str,
    /// Maximum authority established by an export observation.
    pub saved_authority: &'static str,
    /// Stable SHA-256 of canonical normalized record content.
    pub semantic_digest: String,
}

/// Unknown archive entry retained by reference to the immutable archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownExportEntry {
    /// Exact safely normalized entry identity.
    pub path: String,
    /// Declared compressed size.
    pub compressed_size: u64,
    /// Declared decompressed size.
    pub decompressed_size: u64,
    /// Whether the path is a provider media-tree reference, without MIME validation.
    pub media_reference: bool,
    /// Explicit byte-handling status; no separate media object is created.
    pub byte_status: &'static str,
}

/// Bounded unrecognized JSON record retained inside the known raw section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownExportRecord {
    /// Stable digest-derived evidence key, independent of JSON array order.
    pub evidence_key: String,
    /// SHA-256 of canonical JSON value bytes.
    pub semantic_digest: String,
    /// The JSON value, retained for a future parser version. A NUL character is replaced.
    pub raw: Value,
}

/// Closed parser warning carrying only a deterministic evidence identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParserWarning {
    /// Closed warning code.
    pub code: &'static str,
    /// Stable non-content evidence key.
    pub evidence_key: String,
}

/// Pure, sorted output of one versioned parser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedExport {
    /// Exact parser implementation identifier.
    pub parser_id: &'static str,
    /// Path of the recognized file in the archive.
    pub known_entry_path: String,
    /// Exact detected provider layout identifier.
    pub detected_layout: &'static str,
    /// Normalized records sorted by stable identity.
    pub records: Vec<ParsedExportRecord>,
    /// Categories actually observed in this archive.
    pub categories: Vec<String>,
    /// Unknown entries sorted by path and retained through the archive `BlobRef`.
    pub unknown_entries: Vec<UnknownExportEntry>,
    /// Unknown bounded records sorted by canonical digest/evidence key.
    pub unknown_records: Vec<UnknownExportRecord>,
    /// Typed warnings sorted by code/evidence identity.
    pub warnings: Vec<ParserWarning>,
    /// Semantic digest of the recognized bounded JSON section.
    pub known_entry_digest: String,
}

/// Closed version/layout/JSON parser refusal.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParserError {
    /// Archive safety validation or bounded entry read failed.
    #[error("archive safety refusal")]
    Archive(#[from] ArchiveError),
    /// The export was made as HTML.
    #[error("the export is HTML")]
    HtmlFormat,
    /// The archive holds no file of saved posts, for example one part of several.
    #[error("the archive holds no saved posts")]
    SavedPostsMissing,
    /// The archive holds more than one file of saved posts.
    #[error("the archive holds several exports")]
    SeveralExports,
    /// The file of saved posts has an unknown form.
    #[error("unsupported Instagram export layout")]
    UnsupportedLayout,
    /// The recognized bounded JSON section was malformed.
    #[error("invalid saved-post JSON")]
    InvalidJson,
}

impl ParserError {
    /// Closed database and telemetry failure spelling.
    #[must_use]
    pub const fn class(&self) -> &'static str {
        match self {
            Self::Archive(_) => "parser_archive_refused",
            Self::HtmlFormat => "parser_html_format",
            Self::SavedPostsMissing => "parser_saved_posts_missing",
            Self::SeveralExports => "parser_several_exports",
            Self::UnsupportedLayout => "parser_unsupported_layout",
            Self::InvalidJson => "parser_invalid_json",
        }
    }
}

/// Parses the saved posts of an export.
///
/// # Errors
///
/// Returns [`ParserError`] for unsafe archive input, an archive without one readable file of saved
/// posts, or malformed JSON in it.
pub fn parse_export(bytes: &[u8], limits: ArchiveLimits) -> Result<ParsedExport, ParserError> {
    let inventory = inspect_archive(bytes, limits)?;
    let path = saved_posts_path(&inventory)?;
    let json = read_archive_entry(bytes, &path, limits)?;
    parse_saved_posts(&json, path, inventory)
}

pub(super) fn parse_file(path: &Path, limits: ArchiveLimits) -> Result<ParsedExport, ParserError> {
    let inventory = archive::inspect_file(path, limits)?;
    let entry_path = saved_posts_path(&inventory)?;
    let json = archive::read_file_entry(path, &entry_path, limits)?;
    parse_saved_posts(&json, entry_path, inventory)
}

fn saved_posts_path(inventory: &ArchiveInventory) -> Result<String, ParserError> {
    let ends_with = |path: &str, end: &str| {
        path.strip_suffix(end)
            .is_some_and(|folders| folders.is_empty() || folders.ends_with('/'))
    };
    let paths = || inventory.entries.iter().map(|entry| entry.path.as_str());
    let mut found = paths().filter(|path| ends_with(path, SAVED_POSTS));
    match (found.next(), found.next()) {
        (Some(path), None) => Ok(path.to_owned()),
        (Some(_), Some(_)) => Err(ParserError::SeveralExports),
        (None, _) => {
            let has = |extension: &str| {
                paths().any(|path| {
                    Path::new(path)
                        .extension()
                        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
                })
            };
            let html = paths().any(|path| ends_with(path, "saved/saved_posts.html"))
                || (has("html") && !has("json"));
            Err(if html {
                ParserError::HtmlFormat
            } else {
                ParserError::SavedPostsMissing
            })
        }
    }
}

/// What the entries of the file gave, before the archive sections join.
#[derive(Default)]
struct Entries {
    records: Vec<ParsedExportRecord>,
    unknown: Vec<(&'static str, Value)>,
    warnings: Vec<ParserWarning>,
}

fn read_entries(bytes: &[u8]) -> Result<Entries, ParserError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|_| ParserError::InvalidJson)?;
    let (saved, others) = match root {
        Value::Array(saved) => (saved, serde_json::Map::new()),
        Value::Object(mut root) => match root.remove("saved_saved_media") {
            Some(Value::Array(saved)) => (saved, root),
            Some(_) => return Err(ParserError::InvalidJson),
            None => return Err(ParserError::UnsupportedLayout),
        },
        _ => return Err(ParserError::UnsupportedLayout),
    };
    let mut entries = Entries::default();
    let (mut unknown_label, mut unusable) = (false, false);
    for value in saved {
        match saved_posts::read(&value) {
            Ok(post) => {
                unknown_label |= post.caption == Caption::UnknownLabel;
                unusable |= post.caption == Caption::Unusable;
                entries.records.push(normalize(post)?);
            }
            Err(code) => entries.unknown.push((code, value)),
        }
    }
    for (found, code) in [
        (unknown_label, "caption_label_unknown"),
        (unusable, "caption_unusable"),
    ] {
        if found {
            entries.warnings.push(ParserWarning {
                code,
                evidence_key: "saved_posts".to_owned(),
            });
        }
    }
    // One record for each post: the newest entry, and of equal times the one with a text.
    entries.records.sort_by(|left, right| {
        left.shortcode
            .cmp(&right.shortcode)
            .then_with(|| right.observed_at_unix.cmp(&left.observed_at_unix))
            .then_with(|| right.text.is_some().cmp(&left.text.is_some()))
            .then_with(|| left.semantic_digest.cmp(&right.semantic_digest))
    });
    entries
        .records
        .dedup_by(|later, kept| later.shortcode == kept.shortcode);
    entries
        .unknown
        .extend(others.into_iter().map(|(field, value)| {
            let raw = serde_json::Map::from_iter([(field, value)]);
            ("unknown_saved_section_field", Value::Object(raw))
        }));
    Ok(entries)
}

fn normalize(post: saved_posts::SavedPost) -> Result<ParsedExportRecord, ParserError> {
    let text = match post.caption {
        Caption::Known(text) => Some(text),
        Caption::Absent | Caption::UnknownLabel | Caption::Unusable => None,
    };
    let semantic_digest = digest_json(&SemanticRecord {
        shortcode: &post.permalink.shortcode,
        canonical_url: &post.permalink.url,
        display_author: post.author.as_deref(),
        text: text.as_deref(),
        observed_at_unix: post.saved_at_unix,
        acquisition_method: "data_export",
        saved_authority: "export_observation",
    })?;
    Ok(ParsedExportRecord {
        shortcode: post.permalink.shortcode,
        canonical_url: post.permalink.url,
        display_author: post.author,
        text,
        observed_at_unix: post.saved_at_unix,
        acquisition_method: "data_export",
        saved_authority: "export_observation",
        semantic_digest,
    })
}

fn parse_saved_posts(
    bytes: &[u8],
    known_entry_path: String,
    inventory: ArchiveInventory,
) -> Result<ParsedExport, ParserError> {
    let Entries {
        records,
        unknown,
        mut warnings,
    } = read_entries(bytes)?;
    let mut unknown = unknown
        .into_iter()
        .map(|(code, raw)| Ok((code, digest_json(&raw)?, saved_posts::storable(&raw))))
        .collect::<Result<Vec<_>, ParserError>>()?;
    unknown.sort_by(|left, right| left.1.cmp(&right.1));
    let mut unknown_records = Vec::with_capacity(unknown.len());
    for (ordinal, (code, semantic_digest, raw)) in unknown.into_iter().enumerate() {
        let evidence_key = format!("unknown_record:{semantic_digest}:{ordinal}");
        warnings.push(ParserWarning {
            code,
            evidence_key: evidence_key.clone(),
        });
        unknown_records.push(UnknownExportRecord {
            evidence_key,
            semantic_digest,
            raw,
        });
    }
    let mut unknown_entries = inventory
        .entries
        .into_iter()
        .filter(|entry| entry.path != known_entry_path)
        .map(|entry| {
            let media_reference = media_reference_path(&entry.path);
            UnknownExportEntry {
                path: entry.path,
                compressed_size: entry.compressed_size,
                decompressed_size: entry.decompressed_size,
                media_reference,
                byte_status: if media_reference {
                    "not_archived_separately"
                } else {
                    "not_applicable"
                },
            }
        })
        .collect::<Vec<_>>();
    unknown_entries.sort_by(|left, right| left.path.cmp(&right.path));
    warnings.extend(unknown_entries.iter().map(|entry| ParserWarning {
        code: "unknown_archive_section",
        evidence_key: format!("entry:{}", entry.path),
    }));
    warnings.extend(
        unknown_entries
            .iter()
            .filter(|entry| entry.media_reference)
            .map(|entry| ParserWarning {
                code: "media_bytes_reference_only",
                evidence_key: format!("entry:{}", entry.path),
            }),
    );
    warnings.sort_by(|left, right| {
        left.code
            .cmp(right.code)
            .then_with(|| left.evidence_key.cmp(&right.evidence_key))
    });
    let known_entry_digest = digest_json(&(&records, &unknown_records))?;
    Ok(ParsedExport {
        parser_id: DATA_EXPORT_PARSER_ID,
        known_entry_path,
        detected_layout: DETECTED_LAYOUT,
        records,
        categories: vec!["saved_posts".to_owned()],
        unknown_entries,
        unknown_records,
        warnings,
        known_entry_digest,
    })
}

fn media_reference_path(path: &str) -> bool {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    path.starts_with("media/")
        && extension.as_deref().is_some_and(|extension| {
            matches!(
                extension,
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "mp4" | "mov"
            )
        })
}

fn digest_json<T: Serialize>(value: &T) -> Result<String, ParserError> {
    let bytes = serde_json::to_vec(value).map_err(|_| ParserError::InvalidJson)?;
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    Ok(output)
}

#[derive(Serialize)]
struct SemanticRecord<'a> {
    shortcode: &'a str,
    canonical_url: &'a str,
    display_author: Option<&'a str>,
    text: Option<&'a str>,
    observed_at_unix: i64,
    acquisition_method: &'static str,
    saved_authority: &'static str,
}
