use super::{DataClassDisposition, DeletionAction, OwnedDataClass};

const fn disposition(class: OwnedDataClass, action: DeletionAction) -> DataClassDisposition {
    DataClassDisposition { class, action }
}

/// Exact first-version storage inventory, including protected `BlobStore` classes.
pub const OWNED_DATA_CLASSES: &[OwnedDataClass] = &[
    OwnedDataClass::Media,
    OwnedDataClass::MediaRevisions,
    OwnedDataClass::Captures,
    OwnedDataClass::CaptureTexts,
    OwnedDataClass::CaptureOperations,
    OwnedDataClass::CaptureAnalysisLinks,
    OwnedDataClass::CaptureNotes,
    OwnedDataClass::LibraryPosts,
    OwnedDataClass::ExportPosts,
    OwnedDataClass::ExportOperations,
    OwnedDataClass::ExportSnapshots,
    OwnedDataClass::ImportRuns,
    OwnedDataClass::ImportRunTransitions,
    OwnedDataClass::ExportRecords,
    OwnedDataClass::ExportCompletenessReports,
    OwnedDataClass::RawRecords,
    OwnedDataClass::Outbox,
    OwnedDataClass::Inbox,
    OwnedDataClass::DeletionOperations,
    OwnedDataClass::DeletionEffects,
    OwnedDataClass::LocalSourceRemovals,
    OwnedDataClass::ExportReprocessingRuns,
    OwnedDataClass::ExportReprocessingItems,
    OwnedDataClass::DataExportArchiveBlob,
];

/// Capture-target classification for every owned row and blob class.
pub const CAPTURE_DELETION_CLASSIFICATIONS: &[DataClassDisposition] = &[
    disposition(OwnedDataClass::Media, DeletionAction::NotApplicable),
    disposition(
        OwnedDataClass::MediaRevisions,
        DeletionAction::NotApplicable,
    ),
    disposition(OwnedDataClass::Captures, DeletionAction::Delete),
    disposition(OwnedDataClass::CaptureTexts, DeletionAction::Delete),
    disposition(OwnedDataClass::CaptureOperations, DeletionAction::Delete),
    disposition(OwnedDataClass::CaptureAnalysisLinks, DeletionAction::Delete),
    disposition(OwnedDataClass::CaptureNotes, DeletionAction::Delete),
    disposition(OwnedDataClass::LibraryPosts, DeletionAction::Delete),
    disposition(OwnedDataClass::ExportPosts, DeletionAction::NotApplicable),
    disposition(
        OwnedDataClass::ExportOperations,
        DeletionAction::NotApplicable,
    ),
    disposition(
        OwnedDataClass::ExportSnapshots,
        DeletionAction::NotApplicable,
    ),
    disposition(OwnedDataClass::ImportRuns, DeletionAction::NotApplicable),
    disposition(
        OwnedDataClass::ImportRunTransitions,
        DeletionAction::NotApplicable,
    ),
    disposition(OwnedDataClass::ExportRecords, DeletionAction::NotApplicable),
    disposition(
        OwnedDataClass::ExportCompletenessReports,
        DeletionAction::NotApplicable,
    ),
    disposition(OwnedDataClass::RawRecords, DeletionAction::NotApplicable),
    disposition(OwnedDataClass::Outbox, DeletionAction::RetainAudit),
    disposition(OwnedDataClass::Inbox, DeletionAction::RetainAudit),
    disposition(
        OwnedDataClass::DeletionOperations,
        DeletionAction::RetainAudit,
    ),
    disposition(OwnedDataClass::DeletionEffects, DeletionAction::RetainAudit),
    disposition(
        OwnedDataClass::LocalSourceRemovals,
        DeletionAction::RetainAudit,
    ),
    disposition(
        OwnedDataClass::ExportReprocessingRuns,
        DeletionAction::NotApplicable,
    ),
    disposition(
        OwnedDataClass::ExportReprocessingItems,
        DeletionAction::NotApplicable,
    ),
    disposition(
        OwnedDataClass::DataExportArchiveBlob,
        DeletionAction::NotApplicable,
    ),
];
