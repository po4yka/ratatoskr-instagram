//! The supervised tasks of the process that need no bus. A task that fails or panics is down in the
//! readiness answer and starts again after 1 to 30 seconds; the process does not exit.

use std::sync::Arc;
use std::time::Duration;

use ratatoskr_instagram_archive::Database;
use ratatoskr_instagram_archive::account::refresh_due_tokens;
use ratatoskr_instagram_archive::credentials::crypto::CredentialKeyring;
use ratatoskr_instagram_archive::data_export::DataExportWorker;
use ratatoskr_instagram_archive::meta::MetaClient;
use ratatoskr_instagram_archive::own_media::{OwnMediaConfig, run_due_passes};
use ratatoskr_instagram_archive::publishing::{
    KEEP_FINISHED, ResendPolicy, delete_finished, queue_due_removals, refresh_gauges,
};
use ratatoskr_service_runtime::Supervisor;
use tokio::time::Instant;

/// The wait between two looks at the outbox. The shortest wait of a removal is 30 seconds.
pub const OUTBOX_INTERVAL: Duration = Duration::from_secs(5);

/// The wait between two looks for an account that is due. An account that an operator has just
/// connected is read after at most this time.
pub const OWN_MEDIA_INTERVAL: Duration = Duration::from_secs(60);

/// The wait between two deletions of finished outbox rows, while no more are left.
const CLEANUP_INTERVAL: Duration = Duration::from_hours(1);

/// Finished rows that one statement deletes.
const CLEANUP_BATCH: u32 = 1000;

/// Does for the outbox what the relay leaves to the service: queues unacknowledged removals again,
/// sets the operator gauges and deletes finished rows.
pub fn keep_outbox(
    tasks: &mut Supervisor,
    database: Database,
    policy: ResendPolicy,
    interval: Duration,
) {
    tasks.spawn("outbox_upkeep", move |attempt| {
        let database = database.clone();
        async move {
            let mut next_cleanup = Instant::now();
            while !attempt.shutdown.is_cancelled() {
                queue_due_removals(database.pool(), policy).await?;
                refresh_gauges(&database).await?;
                next_cleanup = clean_up_outbox(&database, next_cleanup).await?;
                attempt.component.ready();
                tokio::select! {
                    () = attempt.shutdown.cancelled() => {}
                    () = tokio::time::sleep(interval) => {}
                }
            }
            Ok(())
        }
    });
}

/// Deletes one batch of finished rows when `due` has come, and returns when the next one is due: at
/// once while more rows can be left.
async fn clean_up_outbox(database: &Database, due: Instant) -> Result<Instant, sqlx::Error> {
    if Instant::now() < due {
        return Ok(due);
    }
    let deleted = delete_finished(database.pool(), KEEP_FINISHED, CLEANUP_BATCH).await?;
    if deleted == u64::from(CLEANUP_BATCH) {
        return Ok(due);
    }
    Ok(Instant::now() + CLEANUP_INTERVAL)
}

/// Advances the Data Export runs. A shutdown waits for the pass in progress.
pub fn import_exports(tasks: &mut Supervisor, worker: DataExportWorker) {
    let worker = Arc::new(worker);
    tasks.spawn("data_export_worker", move |attempt| {
        let worker = Arc::clone(&worker);
        async move {
            attempt.component.ready();
            worker.run(&attempt.shutdown).await;
            Ok(())
        }
    });
}

/// Refreshes the tokens and reads the posts of the connected accounts that are due.
///
/// Without a connected account a pass finds nothing to do. When Meta does not answer, the component
/// stays ready: the next pass tries again, and nothing else of the process needs Meta.
pub fn sync_own_media(
    tasks: &mut Supervisor,
    database: Database,
    keyring: CredentialKeyring,
    meta: MetaClient,
    config: OwnMediaConfig,
    interval: Duration,
) {
    let shared = Arc::new((database, keyring, meta));
    tasks.spawn("own_media", move |attempt| {
        let shared = Arc::clone(&shared);
        async move {
            let (database, keyring, meta) = shared.as_ref();
            let work = async {
                loop {
                    let now = time::OffsetDateTime::now_utc();
                    refresh_due_tokens(database, meta, keyring, now).await?;
                    // The database answered. The first pass can take minutes, and nothing waits for it.
                    attempt.component.ready();
                    run_due_passes(database, meta, keyring, config, now).await?;
                    tokio::time::sleep(interval).await;
                }
            };
            // A page is one transaction, so a stop in the middle of a pass loses at most one page.
            attempt
                .shutdown
                .run_until_cancelled(work)
                .await
                .unwrap_or(Ok(()))
        }
    });
}
