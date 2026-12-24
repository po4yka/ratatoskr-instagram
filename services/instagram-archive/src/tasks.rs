//! The supervised tasks of the process that need no bus. A task that fails or panics is down in the
//! readiness answer and starts again after 1 to 30 seconds; the process does not exit.

use std::sync::Arc;
use std::time::Duration;

use ratatoskr_instagram_archive::capture_resolution::{
    CaptureResolver, ResolutionPolicy, ResolutionSummary,
};
use ratatoskr_instagram_archive::credentials::crypto::CredentialKeyring;
use ratatoskr_instagram_archive::data_export::DataExportWorker;
use ratatoskr_instagram_archive::own_media::{OwnMediaSyncConfig, OwnMediaSyncExecutor};
use ratatoskr_instagram_archive::provider::InstagramProvider;
use ratatoskr_instagram_archive::public_surface::HttpPublicSurface;
use ratatoskr_instagram_archive::publishing::{
    KEEP_FINISHED, ResendPolicy, delete_finished, queue_due_removals, refresh_gauges,
};
use ratatoskr_instagram_archive::{Database, PublicResolutionConfig};
use ratatoskr_service_runtime::{BoxError, Supervisor};
use tokio::time::{Instant, MissedTickBehavior};

/// The wait between two looks at the outbox. The shortest wait of a removal is 30 seconds.
pub const OUTBOX_INTERVAL: Duration = Duration::from_secs(5);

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

/// Resolves due captures, one bounded pass per interval.
///
/// A shutdown drops the pass: a claimed capture keeps its attempt and is due again later.
pub fn resolve_captures(
    tasks: &mut Supervisor,
    database: Database,
    surface: HttpPublicSurface,
    config: &PublicResolutionConfig,
) {
    let surface = Arc::new(surface);
    let interval = Duration::from_millis(config.poll_interval_ms);
    let policy = ResolutionPolicy {
        max_attempts: config.max_attempts,
        batch_size: config.batch_size,
    };
    tasks.spawn("capture_resolver", move |attempt| {
        let resolver = CaptureResolver::new(database.clone());
        let surface = Arc::clone(&surface);
        async move {
            attempt.component.ready();
            let work = async {
                loop {
                    let now = time::OffsetDateTime::now_utc();
                    let summary = resolver.run_due_once(&*surface, now, policy).await?;
                    log_resolution_pass(summary);
                    tokio::time::sleep(interval).await;
                }
            };
            attempt
                .shutdown
                .run_until_cancelled(work)
                .await
                .unwrap_or(Ok::<(), BoxError>(()))
        }
    });
}

fn log_resolution_pass(summary: ResolutionSummary) {
    if summary.claimed > 0 {
        tracing::info!(
            claimed = summary.claimed,
            fetched = summary.fetched,
            retried = summary.retried,
            reported = summary.reported,
            failed = summary.failed,
            "capture resolution pass completed"
        );
    }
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

/// Runs the disabled-by-default own-media passes of the due accounts. The first pass starts after
/// one interval, and a shutdown drops the pass in progress.
pub fn sync_own_media(
    tasks: &mut Supervisor,
    database: Database,
    keyring: CredentialKeyring,
    provider: Arc<dyn InstagramProvider>,
    config: OwnMediaSyncConfig,
) {
    let keyring = Arc::new(keyring);
    tasks.spawn("own_media_scheduler", move |attempt| {
        let database = database.clone();
        let (keyring, provider) = (Arc::clone(&keyring), Arc::clone(&provider));
        async move {
            attempt.component.ready();
            let executor =
                OwnMediaSyncExecutor::new(&database, &keyring, provider.as_ref(), config);
            let interval = Duration::from_secs(config.cadence_seconds);
            let work = async {
                let mut ticker = tokio::time::interval_at(Instant::now() + interval, interval);
                ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    ticker.tick().await;
                    match executor.run_due_once(time::OffsetDateTime::now_utc()).await {
                        Ok(summary) => tracing::info!(
                            attempted = summary.attempted,
                            completed = summary.completed,
                            capability_noops = summary.capability_noops,
                            retryable = summary.retryable,
                            failed = summary.failed,
                            "own-media scheduler pass completed"
                        ),
                        Err(error) => tracing::error!(
                            error_class = "own_media_scheduler_database",
                            %error,
                            "own-media scheduler pass failed"
                        ),
                    }
                }
            };
            attempt.shutdown.run_until_cancelled(work).await;
            Ok(())
        }
    });
}
