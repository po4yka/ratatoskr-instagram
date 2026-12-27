#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! Domain library for the Ratatoskr Instagram bounded context.
//!
//! The foundation owns process configuration, telemetry bootstrap, and
//! application of the first-version `instagram_archive` schema. Explicit
//! capture intake with the text of a post and raw-first Instagram Data Export
//! intake are implemented. The service sends no request to Instagram or Meta.

/// Knowledge completion intake and local capture-result linkage.
pub mod analysis_linkage;
/// The capability matrix: acquisition modes, support status, and authority
/// ceilings.
pub mod capability;
/// Explicit capture intake: submission identity, provenance, text and fact.
pub mod capture;
mod capture_text;
/// Provider-specific browser-command validation and capture handoff.
pub mod command_capture;
pub mod config;
/// Authenticated raw-first Data Export receipt and durable import evidence.
pub mod data_export;
/// Parser-version Data Export reprocessing and dry-run/apply plans.
pub mod data_export_reprocessing;
/// The owned `PostgreSQL` pool and the embedded `instagram_archive` schema.
pub mod database;
/// The captured and imported posts of one owner, and the data exports, as pages to read.
pub mod library;
/// Canonicalization of client-delivered Instagram URLs into stable permalinks.
pub mod permalink;
/// Complete owner-data inventory and privacy-deletion classifications.
pub mod privacy_deletion;
/// Social-source publishing: snapshot construction, transactional outbox
/// appends, and what the outbox needs beside the relay of the runtime crate.
pub mod publishing;
mod restatement;
pub mod telemetry;
/// Local tombstones and `social.source.removed.v1` publication.
pub mod tombstone;

pub use analysis_linkage::{AnalysisCompletionError, AnalysisCompletionOutcome};
pub use capability::{
    AcquisitionMode, ModeCapability, NATIVE_SAVED_LIST_SYNC, NativeSavedSupport, SavedAuthority,
    SupportStatus,
};
pub use capture_text::StatedText;
pub use command_capture::{
    BROWSER_CAPTURE_CONSUMER, BrowserCaptureCommand, BrowserCaptureHandler, BrowserCaptureIngested,
    CommandCaptureError, decode_browser_capture_command,
};
pub use config::{
    AdminConfig, BusConfig, Config, ConfigError, DataExportConfig, Limits, PublisherConfig,
    StorageConfig, TelemetryConfig, TombstoneConfig,
};
pub use database::{Database, PersistenceError};
pub use permalink::{CanonicalPermalink, PermalinkError, PermalinkKind};
pub use publishing::{FactKind, PRODUCER_NAME, PublishError, SOCIAL_PLATFORM, source_identity};
pub use restatement::{Restatement, RestatementError};
pub use telemetry::{TelemetryError, TelemetryGuard, init_telemetry};
pub use tombstone::{TombstoneError, TombstoneOutcome};

#[cfg(feature = "test-support")]
pub mod test_support;

/// Renders bytes as lowercase hexadecimal.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}
