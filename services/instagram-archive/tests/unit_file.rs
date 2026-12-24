//! The shipped systemd unit agrees with the shipped configuration example and with the binary.

#![allow(
    clippy::expect_used,
    reason = "a file that is missing from the repository is the failure under test"
)]

use std::path::Path;

fn deploy(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../deploy")
        .join(path);
    std::fs::read_to_string(path).expect("the deploy file exists")
}

/// The value of the one `key=` line of the unit.
fn value<'unit>(unit: &'unit str, key: &str) -> &'unit str {
    let mut values = unit
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| *name == key)
        .map(|(_, value)| value);
    let value = values.next().expect("the unit sets the key");
    assert!(values.next().is_none(), "{key} is set once");
    value
}

#[test]
fn the_unit_runs_the_binary_with_the_files_that_the_example_names() {
    let unit = deploy("systemd/ratatoskr-instagram.service");
    let example = deploy("systemd/instagram.conf.example");

    let binary = format!("/usr/local/bin/{}", binary_name());
    assert_eq!(value(&unit, "ExecStart"), binary);
    assert_eq!(
        value(&unit, "ExecStartPre"),
        format!("{binary} check-config")
    );
    let environment = value(&unit, "EnvironmentFile");
    assert!(example.starts_with(&format!("# {environment},")));

    let readable: Vec<&str> = value(&unit, "ReadOnlyPaths").split(' ').collect();
    let named: Vec<&str> = example
        .lines()
        .filter_map(|line| line.split_once("_PATH="))
        .map(|(_, path)| path)
        .collect();
    assert_eq!(readable, named, "the unit exposes each secret file");
}

#[test]
fn the_unit_gives_the_process_longer_to_stop_than_its_own_window() {
    let unit = deploy("systemd/ratatoskr-instagram.service");
    let limit: u64 = value(&unit, "TimeoutStopSec")
        .trim_end_matches('s')
        .parse()
        .expect("whole seconds");
    let config = ratatoskr_instagram_archive::Config::from_environment(
        [
            ("RATATOSKR__BUS__URL", "nats://127.0.0.1:4222"),
            ("RATATOSKR__PUBLIC_RESOLUTION__ACCESS_TOKEN_PATH", "/token"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned())),
    )
    .expect("the required keys and the defaults are a valid configuration");
    let window = config.limits.shutdown_timeout_ms / 1000;
    assert!(limit > window, "{limit} s against a window of {window} s");
}

#[test]
fn the_user_of_the_unit_is_declared() {
    let unit = deploy("systemd/ratatoskr-instagram.service");
    let users = deploy("sysusers.d/ratatoskr-instagram.conf");
    assert_eq!(value(&unit, "User"), value(&unit, "Group"));
    assert!(users.lines().any(|line| {
        line.split_whitespace().take(2).collect::<Vec<_>>() == ["u", value(&unit, "User")]
    }));
}

fn binary_name() -> &'static str {
    Path::new(env!("CARGO_BIN_EXE_ratatoskr-instagram-archive"))
        .file_name()
        .and_then(|name| name.to_str())
        .expect("the binary has a name")
}
