//! The Platform operations that wait for the end of an import.
//!
//! An operation is bound in the transaction that stores the receipt, and its report commits with
//! the transition that ends the run. So no operation is left without an end.

use ratatoskr_error_contracts::{ErrorCode, ErrorEnvelope, WarningEnvelope};
use ratatoskr_identifiers::{EntityRef, Extensions, OperationId, SafeMessage};
use ratatoskr_operation_contracts::{
    OperationReported, OperationResultKind, OperationResultRef, OperationStatus,
};
use ratatoskr_social_contracts::data_export_receipt::{DATA_EXPORT_KIND, IMPORT_RESULT_KIND};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Delivery, ReceiptError};
use crate::PersistenceError;
use crate::publishing::{PublishError, append_import_report};

/// Binds the operation of `delivery` to `run_id`. The same binding again changes nothing.
pub(super) async fn bind(
    transaction: &mut PgConnection,
    run_id: Uuid,
    delivery: &Delivery,
) -> Result<(), ReceiptError> {
    // The update without an effect locks the row and returns it, also when it was there before.
    let bound: Uuid = sqlx::query_scalar(
        "insert into instagram_archive.export_operations (operation_id, run_id, user_ref)
         values ($1, $2, $3)
         on conflict (operation_id) do update set run_id = export_operations.run_id
         returning run_id",
    )
    .bind(delivery.operation_id)
    .bind(run_id)
    .bind(delivery.owner)
    .fetch_one(transaction)
    .await
    .map_err(PersistenceError::Query)?;
    // A run belongs to one owner, so the same run is also the same owner.
    if bound == run_id {
        Ok(())
    } else {
        Err(ReceiptError::OperationConflict)
    }
}

/// Reports the end of `run_id` to every operation that still waits for it. Does nothing while the
/// run goes on. The caller holds the lock on the row of the run.
pub(super) async fn finish(
    transaction: &mut PgConnection,
    run_id: Uuid,
) -> Result<(), PublishError> {
    let (state, failure, owner): (String, Option<String>, Uuid) = sqlx::query_as(
        "select state, failure_class, user_ref from instagram_archive.import_runs
         where run_id = $1",
    )
    .bind(run_id)
    .fetch_one(&mut *transaction)
    .await?;
    if state != "reconciled" && state != "failed" {
        return Ok(());
    }
    let waiting: Vec<Uuid> = sqlx::query_scalar(
        "update instagram_archive.export_operations set reported_at = clock_timestamp()
         where run_id = $1 and reported_at is null returning operation_id",
    )
    .bind(run_id)
    .fetch_all(&mut *transaction)
    .await?;
    if waiting.is_empty() {
        return Ok(());
    }
    let texts_not_read: bool = sqlx::query_scalar(
        "select exists (select from instagram_archive.export_records
                        where run_id = $1 and record_kind = 'warning'
                          and payload ->> 'code' = 'caption_label_unknown')",
    )
    .bind(run_id)
    .fetch_one(&mut *transaction)
    .await?;
    for operation_id in waiting {
        let report = match &failure {
            Some(class) => failed(operation_id, class),
            None => succeeded(operation_id, run_id, texts_not_read),
        }
        .map_err(|error| PublishError::ContractViolation(run_id, error.to_string()))?;
        append_import_report(transaction, run_id, owner, &report).await?;
    }
    Ok(())
}

type Built = Result<OperationReported, ratatoskr_identifiers::IdentifierError>;

fn succeeded(operation_id: Uuid, run_id: Uuid, texts_not_read: bool) -> Built {
    let mut report = report(operation_id, OperationStatus::Succeeded);
    report.results.push(OperationResultRef {
        result_kind: OperationResultKind::parse(IMPORT_RESULT_KIND)?,
        target: EntityRef::parse(&format!("{DATA_EXPORT_KIND}:{run_id}"))?,
        blob: None,
        ai_archive_import_summary: None,
        extensions: Extensions::new(),
    });
    if texts_not_read {
        report.warnings.push(WarningEnvelope {
            code: ErrorCode::parse("social_export.texts_not_read")?,
            message: SafeMessage::parse(
                "The saved posts were imported without their texts. Ratatoskr reads the texts \
                 only from an export of an account in English.",
            )?,
            field_path: None,
            extensions: Extensions::new(),
        });
    }
    Ok(report)
}

fn failed(operation_id: Uuid, failure_class: &str) -> Built {
    let (code, message) = advice(failure_class);
    let mut report = report(operation_id, OperationStatus::Failed);
    report.error = Some(ErrorEnvelope::new(
        ErrorCode::parse(code)?,
        SafeMessage::parse(message)?,
        false,
    ));
    Ok(report)
}

fn report(operation_id: Uuid, status: OperationStatus) -> OperationReported {
    OperationReported {
        operation_id: OperationId(operation_id),
        status,
        stage: None,
        progress_percent: None,
        results: Vec::new(),
        error: None,
        warnings: Vec::new(),
        extensions: Extensions::new(),
    }
}

/// The code of a failure, and what the user can do about it.
fn advice(failure_class: &str) -> (&'static str, &'static str) {
    match failure_class {
        "parser_html_format" => (
            "social_export.html_format",
            "This export is in the format HTML. Request a new one from Instagram, choose the \
             format JSON and the category Saved, and upload that file.",
        ),
        "parser_saved_posts_missing" => (
            "social_export.saved_posts_missing",
            "This file holds no saved posts. If Instagram gave you several files, upload the \
             others too. If not, request a new export and choose the category Saved and the \
             format JSON.",
        ),
        "parser_several_exports" => (
            "social_export.several_exports",
            "This file holds more than one export. Upload each ZIP file as Instagram gave it to \
             you.",
        ),
        "archive_resource_limit" => (
            "social_export.too_large",
            "This export holds too much data. Request a new one from Instagram and choose only \
             the category Saved, without your own photos and videos.",
        ),
        "archive_malformed" => (
            "social_export.damaged",
            "This file is not a complete ZIP file. Download the export from Instagram again and \
             upload it unchanged.",
        ),
        super::INCONSISTENT => (
            "social_export.internal",
            "The import stopped because of an error in Ratatoskr. The operator has to look at it.",
        ),
        _ => (
            "social_export.unsupported",
            "Ratatoskr cannot read this export. Upload the ZIP file as Instagram gave it to you, \
             with the category Saved in the format JSON.",
        ),
    }
}
