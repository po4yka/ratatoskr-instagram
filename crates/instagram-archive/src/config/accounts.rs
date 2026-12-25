//! Configuration of the connected account: the token keys, the origin of Meta and the pass.

use std::collections::BTreeMap;

use base64::Engine as _;
use secrecy::{ExposeSecret as _, SecretString};
use serde::Serialize;

use super::{Config, Violation, parse_positive, validate_range};
use crate::credentials::crypto::{CredentialKeyring, KEY_LEN};
use crate::meta::META_ORIGIN;

const KEYRING: &str = "RATATOSKR__CREDENTIALS__KEYRING";
const CURRENT_KEY_VERSION: &str = "RATATOSKR__CREDENTIALS__CURRENT_KEY_VERSION";
const BASE_URL: &str = "RATATOSKR__PROVIDER__BASE_URL";
const CADENCE_SECONDS: &str = "RATATOSKR__OWN_MEDIA__CADENCE_SECONDS";
const FACTS_PER_PASS: &str = "RATATOSKR__OWN_MEDIA__FACTS_PER_PASS";

/// The keys that encrypt a stored token. Without them no account can be connected.
#[derive(Clone, Default, Serialize)]
pub struct CredentialsConfig {
    /// The key version for a new token.
    pub current_key_version: Option<u32>,
    /// `version:base64` AES-256 keys, separated by commas.
    #[serde(skip_serializing)]
    keyring: Option<SecretString>,
}

impl std::fmt::Debug for CredentialsConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CredentialsConfig")
            .field("current_key_version", &self.current_key_version)
            .field("keyring", &"[REDACTED]")
            .finish()
    }
}

impl CredentialsConfig {
    /// The keys, or `None` when none are configured. [`Config`] refuses keys that cannot be read.
    #[must_use]
    pub fn keyring(&self) -> Option<CredentialKeyring> {
        let keys = decode_keyring(self.keyring.as_ref()?.expose_secret()).ok()?;
        CredentialKeyring::new(self.current_key_version?, keys).ok()
    }
}

/// Where the API of Meta is.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderConfig {
    /// The origin of Meta, or of a fake on this host for a test.
    pub base_url: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            base_url: META_ORIGIN.to_owned(),
        }
    }
}

pub(super) fn is_key(key: &str) -> bool {
    [
        "RATATOSKR__CREDENTIALS__",
        "RATATOSKR__PROVIDER__",
        "RATATOSKR__OWN_MEDIA__",
    ]
    .iter()
    .any(|section| key.starts_with(section))
}

/// Applies one entry of the three sections; `false` when the key is unknown.
pub(super) fn apply_environment(
    config: &mut Config,
    key: &str,
    value: &str,
    violations: &mut Vec<Violation>,
) -> bool {
    let mut refuse = |rule: &'static str| {
        violations.push(Violation {
            key: key.to_owned(),
            rule,
        });
    };
    match key {
        KEYRING => config.credentials.keyring = Some(SecretString::from(value)),
        CURRENT_KEY_VERSION => match parse_positive::<u32>(value) {
            Ok(parsed) => config.credentials.current_key_version = Some(parsed),
            Err(rule) => refuse(rule),
        },
        BASE_URL => value.clone_into(&mut config.provider.base_url),
        CADENCE_SECONDS => match parse_positive::<u32>(value) {
            Ok(parsed) => config.own_media.cadence_seconds = parsed,
            Err(rule) => refuse(rule),
        },
        FACTS_PER_PASS => match parse_positive::<u32>(value) {
            Ok(parsed) => config.own_media.facts_per_pass = parsed,
            Err(rule) => refuse(rule),
        },
        _ => return false,
    }
    true
}

/// Checks the three loaded sections.
pub(super) fn validate(config: &Config, violations: &mut Vec<Violation>) {
    let mut refuse = |key: &str, rule: &'static str| {
        violations.push(Violation {
            key: key.to_owned(),
            rule,
        });
    };
    let credentials = &config.credentials;
    match (&credentials.keyring, credentials.current_key_version) {
        (None, None) => {}
        (None, Some(_)) => refuse(KEYRING, "is required with a key version"),
        (Some(_), None) => refuse(CURRENT_KEY_VERSION, "is required with a keyring"),
        (Some(keyring), Some(current)) => match decode_keyring(keyring.expose_secret()) {
            Ok(keys) if keys.contains_key(&current) => {}
            Ok(_) => refuse(CURRENT_KEY_VERSION, "must name a key of the keyring"),
            Err(rule) => refuse(KEYRING, rule),
        },
    }
    if config.provider.base_url != META_ORIGIN && !is_local_fake(&config.provider.base_url) {
        refuse(
            BASE_URL,
            "must be the origin of Meta or an http:// origin on a numeric loopback address",
        );
    }
    validate_range(
        config.own_media.cadence_seconds.into(),
        300,
        86_400,
        CADENCE_SECONDS,
        violations,
    );
    validate_range(
        config.own_media.facts_per_pass.into(),
        1,
        500,
        FACTS_PER_PASS,
        violations,
    );
}

/// A token must not leave the host for any origin but the one of Meta.
fn is_local_fake(origin: &str) -> bool {
    origin
        .strip_prefix("http://")
        .and_then(|authority| authority.parse::<std::net::SocketAddr>().ok())
        .is_some_and(|address| address.ip().is_loopback() && address.port() != 0)
}

fn decode_keyring(encoded: &str) -> Result<BTreeMap<u32, [u8; KEY_LEN]>, &'static str> {
    let mut keys = BTreeMap::new();
    for entry in encoded.split(',') {
        let (version, key) = entry
            .split_once(':')
            .ok_or("must contain version:key entries")?;
        let version = parse_positive::<u32>(version)
            .map_err(|_| "must contain positive integer key versions")?;
        let key = base64::engine::general_purpose::STANDARD
            .decode(key)
            .map_err(|_| "must contain valid base64 keys")?;
        let key = <[u8; KEY_LEN]>::try_from(key).map_err(|_| "each key must have 32 bytes")?;
        if keys.insert(version, key).is_some() {
            return Err("must not repeat a key version");
        }
    }
    Ok(keys)
}
