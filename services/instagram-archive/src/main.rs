#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! Ratatoskr Instagram Archive service process.
//!
//! Sequence, in this order and no other: load configuration, install
//! telemetry, refuse to start without a database, connect, apply the schema,
//! bind both listeners (operator and product), mark readiness — then serve
//! until SIGTERM or SIGINT and drain within the configured bound.
//!
//! The background tasks run under the supervisor of `ratatoskr-service-runtime`. A task that stops
//! is down in the readiness answer and starts again; the process keeps serving. It also serves while
//! the bus is down.
//!
//! Exit codes: `0` clean run; `1` runtime failure; `2` invalid command
//! grammar; `78` (`EX_CONFIG`) configuration unreadable or invalid.

use std::future::IntoFuture as _;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use secrecy::ExposeSecret as _;

use ratatoskr_instagram_archive::data_export::DataExportWorker;
use ratatoskr_instagram_archive::provider::{
    REFRESH_SUPPORTED, ReqwestInstagramProvider, ReqwestOAuthCodeRelay,
};
use ratatoskr_instagram_archive::public_surface::HttpPublicSurface;
use ratatoskr_instagram_archive::telemetry::SERVICE_NAME;
use ratatoskr_instagram_archive::{Config, Database};
use ratatoskr_instagram_archive_service::{
    DataExportRuntime, OfficialAccountRuntime, RuntimeState, bus, tasks,
};
use ratatoskr_service_runtime::{Component, Supervisor};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

mod reprocess_export;

/// How often the prober copies the database answer into the readiness facts.
///
/// Long enough that the probe is not itself load; short enough that a
/// readiness state is never more than one scrape interval stale.
const DATABASE_PROBE_INTERVAL: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments
        .first()
        .is_some_and(|argument| argument == "reprocess-export")
    {
        return reprocess_export::run(&arguments);
    }
    if std::env::args().nth(1).as_deref() == Some("check-config") {
        return check_config();
    }
    match tokio_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(exit) => exit,
    }
}

/// safe to render because every secret member is redacted by type.
fn check_config() -> ExitCode {
    match Config::load() {
        Ok(config) => {
            // The token file is part of the configuration: a missing or empty file is as fatal
            // at startup as a missing key, so it is reported here instead of at the first boot.
            if let Err(error) = config.public_resolution.load_access_token() {
                eprintln!("{SERVICE_NAME}: {error}");
                return ExitCode::from(78);
            }
            eprintln!("{SERVICE_NAME}: configuration is valid.\n{config:#?}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{SERVICE_NAME}: {error}");
            ExitCode::from(78)
        }
    }
}

#[tokio::main]
#[allow(
    clippy::too_many_lines,
    reason = "startup order is a security and readiness invariant kept linear for auditability"
)]
async fn tokio_main() -> Result<(), ExitCode> {
    let config = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{SERVICE_NAME}: {error}");
            return Err(ExitCode::from(78));
        }
    };

    let guard = match ratatoskr_instagram_archive::init_telemetry(&config.telemetry) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("{SERVICE_NAME}: refusing to start; telemetry failed: {error}");
            return Err(ExitCode::FAILURE);
        }
    };
    tracing::info!(
        service_name = SERVICE_NAME,
        version = ratatoskr_instagram_archive::telemetry::VERSION,
        git_sha = ratatoskr_instagram_archive::telemetry::GIT_SHA,
        config = ?config,
        "startup"
    );

    // Refusing to start without a database is deliberate: every capability
    // this binary will ever offer reads the archive database, and a process
    // that started anyway would report itself ready and fail everything.
    let Some(database_url) = config.storage.database_url.as_ref() else {
        eprintln!("{SERVICE_NAME}: refusing to start without RATATOSKR__STORAGE__DATABASE_URL");
        return Err(ExitCode::FAILURE);
    };

    let database = Database::connect(
        database_url.expose_secret(),
        config.limits.database_connections,
        Duration::from_millis(config.limits.database_acquire_timeout_ms),
    )
    .await
    .map_err(|error| {
        tracing::error!(%error, "the database could not be reached");
        ExitCode::FAILURE
    })?;
    database.apply_schema().await.map_err(|error| {
        tracing::error!(%error, "the schema could not be applied");
        ExitCode::FAILURE
    })?;
    database
        .scrub_stranded_revocations(time::OffsetDateTime::now_utc())
        .await
        .map_err(|error| {
            tracing::error!(%error, "stranded account revocations could not be scrubbed");
            ExitCode::FAILURE
        })?;
    let official_accounts = build_official_runtime(&config).map_err(|error| {
        tracing::error!(error_class = "official_oauth_runtime", %error, "official OAuth runtime could not be built");
        ExitCode::from(78)
    })?;

    let surface = build_surface(&config)?;

    let runtime = Arc::new(RuntimeState::new());
    let admin_listener = tokio::net::TcpListener::bind(config.admin.listen_address)
        .await
        .map_err(|error| {
            tracing::error!(
                bind = %config.admin.listen_address,
                %error,
                "the operator listener could not bind"
            );
            ExitCode::FAILURE
        })?;
    let api_listener = tokio::net::TcpListener::bind(config.api.listen_address)
        .await
        .map_err(|error| {
            tracing::error!(
                bind = %config.api.listen_address,
                %error,
                "the product listener could not bind"
            );
            ExitCode::FAILURE
        })?;

    // The first probe happens before readiness flips, so the process never
    // reports itself ready over an unverified dependency.
    let prober = spawn_database_prober(database.clone(), Arc::clone(&runtime));
    let stop = CancellationToken::new();
    let mut supervisor = Supervisor::new(runtime.tasks().clone(), stop.clone());
    let data_export_runtime = config
        .data_export
        .enabled
        .then(|| DataExportRuntime::new(config.data_export.clone()));
    spawn_tasks(
        &mut supervisor,
        &config,
        &database,
        surface,
        official_accounts.as_ref(),
    )?;
    // Registered before startup completes, so the process is never ready without its bus.
    let connection = config
        .bus
        .as_ref()
        .map(|_| runtime.tasks().component("bus"));
    runtime.mark_startup_complete();
    tracing::info!(
        admin = %config.admin.listen_address,
        api = %config.api.listen_address,
        "startup complete"
    );

    let metrics_handle = guard.metrics_handle();
    let shutdown_bound = Duration::from_millis(config.limits.shutdown_timeout_ms);
    let admin =
        ratatoskr_instagram_archive_service::admin_router(Arc::clone(&runtime), move || {
            metrics_handle.render()
        });
    let product = ratatoskr_instagram_archive_service::product::product_router_with_runtimes(
        database.clone(),
        official_accounts,
        data_export_runtime,
    );
    let (admin_result, api_result, bus_result, stopped_at) = tokio::join!(
        serve_plane("operator", admin_listener, admin, &stop, shutdown_bound),
        serve_plane("product", api_listener, product, &stop, shutdown_bound),
        start_bus(
            &mut supervisor,
            &config,
            connection.as_ref(),
            &stop,
            &database
        ),
        wait_for_stop(&runtime, &stop),
    );
    // The tasks began to stop together with the listeners, so both share one window.
    let left = shutdown_bound.saturating_sub(stopped_at.elapsed());
    if let Err(error) = supervisor.drain(left).await {
        tracing::warn!(%error, "background tasks exceeded the shutdown bound");
    }
    prober.abort();
    database.close().await;

    let mut clean = true;
    for (part, result) in [
        ("operator server", admin_result),
        ("product server", api_result),
        ("bus lane", bus_result),
    ] {
        if let Err(error) = result {
            tracing::error!(%error, "the {part} failed");
            clean = false;
        }
    }
    if !clean {
        return Err(ExitCode::FAILURE);
    }
    guard.shutdown();
    Ok(())
}

/// Builds the public-resolution surface that the capture resolver of a configured bus needs. A
/// missing token or an unusable endpoint is a configuration failure (exit 78).
fn build_surface(config: &Config) -> Result<Option<HttpPublicSurface>, ExitCode> {
    if config.bus.is_none() {
        tracing::warn!(
            "no bus is configured: no publisher or resolver starts and outbox rows stay unpublished"
        );
        return Ok(None);
    }
    let resolution = &config.public_resolution;
    let surface = resolution
        .load_access_token()
        .map_err(|error| error.to_string())
        .and_then(|token| {
            HttpPublicSurface::new(&resolution.endpoint, token).map_err(|error| error.to_string())
        });
    match surface {
        Ok(surface) => Ok(Some(surface)),
        Err(reason) => {
            tracing::error!(%reason, "public resolution is misconfigured");
            Err(ExitCode::from(78))
        }
    }
}

/// Starts the supervised tasks that need no connection to the bus.
fn spawn_tasks(
    supervisor: &mut Supervisor,
    config: &Config,
    database: &Database,
    surface: Option<HttpPublicSurface>,
    official_accounts: Option<&OfficialAccountRuntime>,
) -> Result<(), ExitCode> {
    if let Some(surface) = surface {
        tasks::keep_outbox(
            supervisor,
            database.clone(),
            config.tombstone.resend_policy(),
            tasks::OUTBOX_INTERVAL,
        );
        tasks::resolve_captures(
            supervisor,
            database.clone(),
            surface,
            &config.public_resolution,
        );
    }
    if config.data_export.enabled {
        let worker = DataExportWorker::new(database, &config.data_export).map_err(|error| {
            tracing::error!(
                error_class = error.class(),
                "Data Export worker could not be configured"
            );
            ExitCode::from(78)
        })?;
        tasks::import_exports(supervisor, worker);
    }
    if config.own_media.enabled {
        let (keyring, provider) = official_accounts
            .ok_or_else(|| {
                tracing::error!("own-media scheduling requires the official account runtime");
                ExitCode::from(78)
            })?
            .own_media_dependencies();
        tasks::sync_own_media(
            supervisor,
            database.clone(),
            keyring,
            provider,
            config.own_media,
        );
    }
    Ok(())
}

/// Starts the bus tasks as soon as the bus answers. Without a bus there is nothing to start.
async fn start_bus(
    supervisor: &mut Supervisor,
    config: &Config,
    connection: Option<&Component>,
    stop: &CancellationToken,
    database: &Database,
) -> Result<(), String> {
    let (Some(bus_config), Some(connection)) = (config.bus.as_ref(), connection) else {
        return Ok(());
    };
    let started = bus::start(
        supervisor,
        connection,
        stop,
        database,
        bus_config,
        &config.publisher,
    )
    .await;
    if started.is_err() {
        stop.cancel();
    }
    started.map_err(|error| error.to_string())
}

/// Waits for a signal, or for a part of the process that failed, and stops everything. Readiness
/// fails at once; the listeners stay open while their requests finish.
async fn wait_for_stop(runtime: &RuntimeState, stop: &CancellationToken) -> Instant {
    tokio::select! {
        () = stop.cancelled() => {}
        signal = shutdown_signal() => {
            if let Err(error) = signal {
                tracing::error!(%error, "the stop signals cannot be received; the process stops");
            }
        }
    }
    runtime.begin_draining();
    stop.cancel();
    Instant::now()
}

/// Serves one plane until `stop`, and lets its requests finish within the bound. A server that
/// fails stops the process.
async fn serve_plane(
    plane: &'static str,
    listener: tokio::net::TcpListener,
    router: axum::Router,
    stop: &CancellationToken,
    shutdown_timeout: Duration,
) -> Result<(), String> {
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(stop.clone().cancelled_owned())
        .into_future();
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => {
            stop.cancel();
            return result.map_err(|error| error.to_string());
        }
        () = stop.cancelled() => {}
    }
    tokio::time::timeout(shutdown_timeout, &mut server)
        .await
        .map_err(|_elapsed| format!("the {plane} server did not stop within the shutdown bound"))?
        .map_err(|error| error.to_string())
}

fn build_official_runtime(config: &Config) -> Result<Option<OfficialAccountRuntime>, String> {
    if !config.oauth.enabled {
        return Ok(None);
    }
    let keyring = config
        .oauth
        .credential_keyring()
        .map_err(|_| "credential keyring is invalid".to_owned())?
        .ok_or_else(|| "credential keyring is absent".to_owned())?;
    let client_id = config
        .oauth
        .client_id
        .clone()
        .ok_or_else(|| "client id is absent".to_owned())?;
    let client_secret = config
        .oauth
        .client_secret
        .clone()
        .ok_or_else(|| "client secret is absent".to_owned())?;
    let redirect_uri = config
        .oauth
        .redirect_uri
        .clone()
        .ok_or_else(|| "redirect URI is absent".to_owned())?;
    let relay_url = config
        .oauth
        .platform_relay_url
        .as_deref()
        .ok_or_else(|| "relay URL is absent".to_owned())?
        .parse::<reqwest::Url>()
        .map_err(|_| "relay URL is invalid".to_owned())?;
    let relay_token = config
        .oauth
        .platform_relay_token
        .clone()
        .ok_or_else(|| "relay token is absent".to_owned())?;
    let request_timeout = Duration::from_millis(config.oauth.request_timeout_ms);
    let provider = ReqwestInstagramProvider::new(
        client_id.clone(),
        client_secret,
        redirect_uri.clone(),
        Duration::from_millis(config.oauth.connect_timeout_ms),
        request_timeout,
        config.oauth.max_response_bytes,
    )
    .map_err(|_| "provider client could not be built".to_owned())?;
    let relay = ReqwestOAuthCodeRelay::new(
        relay_url,
        relay_token,
        request_timeout,
        config.oauth.max_response_bytes,
    )
    .map_err(|_| "relay client could not be built".to_owned())?;
    Ok(Some(OfficialAccountRuntime::new(
        keyring,
        Arc::new(provider),
        Arc::new(relay),
        client_id,
        redirect_uri,
        Duration::from_secs(config.oauth.flow_ttl_seconds),
        config.oauth.call_budget,
        config.oauth.discovery_retries,
        false,
        REFRESH_SUPPORTED,
    )))
}

/// Copies the database answer into readiness forever.
///
/// A separate loop because it answers a different question at a different
/// cadence than any request: this keeps `/health/ready` honest while adding
/// almost no load — one `select 1` per interval.
fn spawn_database_prober(
    database: Database,
    runtime: Arc<RuntimeState>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(DATABASE_PROBE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            runtime.set_database_reachable(database.ping().await.is_ok());
        }
    })
}

#[cfg(unix)]
async fn shutdown_signal() -> std::io::Result<()> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = terminate.recv() => Ok(()),
        result = tokio::signal::ctrl_c() => result,
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}
