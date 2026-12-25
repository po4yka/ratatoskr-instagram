//! Strict disabled-by-default configuration of the parser reprocessing.

use serde::Serialize;

use super::{Config, Violation, parse_positive, validate_range};

/// Finite settings for parser-version projection reprocessing.
#[derive(Debug, Clone, Serialize)]
pub struct ReprocessingConfig {
    /// Whether mutation through the operator CLI is enabled.
    pub enabled: bool,
    /// Maximum plan items committed by one CLI invocation.
    pub max_items_per_invocation: Option<u32>,
}

pub(super) fn validate(config: &Config, violations: &mut Vec<Violation>) {
    validate_item9_section(
        config.reprocessing.enabled,
        "RATATOSKR__REPROCESSING__ENABLED",
        &[(
            config.reprocessing.max_items_per_invocation.map(u64::from),
            1,
            10_000,
            "RATATOSKR__REPROCESSING__MAX_ITEMS_PER_INVOCATION",
        )],
        violations,
    );
}

fn validate_item9_section(
    enabled: bool,
    enabled_key: &str,
    guards: &[(Option<u64>, u64, u64, &str)],
    violations: &mut Vec<Violation>,
) {
    let before = violations.len();
    for (value, minimum, maximum, key) in guards {
        match value {
            Some(value) => validate_range(*value, *minimum, *maximum, key, violations),
            None if enabled => violations.push(Violation {
                key: (*key).to_owned(),
                rule: "is required when the capability is enabled",
            }),
            None => {}
        }
    }
    if enabled && violations.len() > before {
        violations.push(Violation {
            key: enabled_key.to_owned(),
            rule: "requires every finite nonzero guard to be valid",
        });
    }
}

pub(super) fn apply_environment(
    config: &mut Config,
    key: &str,
    value: &str,
    violations: &mut Vec<Violation>,
) -> bool {
    let refused = |rule: &'static str| Violation {
        key: key.to_owned(),
        rule,
    };
    match key {
        "RATATOSKR__REPROCESSING__ENABLED" => match value {
            "true" => config.reprocessing.enabled = true,
            "false" => config.reprocessing.enabled = false,
            _ => violations.push(refused("must be true or false")),
        },
        "RATATOSKR__REPROCESSING__MAX_ITEMS_PER_INVOCATION" => match parse_positive::<u32>(value) {
            Ok(parsed) => config.reprocessing.max_items_per_invocation = Some(parsed),
            Err(rule) => violations.push(refused(rule)),
        },
        _ => return false,
    }
    true
}
