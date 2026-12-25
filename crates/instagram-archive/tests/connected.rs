//! The connected account: its token, its posts, and the sources that they become.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "a fixture that does not load must stop the test"
)]

#[path = "connected/posts.rs"]
mod posts;
#[path = "connected/sources.rs"]
mod sources;
#[path = "connected/token.rs"]
mod token;

use ratatoskr_instagram_archive::account::{self, AccountReport};
use ratatoskr_instagram_archive::credentials::crypto::CredentialKeyring;
use ratatoskr_instagram_archive::meta::MetaClient;
use ratatoskr_instagram_archive::own_media::{OwnMediaConfig, PassSummary, run_due_passes};
use ratatoskr_instagram_archive::test_support::{FakeMeta, TestDatabase};
use secrecy::SecretString;
use serde_json::Value;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

const USER: Uuid = Uuid::from_u128(0x0199_1000_0000_7000_8000_0000_0000_0003);
const TOKEN: &str = "synthetic-first-token";
const START: OffsetDateTime = datetime!(2026-09-01 08:00 UTC);

/// A database, a fake Meta and what the service needs to work with them.
struct Lane {
    test: TestDatabase,
    meta: FakeMeta,
    client: MetaClient,
    keyring: CredentialKeyring,
}

impl Lane {
    async fn new() -> Self {
        let meta = FakeMeta::start(TOKEN).await.expect("the fake starts");
        Self {
            test: TestDatabase::create().await.expect("a fresh database"),
            client: MetaClient::new(&meta.origin).expect("the client builds"),
            keyring: CredentialKeyring::new(1, [(1, [7; 32])].into()).expect("a keyring"),
            meta,
        }
    }

    /// A lane whose user has connected the account of the fake at [`START`].
    async fn connected() -> Self {
        let lane = Self::new().await;
        lane.connect(USER).await.expect("the account connects");
        let _connect_requests = lane.meta.take_requests();
        lane
    }

    async fn connect(&self, user: Uuid) -> Result<AccountReport, account::AccountError> {
        account::connect(
            &self.test.database,
            &self.client,
            &self.keyring,
            user,
            &SecretString::from(TOKEN),
            START,
        )
        .await
    }

    async fn reconnect(
        &self,
        token: &str,
        now: OffsetDateTime,
    ) -> Result<AccountReport, account::AccountError> {
        account::reconnect(
            &self.test.database,
            &self.client,
            &self.keyring,
            USER,
            &SecretString::from(token),
            now,
        )
        .await
    }

    async fn refresh(&self, now: OffsetDateTime) {
        account::refresh_due_tokens(&self.test.database, &self.client, &self.keyring, now)
            .await
            .expect("the database works");
    }

    async fn pass_with(&self, facts_per_pass: u32, now: OffsetDateTime) -> PassSummary {
        let config = OwnMediaConfig {
            facts_per_pass,
            ..OwnMediaConfig::default()
        };
        run_due_passes(
            &self.test.database,
            &self.client,
            &self.keyring,
            config,
            now,
        )
        .await
        .expect("the database works")
    }

    async fn pass(&self, now: OffsetDateTime) -> PassSummary {
        self.pass_with(20, now).await
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("select connection_status from instagram_archive.accounts")
            .fetch_one(self.test.database.pool())
            .await
            .expect("one account")
    }

    /// The payloads of the outbox rows with this subject, oldest first.
    async fn facts(&self, subject: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "select payload from instagram_archive.outbox where subject = $1 order by position",
        )
        .bind(subject)
        .fetch_all(self.test.database.pool())
        .await
        .expect("the outbox reads")
    }

    /// The `source` of every captured fact, oldest first.
    async fn captured(&self) -> Vec<Value> {
        sources_of(&self.facts("evt.social.source.captured.v1").await)
    }

    async fn updated(&self) -> Vec<Value> {
        sources_of(&self.facts("evt.social.source.updated.v1").await)
    }

    async fn notifications(&self) -> Vec<Value> {
        self.facts("evt.platform.notification.raised.v1").await
    }

    async fn count(&self, table: &'static str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select count(*) from instagram_archive.{table}"
        )))
        .fetch_one(self.test.database.pool())
        .await
        .expect("the table counts")
    }

    async fn end(self) {
        self.test.cleanup().await.expect("the database drops");
    }
}

fn sources_of(facts: &[Value]) -> Vec<Value> {
    facts
        .iter()
        .map(|fact| fact["payload"]["source"].clone())
        .collect()
}

const fn hours(hours: i64) -> Duration {
    Duration::hours(hours)
}
