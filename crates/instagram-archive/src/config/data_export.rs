//! Closed configuration of the Data Export intake.

use std::path::PathBuf;

use ratatoskr_social_contracts::data_export_receipt::MAX_ARCHIVE_BYTES;
use serde::Serialize;

use super::{Violation, parse_positive, validate_range};

/// Immutable Data Export intake and hostile-archive limits.
#[derive(Debug, Clone, Serialize)]
pub struct DataExportConfig {
    /// Whether archive receipt and worker processing are enabled.
    pub enabled: bool,
    /// Private content-addressed archive object root.
    pub blob_root: Option<PathBuf>,
    /// Private create-new upload staging root.
    pub staging_root: Option<PathBuf>,
    /// Largest accepted upload body.
    pub max_body_bytes: u64,
    /// Largest accepted ZIP entry count.
    pub max_entries: usize,
    /// Largest accepted raw ZIP entry-name length.
    pub max_entry_path_bytes: usize,
    /// Largest accepted normalized path depth.
    pub max_path_depth: usize,
    /// Largest cumulative declared compressed entry bytes.
    pub max_total_compressed_bytes: u64,
    /// Largest cumulative emitted decompressed bytes.
    pub max_total_decompressed_bytes: u64,
    /// Largest emitted bytes from one entry.
    pub max_entry_decompressed_bytes: u64,
    /// Largest permitted decompressed-to-compressed byte ratio.
    pub max_compression_ratio: u64,
    /// Milliseconds between bounded worker passes.
    pub worker_poll_interval_ms: u64,
    /// Maximum runs claimed in one worker pass.
    pub worker_batch_size: u32,
    /// Facts of imported posts that one owner sends to analysis in one hour.
    pub facts_per_hour: u32,
}

impl Default for DataExportConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            blob_root: None,
            staging_root: None,
            max_body_bytes: MAX_ARCHIVE_BYTES,
            max_entries: 20_000,
            max_entry_path_bytes: 1_024,
            max_path_depth: 12,
            max_total_compressed_bytes: MAX_ARCHIVE_BYTES,
            max_total_decompressed_bytes: 20 * 1024 * 1024 * 1024,
            max_entry_decompressed_bytes: 64 * 1024 * 1024,
            max_compression_ratio: 200,
            worker_poll_interval_ms: 1_000,
            worker_batch_size: 4,
            facts_per_hour: 20,
        }
    }
}

impl DataExportConfig {
    #[expect(
        clippy::too_many_lines,
        reason = "one validation inventory keeps every finite Data Export bound reviewable together"
    )]
    pub(super) fn validate(&self, violations: &mut Vec<Violation>) {
        if self.enabled {
            for (present, key, rule) in [
                (
                    self.blob_root.is_some(),
                    "RATATOSKR__DATA_EXPORT__BLOB_ROOT",
                    "is required when Data Export intake is enabled",
                ),
                (
                    self.staging_root.is_some(),
                    "RATATOSKR__DATA_EXPORT__STAGING_ROOT",
                    "is required when Data Export intake is enabled",
                ),
            ] {
                if !present {
                    violations.push(Violation {
                        key: key.to_owned(),
                        rule,
                    });
                }
            }
        }
        if self
            .blob_root
            .as_ref()
            .zip(self.staging_root.as_ref())
            .is_some_and(|(blob, staging)| {
                blob == staging || blob.starts_with(staging) || staging.starts_with(blob)
            })
        {
            violations.push(Violation {
                key: "RATATOSKR__DATA_EXPORT__STAGING_ROOT".to_owned(),
                rule: "must be disjoint from the immutable blob root",
            });
        }
        for (value, minimum, maximum, key) in [
            (
                self.max_body_bytes,
                1_024,
                MAX_ARCHIVE_BYTES,
                "RATATOSKR__DATA_EXPORT__MAX_BODY_BYTES",
            ),
            (
                u64::try_from(self.max_entries).unwrap_or(u64::MAX),
                1,
                100_000,
                "RATATOSKR__DATA_EXPORT__MAX_ENTRIES",
            ),
            (
                u64::try_from(self.max_entry_path_bytes).unwrap_or(u64::MAX),
                16,
                4_096,
                "RATATOSKR__DATA_EXPORT__MAX_ENTRY_PATH_BYTES",
            ),
            (
                u64::try_from(self.max_path_depth).unwrap_or(u64::MAX),
                1,
                32,
                "RATATOSKR__DATA_EXPORT__MAX_PATH_DEPTH",
            ),
            (
                self.max_total_compressed_bytes,
                1_024,
                MAX_ARCHIVE_BYTES,
                "RATATOSKR__DATA_EXPORT__MAX_TOTAL_COMPRESSED_BYTES",
            ),
            (
                self.max_total_decompressed_bytes,
                1_024,
                100 * 1024 * 1024 * 1024,
                "RATATOSKR__DATA_EXPORT__MAX_TOTAL_DECOMPRESSED_BYTES",
            ),
            (
                self.max_entry_decompressed_bytes,
                1_024,
                1024 * 1024 * 1024,
                "RATATOSKR__DATA_EXPORT__MAX_ENTRY_DECOMPRESSED_BYTES",
            ),
            (
                self.max_compression_ratio,
                1,
                1_000,
                "RATATOSKR__DATA_EXPORT__MAX_COMPRESSION_RATIO",
            ),
            (
                self.worker_poll_interval_ms,
                100,
                60_000,
                "RATATOSKR__DATA_EXPORT__WORKER_POLL_INTERVAL_MS",
            ),
            (
                u64::from(self.worker_batch_size),
                1,
                100,
                "RATATOSKR__DATA_EXPORT__WORKER_BATCH_SIZE",
            ),
            (
                u64::from(self.facts_per_hour),
                1,
                500,
                "RATATOSKR__DATA_EXPORT__FACTS_PER_HOUR",
            ),
        ] {
            validate_range(value, minimum, maximum, key, violations);
        }
        for (valid, key, rule) in [
            (
                self.max_total_compressed_bytes <= self.max_body_bytes,
                "RATATOSKR__DATA_EXPORT__MAX_TOTAL_COMPRESSED_BYTES",
                "must not exceed the upload body limit",
            ),
            (
                self.max_entry_decompressed_bytes <= self.max_total_decompressed_bytes,
                "RATATOSKR__DATA_EXPORT__MAX_ENTRY_DECOMPRESSED_BYTES",
                "must not exceed the total decompressed limit",
            ),
        ] {
            if !valid {
                violations.push(Violation {
                    key: key.to_owned(),
                    rule,
                });
            }
        }
    }

    pub(super) fn apply_environment(
        &mut self,
        key: &str,
        value: &str,
        violations: &mut Vec<Violation>,
    ) {
        let refused = |rule| Violation {
            key: key.to_owned(),
            rule,
        };
        match key {
            "RATATOSKR__DATA_EXPORT__ENABLED" => match value {
                "true" => self.enabled = true,
                "false" => self.enabled = false,
                _ => violations.push(refused("must be true or false")),
            },
            "RATATOSKR__DATA_EXPORT__BLOB_ROOT" => {
                self.blob_root = private_absolute_path(key, value, violations);
            }
            "RATATOSKR__DATA_EXPORT__STAGING_ROOT" => {
                self.staging_root = private_absolute_path(key, value, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_BODY_BYTES" => {
                apply_positive(key, value, &mut self.max_body_bytes, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_ENTRIES" => {
                apply_positive(key, value, &mut self.max_entries, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_ENTRY_PATH_BYTES" => {
                apply_positive(key, value, &mut self.max_entry_path_bytes, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_PATH_DEPTH" => {
                apply_positive(key, value, &mut self.max_path_depth, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_TOTAL_COMPRESSED_BYTES" => {
                apply_positive(key, value, &mut self.max_total_compressed_bytes, violations);
            }
            "RATATOSKR__DATA_EXPORT__MAX_TOTAL_DECOMPRESSED_BYTES" => {
                apply_positive(
                    key,
                    value,
                    &mut self.max_total_decompressed_bytes,
                    violations,
                );
            }
            "RATATOSKR__DATA_EXPORT__MAX_ENTRY_DECOMPRESSED_BYTES" => {
                apply_positive(
                    key,
                    value,
                    &mut self.max_entry_decompressed_bytes,
                    violations,
                );
            }
            "RATATOSKR__DATA_EXPORT__MAX_COMPRESSION_RATIO" => {
                apply_positive(key, value, &mut self.max_compression_ratio, violations);
            }
            "RATATOSKR__DATA_EXPORT__WORKER_POLL_INTERVAL_MS" => {
                apply_positive(key, value, &mut self.worker_poll_interval_ms, violations);
            }
            "RATATOSKR__DATA_EXPORT__WORKER_BATCH_SIZE" => {
                apply_positive(key, value, &mut self.worker_batch_size, violations);
            }
            "RATATOSKR__DATA_EXPORT__FACTS_PER_HOUR" => {
                apply_positive(key, value, &mut self.facts_per_hour, violations);
            }
            _ => violations.push(refused("is not recognized")),
        }
    }
}

fn private_absolute_path(
    key: &str,
    value: &str,
    violations: &mut Vec<Violation>,
) -> Option<PathBuf> {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Some(path)
    } else {
        violations.push(Violation {
            key: key.to_owned(),
            rule: "must be an absolute private directory path",
        });
        None
    }
}

fn apply_positive<T>(key: &str, value: &str, target: &mut T, violations: &mut Vec<Violation>)
where
    T: std::str::FromStr + Default + PartialOrd,
{
    match parse_positive::<T>(value) {
        Ok(parsed) => *target = parsed,
        Err(rule) => violations.push(Violation {
            key: key.to_owned(),
            rule,
        }),
    }
}
