//! What a pass reads, stores and publishes.

use ratatoskr_instagram_archive::test_support::{meta_fault, own_post};
use serde_json::{Value, json};
use time::Duration;

use super::{Lane, START, USER, hours};

/// `count` posts, newest first: `P0001` is the newest, one hour before [`START`].
fn posts(count: usize) -> Vec<Value> {
    (1..=count)
        .map(|n| {
            let published = START - Duration::hours(i64::try_from(n).expect("a small number"));
            let published = published
                .format(&time::format_description::well_known::Rfc3339)
                .expect("the time formats");
            own_post(
                &format!("P{n:04}"),
                &published,
                Some(&format!("Caption {n}")),
            )
        })
        .collect()
}

fn shortcodes(sources: &[Value]) -> Vec<&str> {
    sources
        .iter()
        .filter_map(|source| source["external_post_id"].as_str())
        .collect()
}

#[tokio::test]
async fn without_an_account_a_pass_asks_nothing() {
    let lane = Lane::new().await;
    assert_eq!(lane.pass(START).await.accounts, 0);
    assert_eq!(lane.meta.take_requests().len(), 0);
    lane.end().await;
}

#[tokio::test]
async fn the_fact_of_an_own_post_carries_the_caption_as_text() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(vec![own_post(
        "Own1",
        "2026-08-01T10:00:00+0000",
        Some("A private caption"),
    )]);
    let summary = lane.pass(START).await;
    assert_eq!((summary.stored, summary.published), (1, 1));
    let facts = lane.facts("evt.social.source.captured.v1").await;
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0]["payload"].get("operation_id"), None);
    let source = &facts[0]["payload"]["source"];
    assert_eq!(source["external_post_id"], "Own1");
    assert_eq!(source["permalink"], "https://www.instagram.com/p/Own1/");
    assert_eq!(source["owner"], format!("user:{USER}"));
    assert_eq!(source["text"], "A private caption");
    assert_eq!(source["acquisition"], "official_api");
    assert_eq!(source["saved_authority"], "authoritative_platform_state");
    assert_eq!(source["upstream_availability"], "available");
    assert_eq!(source["published_at"], "2026-08-01T10:00:00Z");
    assert_eq!(source["captured_at"], "2026-09-01T08:00:00Z");
    lane.end().await;
}

#[tokio::test]
async fn the_first_run_publishes_the_newest_posts_in_small_portions() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(posts(120));
    let first = lane.pass_with(7, START).await;
    assert_eq!((first.stored, first.published), (120, 7));
    assert_eq!(
        lane.meta.take_requests().len(),
        3,
        "three pages of 50 hold 120 posts"
    );
    // The process looks again long before the account is due.
    assert_eq!(lane.pass_with(7, START + hours(0)).await.accounts, 0);
    assert_eq!(lane.captured().await.len(), 7);

    // A post of the last hour goes before the rest of the old ones.
    let mut with_new = vec![own_post("New", "2026-09-01T08:30:00+0000", Some("new"))];
    with_new.extend(posts(120));
    lane.meta.set_posts(with_new);
    assert_eq!(lane.pass_with(3, START + hours(1)).await.published, 3);
    let sources = lane.captured().await;
    assert_eq!(
        shortcodes(&sources),
        [
            "P0001", "P0002", "P0003", "P0004", "P0005", "P0006", "P0007", "New", "P0008", "P0009"
        ]
    );
    lane.end().await;
}

#[tokio::test]
async fn a_later_pass_reads_only_down_to_the_last_complete_walk() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(posts(120));
    lane.pass(START).await;
    let _first = lane.meta.take_requests();
    lane.pass(START + hours(1)).await;
    assert_eq!(lane.meta.take_requests().len(), 1);

    // The post that was the newest one is deleted at Instagram; the walk still ends.
    lane.meta.set_posts(posts(120).split_off(1));
    lane.pass(START + hours(2)).await;
    assert_eq!(lane.meta.take_requests().len(), 1);
    // A post that Meta does not name any more stays.
    assert_eq!(lane.count("own_posts").await, 120);
    assert_eq!(lane.facts("evt.social.source.removed.v1").await.len(), 0);
    lane.end().await;
}

#[tokio::test]
async fn an_old_post_at_the_top_does_not_end_the_walk() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(posts(60).split_off(55));
    lane.pass(START).await;
    let mut pinned = vec![posts(60)[59].clone()];
    pinned.extend(posts(60));
    lane.meta.set_posts(pinned);
    lane.pass(START + hours(1)).await;
    assert_eq!(lane.count("own_posts").await, 60);
    lane.end().await;
}

#[tokio::test]
async fn an_interrupted_walk_keeps_its_pages_and_the_next_one_reads_all() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(posts(120));
    lane.meta.fail("/media", 1, 400, meta_fault(4));
    let first = lane.pass(START).await;
    assert_eq!((first.stored, first.published), (50, 20));
    lane.meta.recover();
    let _first = lane.meta.take_requests();
    lane.pass(START + hours(1)).await;
    assert_eq!(lane.meta.take_requests().len(), 3);
    assert_eq!(lane.count("own_posts").await, 120);
    lane.end().await;
}

#[tokio::test]
async fn a_changed_caption_is_an_update_and_the_same_answer_is_nothing() {
    let lane = Lane::connected().await;
    let post = |caption| vec![own_post("Own1", "2026-08-01T10:00:00+0000", Some(caption))];
    lane.meta.set_posts(post("before"));
    lane.pass(START).await;
    lane.pass(START + hours(1)).await;
    assert_eq!(lane.updated().await.len(), 0);
    lane.meta.set_posts(post("after"));
    lane.pass(START + hours(2)).await;
    let updated = lane.updated().await;
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["text"], "after");
    assert_eq!(updated[0]["captured_at"], "2026-09-01T10:00:00Z");
    assert_eq!(lane.captured().await.len(), 1);
    lane.end().await;
}

#[tokio::test]
async fn a_change_before_the_first_fact_is_still_a_captured_fact() {
    let lane = Lane::connected().await;
    let post = |caption| {
        let mut posts = posts(1);
        posts.push(own_post("Own1", "2026-08-01T10:00:00+0000", Some(caption)));
        posts
    };
    lane.meta.set_posts(post("before"));
    lane.pass_with(1, START).await;
    lane.meta.set_posts(post("after"));
    lane.pass_with(1, START + hours(1)).await;
    let captured = lane.captured().await;
    assert_eq!(shortcodes(&captured), ["P0001", "Own1"]);
    assert_eq!(captured[1]["text"], "after");
    assert_eq!(lane.updated().await.len(), 0);
    lane.end().await;
}

#[tokio::test]
async fn the_stored_answer_has_every_member_and_no_token() {
    let lane = Lane::connected().await;
    lane.meta.set_posts(posts(60));
    lane.pass(START).await;
    let answers: Vec<Vec<u8>> =
        sqlx::query_scalar("select answer from instagram_archive.own_posts")
            .fetch_all(lane.test.database.pool())
            .await
            .expect("the answers read");
    assert_eq!(answers.len(), 60);
    for answer in answers {
        let answer: Value = serde_json::from_slice(&answer).expect("JSON");
        assert_eq!(answer["a_member_of_tomorrow"], json!(true));
        assert!(!answer.to_string().contains(super::TOKEN));
    }
    lane.end().await;
}
