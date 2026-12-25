//! `connect`, `reconnect` and `disconnect`: the operator commands of the connected account.
//!
//! The token comes from the standard input only. An argument is visible to every process of the host,
//! so a second argument is refused and no message repeats one.

use std::io::{Read as _, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use ratatoskr_instagram_archive::account::{self, AccountError, AccountReport};
use ratatoskr_instagram_archive::meta::MetaClient;
use ratatoskr_instagram_archive::telemetry::SERVICE_NAME;
use ratatoskr_instagram_archive::{Config, Database};
use secrecy::{ExposeSecret as _, SecretString};
use time::OffsetDateTime;
use uuid::Uuid;

const USAGE: &str = "usage: ratatoskr-instagram-archive connect USER-UUID < token\n       \
                     ratatoskr-instagram-archive reconnect USER-UUID < token\n       \
                     ratatoskr-instagram-archive disconnect USER-UUID";

/// A token of Meta is a few hundred bytes. More than this is another file.
const MAX_TOKEN_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Connect,
    Reconnect,
    Disconnect,
}

fn parse(name: &str) -> Option<Command> {
    match name {
        "connect" => Some(Command::Connect),
        "reconnect" => Some(Command::Reconnect),
        "disconnect" => Some(Command::Disconnect),
        _ => None,
    }
}

pub(super) fn is_command(name: &str) -> bool {
    parse(name).is_some()
}

/// Runs one command. Exit codes: `0` done, `1` refused or failed, `2` wrong arguments, `78` wrong
/// configuration.
pub(super) fn run(arguments: &[String]) -> ExitCode {
    let parsed = match arguments {
        [name, user] => parse(name).zip(user.parse::<Uuid>().ok()),
        _ => None,
    };
    let Some((command, user_ref)) = parsed else {
        eprintln!("{SERVICE_NAME}: the command takes one user UUID and nothing else\n{USAGE}");
        return ExitCode::from(2);
    };
    let config = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{SERVICE_NAME}: {error}");
            return ExitCode::from(78);
        }
    };
    if command != Command::Disconnect && config.credentials.keyring().is_none() {
        eprintln!(
            "{SERVICE_NAME}: a token cannot be stored without RATATOSKR__CREDENTIALS__KEYRING and RATATOSKR__CREDENTIALS__CURRENT_KEY_VERSION"
        );
        return ExitCode::from(78);
    }
    match execute(command, user_ref, &config) {
        Ok(report) => print(command, &report),
        Err(message) => {
            eprintln!("{SERVICE_NAME}: {message}");
            ExitCode::FAILURE
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn execute(
    command: Command,
    user_ref: Uuid,
    config: &Config,
) -> Result<AccountReport, String> {
    let database_url = config
        .storage
        .database_url
        .as_ref()
        .ok_or("RATATOSKR__STORAGE__DATABASE_URL is required")?;
    let token = match command {
        Command::Disconnect => None,
        Command::Connect | Command::Reconnect => Some(read_token()?),
    };
    let database = Database::connect(database_url.expose_secret(), 2, Duration::from_secs(5))
        .await
        .map_err(|error| error.to_string())?;
    let result = async {
        database
            .apply_schema()
            .await
            .map_err(|error| error.to_string())?;
        let now = OffsetDateTime::now_utc();
        let (Some(token), Some(keyring)) = (token, config.credentials.keyring()) else {
            return account::disconnect(&database, user_ref, now)
                .await
                .map_err(|error| describe(&error));
        };
        let meta = MetaClient::new(&config.provider.base_url).map_err(|error| error.to_string())?;
        if command == Command::Connect {
            account::connect(&database, &meta, &keyring, user_ref, &token, now).await
        } else {
            account::reconnect(&database, &meta, &keyring, user_ref, &token, now).await
        }
        .map_err(|error| describe(&error))
    }
    .await;
    database.close().await;
    result
}

fn describe(error: &AccountError) -> String {
    match error {
        AccountError::Persistence(cause) => format!("{error}: {cause}"),
        _ => error.to_string(),
    }
}

fn read_token() -> Result<SecretString, String> {
    let mut input = String::new();
    std::io::stdin()
        .take(MAX_TOKEN_BYTES + 1)
        .read_to_string(&mut input)
        .map_err(|_| "the token could not be read from the standard input")?;
    let token = input.trim();
    if token.is_empty()
        || input.len() as u64 > MAX_TOKEN_BYTES
        || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err("the standard input does not hold one token".to_owned());
    }
    Ok(SecretString::from(token))
}

fn print(command: Command, report: &AccountReport) -> ExitCode {
    let output = serde_json::json!({
        "account_id": report.account_id,
        "username": report.username,
        "account_type": report.account_type,
        "status": if command == Command::Disconnect { "disconnected" } else { "connected" },
    });
    match writeln!(std::io::stdout().lock(), "{output}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
