//! The bus side of the process on `ratatoskr-service-runtime`: the connection of the `INSTAGRAM`
//! identity, the relay of the outbox and the consumers of the two durables that Edge provisions.
//!
//! The durables and their streams stay literals here: the workspace harness reads them.

use std::time::Duration;

use ratatoskr_instagram_archive::publishing::TOMBSTONE_REFUSED_TOTAL;
use ratatoskr_instagram_archive::{
    BROWSER_CAPTURE_CONSUMER, BrowserCaptureHandler, BusConfig, Database, PublisherConfig,
};
use ratatoskr_service_runtime::{
    Component, ConsumerSpec, InboxProcessor, NatsPublisher, Relay, RelaySettings, Supervisor,
    connect_when_up,
};
use tokio_util::sync::CancellationToken;

use crate::deletion_acks::{self, DeletionAckHandler};

/// The durable of Platform's capture commands.
pub const COMMAND_DURABLE: &str = "ratatoskr_instagram_browser_capture";
/// The stream that holds [`COMMAND_DURABLE`].
pub const COMMAND_STREAM: &str = "ratatoskr_commands";
/// The one subject of [`COMMAND_DURABLE`].
pub const COMMAND_SUBJECT: &str = "cmd.instagram.capture.requested.v1";

/// The durable of Knowledge's deletion acknowledgements.
pub const ACKS_DURABLE: &str = "ratatoskr_instagram_deletion_acks";
/// The stream that holds [`ACKS_DURABLE`].
pub const ACKS_STREAM: &str = "ratatoskr_events";
/// The one subject of [`ACKS_DURABLE`].
pub const ACKS_SUBJECT: &str = "evt.knowledge.deletion.acknowledged.v1";

/// How long Edge lets either durable wait for an acknowledgement.
const ACK_WAIT: Duration = Duration::from_secs(30);

/// The inbox prefix of the Instagram identity: the one subject tree its stanza in the deployed ACL
/// lets it subscribe to (`subscribe.allow = ["_INBOX_instagram.>"]`). Every `JetStream` reply reaches
/// the service on a subject under it, so a connection without the prefix never receives one.
pub const INBOX_PREFIX: &str = "_INBOX_instagram";

/// Why the broker connection could not be opened. The text is safe to log: it never carries the
/// seed or the URL.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BusConnectError {
    /// The nkey seed file named by the configuration could not be read.
    #[error("the NATS nkey seed could not be read")]
    Seed,
    /// The broker refused the configured identity.
    #[error("the NATS broker rejected the configured identity")]
    Rejected,
    /// The broker could not be reached.
    #[error("the NATS broker could not be reached")]
    Unreachable,
}

/// Opens the service's one broker connection (XR-021 CONTRACTS.md R3-01).
///
/// # Errors
///
/// Returns [`BusConnectError::Seed`] when the nkey seed file cannot be read,
/// [`BusConnectError::Rejected`] when the broker refuses the identity and
/// [`BusConnectError::Unreachable`] when there is no anonymous broker to reach.
pub async fn connect_bus(bus: &BusConfig) -> Result<async_nats::Client, BusConnectError> {
    let (options, failure) = match bus.nkey_seed_path.as_deref() {
        Some(seed_path) => {
            let seed = std::fs::read_to_string(seed_path).map_err(|_| BusConnectError::Seed)?;
            (
                async_nats::ConnectOptions::with_nkey(seed.trim().to_owned()),
                BusConnectError::Rejected,
            )
        }
        None => (
            async_nats::ConnectOptions::new(),
            BusConnectError::Unreachable,
        ),
    };
    options
        .custom_inbox_prefix(INBOX_PREFIX)
        .connect(&bus.url)
        .await
        .map_err(|_| failure)
}

/// The durable of Platform's capture commands, as Edge provisions it.
#[must_use]
pub fn command_consumer() -> ConsumerSpec {
    ConsumerSpec::new(COMMAND_STREAM, COMMAND_DURABLE, [COMMAND_SUBJECT], ACK_WAIT)
}

/// The durable of Knowledge's deletion acknowledgements, as Edge provisions it.
#[must_use]
pub fn acks_consumer() -> ConsumerSpec {
    ConsumerSpec::new(ACKS_STREAM, ACKS_DURABLE, [ACKS_SUBJECT], ACK_WAIT)
}

/// The relay of the outbox over `client`.
///
/// It keeps every published row. The service queues a removal again until Knowledge acknowledges
/// it, and reads the row of a published fact to decide what to publish next, so it deletes finished
/// rows itself ([`crate::tasks::keep_outbox`]).
///
/// # Errors
///
/// `sqlx::Error` when the schema name is refused, which the tests rule out.
pub fn relay(
    database: &Database,
    client: async_nats::Client,
    config: &PublisherConfig,
) -> Result<Relay<NatsPublisher>, sqlx::Error> {
    Ok(Relay::new(
        database.pool().clone(),
        database.outbox()?,
        NatsPublisher::new(client),
        RelaySettings {
            poll: Duration::from_millis(config.poll_interval_ms),
            batch: config.batch_size,
            keep_published: None,
            ..RelaySettings::default()
        },
    ))
}

/// The processor of [`command_consumer`].
///
/// # Errors
///
/// `sqlx::Error` when the schema name is refused, which the tests rule out.
pub fn command_processor(
    database: &Database,
) -> Result<InboxProcessor<BrowserCaptureHandler>, sqlx::Error> {
    Ok(InboxProcessor::new(
        database.pool().clone(),
        database.inbox()?,
        BROWSER_CAPTURE_CONSUMER,
        BrowserCaptureHandler,
    ))
}

/// The processor of [`acks_consumer`].
///
/// # Errors
///
/// `sqlx::Error` when the schema name is refused, which the tests rule out.
pub fn acks_processor(
    database: &Database,
) -> Result<InboxProcessor<DeletionAckHandler>, sqlx::Error> {
    // Registers the series so an operator sees zero before the first refusal.
    metrics::counter!(TOMBSTONE_REFUSED_TOTAL).increment(0);
    Ok(InboxProcessor::new(
        database.pool().clone(),
        database.inbox()?,
        deletion_acks::CONSUMER,
        DeletionAckHandler,
    ))
}

/// Connects as soon as the bus answers, and then starts the relay and both consumers.
///
/// The process serves meanwhile, and `connection` is down until the first connection. Returns early when `stop` is cancelled first.
///
/// # Errors
///
/// `sqlx::Error` when the schema name is refused, which the tests rule out.
pub async fn start(
    tasks: &mut Supervisor,
    connection: &Component,
    stop: &CancellationToken,
    database: &Database,
    bus: &BusConfig,
    publisher: &PublisherConfig,
) -> Result<(), sqlx::Error> {
    let connected = connect_when_up(connection, stop, || Box::pin(connect_bus(bus))).await;
    let Some(client) = connected else {
        return Ok(());
    };
    tasks.spawn_relay(relay(database, client.clone(), publisher)?);
    tasks.spawn_consumer(
        client.clone(),
        command_consumer(),
        command_processor(database)?,
    );
    tasks.spawn_consumer(client, acks_consumer(), acks_processor(database)?);
    Ok(())
}
