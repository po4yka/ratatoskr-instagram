//! The commands of the operator, the refresh, and the notification.

use ratatoskr_instagram_archive::account::{self, AccountError};
use ratatoskr_instagram_archive::meta::MetaError;
use ratatoskr_instagram_archive::test_support::{meta_fault, own_post};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::json;
use uuid::Uuid;

use super::{Lane, START, TOKEN, USER, hours};

const OTHER_USER: Uuid = Uuid::from_u128(0x0199_1000_0000_7000_8000_0000_0000_0004);

impl Lane {
    /// Opens the stored token.
    async fn stored_token(&self) -> String {
        let (account_id, envelope): (Uuid, Vec<u8>) = sqlx::query_as(
            "select account_id, access_token_envelope from instagram_archive.credentials",
        )
        .fetch_one(self.test.database.pool())
        .await
        .expect("one credential");
        self.keyring
            .open(account_id, &envelope)
            .expect("the envelope opens")
            .expose_secret()
            .to_owned()
    }
}

#[tokio::test]
async fn connect_checks_the_token_and_stores_it_encrypted() {
    let lane = Lane::new().await;
    let report = lane.connect(USER).await.expect("the account connects");
    assert_eq!(report.username, "synthetic.owner");
    assert_eq!(report.account_type, "business");
    // Who the account is, and one small read that proves the media permission.
    assert_eq!(
        lane.meta.take_requests(),
        ["/v27.0/me", "/v27.0/17841400000000001/media limit=1"]
    );
    assert_eq!(lane.stored_token().await, TOKEN);
    let plain: bool = sqlx::query_scalar(
        "select position($1::bytea in access_token_envelope) > 0 \
         from instagram_archive.credentials",
    )
    .bind(TOKEN.as_bytes())
    .fetch_one(lane.test.database.pool())
    .await
    .expect("the envelope reads");
    assert!(!plain);
    lane.end().await;
}

#[tokio::test]
async fn connect_stores_nothing_that_meta_does_not_confirm() {
    let lane = Lane::new().await;
    lane.meta.fail("/media", 0, 400, meta_fault(10));
    assert!(matches!(
        lane.connect(USER).await,
        Err(AccountError::Meta(MetaError::PermissionMissing))
    ));
    lane.meta.recover();
    lane.meta.set_profile("account_type", json!("PERSONAL"));
    assert!(matches!(
        lane.connect(USER).await,
        Err(AccountError::NotProfessional)
    ));
    lane.meta.accept_token("another");
    assert!(matches!(
        lane.connect(USER).await,
        Err(AccountError::Meta(MetaError::TokenRefused))
    ));
    assert_eq!(lane.count("accounts").await, 0);
    assert_eq!(lane.count("credentials").await, 0);
    lane.end().await;
}

#[tokio::test]
async fn one_user_has_one_account_and_one_account_has_one_user() {
    let lane = Lane::connected().await;
    assert!(matches!(
        lane.connect(USER).await,
        Err(AccountError::AlreadyConnected)
    ));
    // Meta is not asked before the refusal.
    assert_eq!(lane.meta.take_requests().len(), 0);
    assert!(matches!(
        lane.connect(OTHER_USER).await,
        Err(AccountError::ConnectedByAnother)
    ));
    lane.end().await;
}

#[tokio::test]
async fn reconnect_replaces_the_token_of_the_same_account_only() {
    let lane = Lane::connected().await;
    lane.meta.accept_token("synthetic-second-token");
    lane.reconnect("synthetic-second-token", START + hours(1))
        .await
        .expect("the token is replaced");
    assert_eq!(lane.stored_token().await, "synthetic-second-token");

    lane.meta.set_profile("user_id", json!("17841400000000002"));
    assert!(matches!(
        lane.reconnect("synthetic-second-token", START + hours(2))
            .await,
        Err(AccountError::AnotherAccount)
    ));
    assert_eq!(lane.count("accounts").await, 1);
    lane.end().await;
}

#[tokio::test]
async fn disconnect_deletes_the_token_and_keeps_the_posts() {
    let lane = Lane::connected().await;
    lane.meta
        .set_posts(vec![own_post("A", "2026-08-01T10:00:00+0000", Some("one"))]);
    lane.pass(START).await;
    let report = account::disconnect(&lane.test.database, USER, START + hours(1))
        .await
        .expect("the account disconnects");
    assert_eq!(report.username, "synthetic.owner");
    assert_eq!(lane.status().await, "disconnected");
    assert_eq!(lane.count("credentials").await, 0);
    assert_eq!(lane.count("own_posts").await, 1);
    let _earlier = lane.meta.take_requests();
    lane.refresh(START + hours(2_000)).await;
    lane.pass(START + hours(2_000)).await;
    assert_eq!(lane.meta.take_requests().len(), 0);
    assert_eq!(lane.notifications().await.len(), 0);
    assert!(matches!(
        account::disconnect(&lane.test.database, USER, START).await,
        Err(AccountError::NotConnected)
    ));

    lane.connect(USER)
        .await
        .expect("the account connects again");
    assert_eq!(lane.count("accounts").await, 1);
    lane.end().await;
}

#[tokio::test]
async fn a_token_is_refreshed_after_a_day_and_then_every_thirty_days() {
    let lane = Lane::connected().await;
    lane.refresh(START + hours(23)).await;
    assert_eq!(
        lane.meta.take_requests().len(),
        0,
        "Meta refuses a token of 23 hours"
    );
    lane.refresh(START + hours(24)).await;
    assert_eq!(
        lane.meta.take_requests(),
        ["/refresh_access_token", "/v27.0/me"]
    );
    assert_eq!(lane.stored_token().await, "synthetic-refreshed-1");
    lane.refresh(START + hours(24 + 30 * 24 - 1)).await;
    assert_eq!(lane.meta.take_requests().len(), 0);
    lane.refresh(START + hours(24 + 30 * 24)).await;
    assert_eq!(lane.stored_token().await, "synthetic-refreshed-2");
    lane.end().await;
}

#[tokio::test]
async fn a_failed_refresh_is_tried_each_day_until_the_token_ends() {
    let lane = Lane::connected().await;
    lane.meta.fail("/refresh_access_token", 0, 503, json!({}));
    let mut tries = 0;
    for hour in 0..(60 * 24) {
        lane.refresh(START + hours(hour)).await;
        tries += lane.meta.take_requests().len();
    }
    assert_eq!(tries, 59);
    assert_eq!(lane.status().await, "connected");
    assert_eq!(lane.notifications().await.len(), 0);

    lane.refresh(START + hours(60 * 24)).await;
    assert_eq!(lane.status().await, "reauthorization_required");
    assert_eq!(lane.notifications().await.len(), 1);
    lane.end().await;
}

#[tokio::test]
async fn a_refused_refresh_does_not_stop_a_token_that_still_works() {
    let lane = Lane::connected().await;
    lane.meta
        .fail("/refresh_access_token", 0, 400, meta_fault(190));
    lane.refresh(START + hours(24)).await;
    assert_eq!(lane.status().await, "connected");
    assert_eq!(lane.notifications().await.len(), 0);
    lane.meta.accept_token("synthetic-second-token");
    lane.refresh(START + hours(48)).await;
    assert_eq!(lane.status().await, "reauthorization_required");
    assert_eq!(lane.notifications().await.len(), 1);
    lane.end().await;
}

#[tokio::test]
async fn a_new_token_is_stored_although_the_check_after_it_fails() {
    let lane = Lane::connected().await;
    lane.meta.fail("/me", 0, 503, json!({}));
    lane.refresh(START + hours(24)).await;
    assert_eq!(lane.stored_token().await, lane.meta.token());
    assert_eq!(lane.status().await, "connected");
    lane.end().await;
}

#[tokio::test]
async fn a_refresh_takes_the_new_user_name_and_sees_a_personal_account() {
    let lane = Lane::connected().await;
    lane.meta.set_profile("username", json!("renamed.owner"));
    lane.refresh(START + hours(24)).await;
    let name: String = sqlx::query_scalar("select username from instagram_archive.accounts")
        .fetch_one(lane.test.database.pool())
        .await
        .expect("one account");
    assert_eq!(name, "renamed.owner");
    lane.meta.set_profile("account_type", json!("PERSONAL"));
    lane.refresh(START + hours(24 * 31)).await;
    assert_eq!(lane.status().await, "reauthorization_required");
    let notifications = lane.notifications().await;
    assert_eq!(notifications.len(), 1);
    let message = notifications[0]["payload"]["message"].to_string();
    assert!(message.contains("professional"), "{message}");
    lane.end().await;
}

#[tokio::test]
async fn a_refused_token_stops_the_account_and_says_so_once() {
    let lane = Lane::connected().await;
    lane.meta.accept_token("synthetic-second-token");
    lane.pass(START).await;
    assert_eq!(lane.status().await, "reauthorization_required");
    let _refused = lane.meta.take_requests();
    for hour in 1..=100 {
        lane.refresh(START + hours(hour)).await;
        lane.pass(START + hours(hour)).await;
    }
    assert_eq!(lane.meta.take_requests().len(), 0, "the account waits");

    let notifications = lane.notifications().await;
    assert_eq!(notifications.len(), 1);
    let fact = &notifications[0];
    assert_eq!(fact["event_type"], "platform.notification.raised.v1");
    assert_eq!(fact["tenant_id"], format!("user:{USER}"));
    assert_eq!(fact["payload"]["class"], "operation_failed");
    assert_eq!(fact["payload"]["recipient"], format!("user:{USER}"));
    let message = fact["payload"]["message"].to_string();
    assert!(message.contains("synthetic.owner"), "{message}");
    assert!(message.contains(&format!("reconnect {USER}")), "{message}");
    assert!(!fact.to_string().contains(TOKEN));

    // A new token starts the account again, and the next refusal is a new one.
    lane.reconnect("synthetic-second-token", START + hours(101))
        .await
        .expect("the token is replaced");
    assert_eq!(lane.pass(START + hours(101)).await.accounts, 1);
    lane.meta.accept_token("synthetic-third-token");
    lane.pass(START + hours(102)).await;
    assert_eq!(lane.notifications().await.len(), 2);
    lane.end().await;
}

#[tokio::test]
async fn a_refusal_of_a_token_that_was_replaced_changes_nothing() {
    let lane = Lane::connected().await;
    let old: Uuid = sqlx::query_scalar("select credential_id from instagram_archive.credentials")
        .fetch_one(lane.test.database.pool())
        .await
        .expect("one credential");
    lane.reconnect(TOKEN, START + hours(1))
        .await
        .expect("the token is replaced");
    let marked = account::require_new_token(
        &lane.test.database,
        old,
        account::NewTokenReason::TokenRefused,
        START + hours(2),
    )
    .await
    .expect("the database works");
    assert!(!marked);
    assert_eq!(lane.status().await, "connected");
    assert_eq!(lane.notifications().await.len(), 0);
    lane.end().await;
}

#[tokio::test]
async fn a_limit_or_a_fault_of_meta_leaves_the_account_connected() {
    let lane = Lane::connected().await;
    for (hour, fault) in [
        (0, meta_fault(4)),
        (1, meta_fault(2)),
        (2, json!("nonsense")),
    ] {
        lane.meta.fail("/media", 0, 403, fault);
        lane.pass(START + hours(hour)).await;
        lane.meta.recover();
    }
    assert_eq!(lane.status().await, "connected");
    assert_eq!(lane.notifications().await.len(), 0);
    lane.end().await;
}

#[tokio::test]
async fn an_envelope_of_a_missing_key_does_not_blame_the_token() {
    let mut lane = Lane::connected().await;
    lane.keyring = ratatoskr_instagram_archive::credentials::crypto::CredentialKeyring::new(
        2,
        [(2, [9; 32])].into(),
    )
    .expect("a keyring");
    lane.refresh(START + hours(24)).await;
    lane.pass(START + hours(24)).await;
    assert_eq!(lane.meta.take_requests().len(), 0);
    assert_eq!(lane.status().await, "connected");
    let token = SecretString::from(TOKEN);
    account::reconnect(
        &lane.test.database,
        &lane.client,
        &lane.keyring,
        USER,
        &token,
        START + hours(25),
    )
    .await
    .expect("the operator can store the token again");
    lane.end().await;
}
