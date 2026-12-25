#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! Domain library for the Ratatoskr Instagram bounded context.
//!
//! The foundation owns process configuration, telemetry bootstrap, and
//! application of the first-version `instagram_archive` schema. Explicit
//! capture intake with the text of a post, official account connection, and
//! supported own-media synchronization, and raw-first Instagram Data Export
//! intake are implemented.

/// Official-account refresh, downgrade, and revoke persistence.
pub mod account;
/// Knowledge completion intake and local capture-result linkage.
pub mod analysis_linkage;
/// The capability matrix: acquisition modes, support status, and authority
/// ceilings.
pub mod capability;
/// Total reconciliation of provider observations into per-account capabilities.
pub mod capability_reconciliation;
/// Explicit capture intake: submission identity, provenance, text and fact.
pub mod capture;
mod capture_text;
/// Provider-specific browser-command validation and capture handoff.
pub mod command_capture;
pub mod config;
/// Authenticated encryption for provider credential material.
pub mod credentials;
/// Authenticated raw-first Data Export receipt and durable import evidence.
pub mod data_export;
/// Parser-version Data Export reprocessing and dry-run/apply plans.
pub mod data_export_reprocessing;
/// The owned `PostgreSQL` pool and the embedded `instagram_archive` schema.
pub mod database;
/// The shared `reqwest` client builder and its TLS crypto provider.
mod http_client;
/// The captured and imported posts of one owner, and the data exports, as pages to read.
pub mod library;
/// Owner-bound OAuth begin and callback completion.
pub mod oauth;
/// Capability-gated scheduled synchronization of connected-account own media.
pub mod own_media;
/// Canonicalization of client-delivered Instagram URLs into stable permalinks.
pub mod permalink;
/// Complete owner-data inventory and privacy-deletion classifications.
pub mod privacy_deletion;
/// Official Meta Instagram Login adapter contract.
pub mod provider;
/// Durable pre-I/O accounting for official provider calls.
pub mod provider_budget;
/// Social-source publishing: snapshot construction, transactional outbox
/// appends, and what the outbox needs beside the relay of the runtime crate.
pub mod publishing;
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
    AdminConfig, BusConfig, Config, ConfigError, DataExportConfig, Limits, OAuthConfig,
    PublisherConfig, StorageConfig, TelemetryConfig, TombstoneConfig,
};
pub use database::{Database, PersistenceError};
pub use permalink::{CanonicalPermalink, PermalinkError, PermalinkKind};
pub use publishing::{FactKind, PRODUCER_NAME, PublishError, SOCIAL_PLATFORM, source_identity};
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
