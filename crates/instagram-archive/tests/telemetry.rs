//! Telemetry bootstrap: the executable form of the service-runtime spec.

use ratatoskr_instagram_archive::config::TelemetryConfig;
use ratatoskr_instagram_archive::init_telemetry;
use ratatoskr_instagram_archive::telemetry::{
    DataExportCategory, DataExportFailure, DataExportGap, DataExportOutcome, DataExportStage,
    DataExportWarning, data_export_category_label, data_export_failure_label,
    data_export_gap_label, data_export_outcome_label, data_export_stage_label,
    data_export_warning_label,
};

#[test]
fn initialization_succeeds_once_then_reports_already_installed() {
    let config = TelemetryConfig {
        log_filter: "info".to_owned(),
    };

    init_telemetry(&config).expect("the first initialization must succeed");
    let error = init_telemetry(&config)
        .expect_err("a second initialization in one process must be refused");
    assert!(
        error.to_string().contains("telemetry"),
        "the failure must be the typed telemetry refusal: {error}"
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one test enumerates every closed label so additions cannot bypass privacy review"
)]
fn data_export_metrics_use_only_closed_non_sensitive_labels() {
    let stages = [
        (DataExportStage::Receipt, "receipt"),
        (DataExportStage::Inspect, "inspect"),
        (DataExportStage::Parse, "parse"),
        (DataExportStage::Reconcile, "reconcile"),
    ];
    let outcomes = [
        (DataExportOutcome::Accepted, "accepted"),
        (DataExportOutcome::Replayed, "replayed"),
        (DataExportOutcome::Succeeded, "succeeded"),
        (DataExportOutcome::Refused, "refused"),
    ];
    let gaps = [
        (DataExportGap::Matched, "matched"),
        (DataExportGap::ExportOnly, "export_only"),
        (DataExportGap::CaptureOnly, "capture_only"),
        (DataExportGap::NonComparable, "non_comparable"),
    ];
    let categories = [
        (DataExportCategory::SavedPosts, "saved_posts"),
        (DataExportCategory::Unknown, "unknown"),
    ];
    let warnings = [
        (
            DataExportWarning::UnknownSavedRecord,
            "unknown_saved_record",
        ),
        (
            DataExportWarning::UnknownSavedSectionField,
            "unknown_saved_section_field",
        ),
        (
            DataExportWarning::UnknownArchiveSection,
            "unknown_archive_section",
        ),
        (
            DataExportWarning::CaptionLabelUnknown,
            "caption_label_unknown",
        ),
        (DataExportWarning::CaptionUnusable, "caption_unusable"),
        (
            DataExportWarning::MediaBytesReferenceOnly,
            "media_bytes_reference_only",
        ),
    ];
    let failures = [
        (DataExportFailure::Authentication, "authentication"),
        (DataExportFailure::Claims, "claims"),
        (DataExportFailure::Disabled, "disabled"),
        (DataExportFailure::NoSavedPosts, "no_saved_posts"),
        (DataExportFailure::BodyLimit, "body_limit"),
        (DataExportFailure::BodyStream, "body_stream"),
        (DataExportFailure::RawStorage, "raw_storage"),
        (DataExportFailure::ImmutableConflict, "immutable_conflict"),
        (DataExportFailure::UnsafeArchivePath, "unsafe_entry_name"),
        (DataExportFailure::ArchiveLimit, "archive_limit"),
        (
            DataExportFailure::UnsupportedEncoding,
            "unsupported_encoding",
        ),
        (
            DataExportFailure::UnsupportedEntryType,
            "unsupported_entry_type",
        ),
        (DataExportFailure::MalformedArchive, "malformed_archive"),
        (DataExportFailure::UnsupportedLayout, "unsupported_layout"),
        (DataExportFailure::InvalidJson, "invalid_json"),
        (DataExportFailure::Publish, "publish"),
        (DataExportFailure::Persistence, "persistence"),
        (DataExportFailure::StateConflict, "state_conflict"),
    ];
    let mut labels = Vec::new();
    for (value, expected) in stages {
        let label = data_export_stage_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for (value, expected) in outcomes {
        let label = data_export_outcome_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for (value, expected) in gaps {
        let label = data_export_gap_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for (value, expected) in categories {
        let label = data_export_category_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for (value, expected) in warnings {
        let label = data_export_warning_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for (value, expected) in failures {
        let label = data_export_failure_label(value);
        assert_eq!(label, expected);
        labels.push(label);
    }
    for label in labels {
        for forbidden in ["token", "url", "user", "digest", "path", "username"] {
            assert!(
                !label.contains(forbidden),
                "private label fragment: {label}"
            );
        }
    }
}

#[test]
fn lifecycle_metrics_cover_bounded_outcomes_without_sensitive_labels() {
    let source = include_str!("../src/telemetry.rs");
    let required = [
        "instagram_deletion_operations_total",
        "instagram_export_reprocessing_total",
        "instagram_export_reprocessing_duration_seconds",
    ];
    let missing = required
        .into_iter()
        .filter(|name| !source.contains(name))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "lifecycle metrics are missing: {missing:?}"
    );

    let inventory = source
        .split("pub const fn lifecycle_metric_descriptors")
        .nth(1)
        .and_then(|tail| tail.split("pub enum LifecycleOperation").next())
        .expect("one closed lifecycle metric descriptor inventory");
    for prohibited in [
        "owner",
        "username",
        "url",
        "caption",
        "note",
        "credential",
        "raw_body",
        "path",
        "capture_id",
        "source_id",
        "operation_id",
    ] {
        assert!(
            !inventory.contains(prohibited),
            "lifecycle metric descriptors expose prohibited label {prohibited}"
        );
    }
}
