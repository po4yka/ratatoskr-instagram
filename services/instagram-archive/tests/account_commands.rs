//! The operator commands of the connected account, and the process that reads its posts.

#![allow(
    clippy::expect_used,
    reason = "process assertions and disposable fixture setup"
)]

use std::io::Write as _;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use ratatoskr_instagram_archive::Database;
use ratatoskr_instagram_archive::credentials::crypto::CredentialKeyring;
use ratatoskr_instagram_archive::meta::MetaClient;
use ratatoskr_instagram_archive::own_media::OwnMediaConfig;
use ratatoskr_instagram_archive::test_support::{FakeMeta, TestDatabase, admin_url, own_post};
use ratatoskr_instagram_archive_service::{RuntimeState, tasks};
use ratatoskr_service_runtime::Supervisor;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "synthetic-operator-token";
const USER: &str = "01991000-0000-7000-8000-000000000003";

/// A database, a fake Meta, and the environment of the service for both.
struct Host {
    test: TestDatabase,
    meta: FakeMeta,
    environment: Vec<(&'static str, String)>,
}

impl Host {
    async fn new() -> Self {
        let test = TestDatabase::create().await.expect("a fresh database");
        let meta = FakeMeta::start(TOKEN).await.expect("the fake starts");
        let admin = admin_url();
        let (server, _) = admin.rsplit_once('/').expect("a URL with a database");
        let environment = vec![
            (
                "RATATOSKR__STORAGE__DATABASE_URL",
                format!("{server}/{}", test.name()),
            ),
            ("RATATOSKR__BUS__URL", "nats://127.0.0.1:4222".to_owned()),
            ("RATATOSKR__PROVIDER__BASE_URL", meta.origin.clone()),
            (
                "RATATOSKR__CREDENTIALS__KEYRING",
                "1:QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=".to_owned(),
            ),
            (
                "RATATOSKR__CREDENTIALS__CURRENT_KEY_VERSION",
                "1".to_owned(),
            ),
        ];
        Self {
            test,
            meta,
            environment,
        }
    }

    /// Runs the binary with `input` on its standard input.
    async fn run(&self, arguments: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ratatoskr-instagram-archive"))
            .args(arguments)
            .env_clear()
            .envs(self.environment.clone())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary runs");
        let mut stdin = child.stdin.take().expect("a pipe");
        // A command that refuses its arguments ends before it reads the pipe.
        let _closed = stdin.write_all(input.as_bytes());
        drop(stdin);
        tokio::task::spawn_blocking(move || child.wait_with_output())
            .await
            .expect("the wait ends")
            .expect("the output reads")
    }
}

fn shown(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_reads_the_token_from_the_standard_input_and_prints_the_user_name() {
    let host = Host::new().await;
    let connected = host.run(&["connect", USER], &format!("{TOKEN}\n")).await;
    assert_eq!(connected.status.code(), Some(0), "{}", shown(&connected));
    let report: Value = serde_json::from_slice(&connected.stdout).expect("one JSON object");
    assert_eq!(report["username"], "synthetic.owner");
    assert_eq!(report["account_type"], "business");
    assert_eq!(report["status"], "connected");

    let again = host.run(&["connect", USER], TOKEN).await;
    assert_eq!(again.status.code(), Some(1));
    assert!(shown(&again).contains("`reconnect`"), "{}", shown(&again));

    let replaced = host.run(&["reconnect", USER], TOKEN).await;
    assert_eq!(replaced.status.code(), Some(0), "{}", shown(&replaced));
    let disconnected = host.run(&["disconnect", USER], "").await;
    assert_eq!(
        disconnected.status.code(),
        Some(0),
        "{}",
        shown(&disconnected)
    );
    let report: Value = serde_json::from_slice(&disconnected.stdout).expect("one JSON object");
    assert_eq!(report["status"], "disconnected");

    for output in [connected, again, replaced, disconnected] {
        assert!(!shown(&output).contains(TOKEN));
    }
    host.test.cleanup().await.expect("the database drops");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_as_an_argument_is_refused_and_not_repeated() {
    let host = Host::new().await;
    for arguments in [
        vec!["connect", USER, TOKEN],
        vec!["connect", TOKEN],
        vec!["reconnect"],
    ] {
        let output = host.run(&arguments, "").await;
        assert_eq!(output.status.code(), Some(2));
        assert!(!shown(&output).contains(TOKEN), "{}", shown(&output));
    }
    for input in ["", "\n", "two words", &"x".repeat(5_000)] {
        let output = host.run(&["connect", USER], input).await;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout.len(), 0);
    }
    let refused = host.run(&["connect", USER], "synthetic-wrong-token").await;
    assert_eq!(refused.status.code(), Some(1));
    assert!(shown(&refused).contains("refused the token"));
    assert!(!shown(&refused).contains("synthetic-wrong-token"));
    host.test.cleanup().await.expect("the database drops");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_keys_only_a_connection_is_refused() {
    let mut host = Host::new().await;
    host.environment
        .retain(|(key, _)| !key.starts_with("RATATOSKR__CREDENTIALS__"));
    let connect = host.run(&["connect", USER], TOKEN).await;
    assert_eq!(connect.status.code(), Some(78));
    assert!(shown(&connect).contains("RATATOSKR__CREDENTIALS__KEYRING"));
    let disconnect = host.run(&["disconnect", USER], "").await;
    assert_eq!(disconnect.status.code(), Some(1));
    assert!(shown(&disconnect).contains("no connected account"));
    host.test.cleanup().await.expect("the database drops");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_running_service_reads_the_posts_of_an_account_that_was_connected_meanwhile() {
    let host = Host::new().await;
    host.meta.set_posts(vec![own_post(
        "Own1",
        "2026-08-01T10:00:00+0000",
        Some("stated by Meta"),
    )]);
    let database: Database = host.test.database.clone();
    let stop = CancellationToken::new();
    let mut supervisor = Supervisor::new(RuntimeState::new().tasks().clone(), stop.clone());
    tasks::sync_own_media(
        &mut supervisor,
        database,
        CredentialKeyring::new(1, [(1, [0x42; 32])].into()).expect("the keys of the environment"),
        MetaClient::new(&host.meta.origin).expect("the client builds"),
        OwnMediaConfig::default(),
        Duration::from_millis(50),
    );
    let connected = host.run(&["connect", USER], TOKEN).await;
    assert_eq!(connected.status.code(), Some(0), "{}", shown(&connected));
    let mut facts = 0_i64;
    for _ in 0..200 {
        facts = sqlx::query_scalar(
            "select count(*) from instagram_archive.outbox \
             where subject = 'evt.social.source.captured.v1'",
        )
        .fetch_one(host.test.database.pool())
        .await
        .expect("the outbox counts");
        if facts > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(facts, 1);
    stop.cancel();
    drop(supervisor);
    host.test.cleanup().await.expect("the database drops");
}
