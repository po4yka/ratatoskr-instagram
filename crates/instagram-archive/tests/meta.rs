//! The client of the Instagram API against a fake that answers in the documented shapes.

#![allow(
    clippy::expect_used,
    reason = "a fixture that does not load must stop the test"
)]

use ratatoskr_instagram_archive::meta::{MetaClient, MetaError, ProfessionalType};
use ratatoskr_instagram_archive::test_support::{FakeMeta, meta_fault, own_post};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::json;
use time::macros::datetime;

const ACCOUNT: &str = "17841400000000001";
const TOKEN: &str = "synthetic-token";

async fn fake() -> (FakeMeta, MetaClient, SecretString) {
    let meta = FakeMeta::start(TOKEN).await.expect("the fake starts");
    let client = MetaClient::new(&meta.origin).expect("the client builds");
    (meta, client, SecretString::from(TOKEN))
}

#[tokio::test]
async fn the_profile_names_the_professional_account_of_the_token() {
    let (meta, client, token) = fake().await;
    for (stated, expected) in [
        ("Business", Some(ProfessionalType::Business)),
        ("Media_Creator", Some(ProfessionalType::Creator)),
        ("MEDIA_CREATOR", Some(ProfessionalType::Creator)),
        ("PERSONAL", None),
    ] {
        meta.set_profile("account_type", json!(stated));
        let profile = client.profile(&token).await.expect("the profile reads");
        assert_eq!(profile.provider_account_id, ACCOUNT);
        assert_eq!(profile.username, "synthetic.owner");
        assert_eq!(profile.account_type, expected, "{stated}");
    }
}

#[tokio::test]
async fn an_error_of_meta_is_told_apart_by_its_code() {
    let (meta, client, token) = fake().await;
    for (status, body, expected) in [
        (400, meta_fault(190), MetaError::TokenRefused),
        (401, json!("no code"), MetaError::TokenRefused),
        (400, meta_fault(10), MetaError::PermissionMissing),
        (403, meta_fault(200), MetaError::PermissionMissing),
        // The same status as a missing permission.
        (403, meta_fault(4), MetaError::RateLimited),
        (400, meta_fault(80_002), MetaError::RateLimited),
        (429, json!("no code"), MetaError::RateLimited),
        (400, meta_fault(2), MetaError::Unavailable),
        (503, json!("no code"), MetaError::Unavailable),
        (400, meta_fault(100), MetaError::Unexpected),
        // Nothing says that the token is bad, so the owner does not hear that it is.
        (403, json!("no code"), MetaError::Unexpected),
        (302, json!({}), MetaError::Unexpected),
    ] {
        meta.fail("/me", 0, status, body.clone());
        let error = client.profile(&token).await.expect_err("Meta refuses");
        assert_eq!(error, expected, "{status} {body}");
        meta.recover();
    }
    let mut transient = meta_fault(190);
    transient
        .pointer_mut("/error")
        .and_then(serde_json::Value::as_object_mut)
        .expect("an error object")
        .insert("is_transient".to_owned(), json!(true));
    meta.fail("/me", 0, 400, transient);
    assert_eq!(client.profile(&token).await, Err(MetaError::Unavailable));
}

#[tokio::test]
async fn no_error_shows_the_token_or_the_text_of_meta() {
    let (meta, client, _) = fake().await;
    let secret = SecretString::from("synthetic-secret-token");
    let refused = client.profile(&secret).await.expect_err("a wrong token");
    drop(meta);
    let offline = MetaClient::new("http://127.0.0.1:9").expect("the client builds");
    let unreachable = offline.profile(&secret).await.expect_err("no server");
    assert_eq!(unreachable, MetaError::Unavailable);
    for error in [refused, unreachable] {
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("synthetic"), "{shown}");
    }
}

#[tokio::test]
async fn a_refresh_gives_the_new_token_and_its_lifetime() {
    let (meta, client, token) = fake().await;
    let refreshed = client.refresh(&token).await.expect("the token refreshes");
    assert_eq!(refreshed.token.expose_secret(), meta.token());
    assert_eq!(refreshed.lifetime, time::Duration::seconds(5_183_944));
    // The documentation shows this path without a version.
    assert_eq!(meta.take_requests(), ["/refresh_access_token"]);
}

#[tokio::test]
async fn pages_follow_the_next_link_and_not_the_cursor() {
    let (meta, client, token) = fake().await;
    meta.set_posts(vec![
        own_post("C", "2026-08-03T10:00:00+0000", Some("third")),
        own_post("B", "2026-08-02T10:00:00+0000", None),
        own_post("A", "2026-08-01T10:00:00+0000", Some("  \n")),
    ]);
    let first = client
        .posts(&token, ACCOUNT, 2, None)
        .await
        .expect("the first page reads");
    assert_eq!(first.next.as_deref(), Some("2"));
    let last = client
        .posts(&token, ACCOUNT, 2, first.next.as_deref())
        .await
        .expect("the last page reads");
    // The last page has a cursor too, but no next link.
    assert_eq!(last.next, None);
    assert_eq!(last.posts.len(), 1);
    assert_eq!(last.posts[0].caption, None, "white space is no caption");
    assert_eq!(first.posts[0].caption.as_deref(), Some("third"));
    assert_eq!(first.posts[1].caption, None);
    assert_eq!(first.posts[0].permalink, "https://www.instagram.com/p/C/");
    assert_eq!(first.posts[0].published_at, datetime!(2026-08-03 10:00 UTC));
    let answer = String::from_utf8(first.posts[0].answer.clone()).expect("JSON");
    assert!(answer.contains("a_member_of_tomorrow"));
    assert!(!answer.contains(TOKEN));
    assert_eq!(
        meta.take_requests(),
        [
            "/v27.0/17841400000000001/media limit=2",
            "/v27.0/17841400000000001/media limit=2 after=2"
        ]
    );
}

#[tokio::test]
async fn one_post_that_cannot_be_read_does_not_hide_the_others() {
    let (meta, client, token) = fake().await;
    let mut kinds = Vec::new();
    for (product, kind) in [
        ("REELS", "VIDEO"),
        ("FEED", "CAROUSEL_ALBUM"),
        ("FEED", "VIDEO"),
        ("FEED", "IMAGE"),
        ("HOLOGRAM", "HOLOGRAM"),
    ] {
        let mut post = own_post(kind, "2026-08-03T10:00:00+0000", None);
        post["media_product_type"] = json!(product);
        post["media_type"] = json!(kind);
        kinds.push(post);
    }
    let mut no_permalink = own_post("X", "2026-08-03T10:00:00+0000", None);
    no_permalink["permalink"] = json!("https://example.org/p/X/");
    let no_time = own_post("Y", "yesterday", None);
    let null_byte = own_post("Z", "2026-08-03T10:00:00+0000", Some("a\0b"));
    kinds.extend([no_permalink, no_time, null_byte, json!("not a post")]);
    meta.set_posts(kinds);
    let page = client
        .posts(&token, ACCOUNT, 50, None)
        .await
        .expect("the page reads");
    let types: Vec<_> = page.posts.iter().map(|post| post.media_type).collect();
    assert_eq!(types, ["reel", "carousel", "video", "image", "unknown"]);
    assert_eq!(page.unreadable, 4);
}
