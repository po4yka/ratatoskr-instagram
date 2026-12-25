//! The shapes in which Instagram writes the saved posts of an export. Every value is synthetic.

#![expect(
    clippy::expect_used,
    reason = "synthetic archives fail immediately on broken setup"
)]

use ratatoskr_instagram_archive::data_export::{
    ArchiveLimits, ParsedExport, ParserError, inspect_archive, parse_export,
};
use ratatoskr_instagram_archive::test_support::data_export_zip;
use serde_json::{Value, json};
use zip::CompressionMethod;

const PATH: &str = "your_instagram_activity/saved/saved_posts.json";
const SAVED_AT: i64 = 1_700_000_000;

fn archive(files: &[(&str, &Value)]) -> Vec<u8> {
    let files = files
        .iter()
        .map(|(path, body)| (*path, body.to_string().into_bytes()))
        .collect::<Vec<_>>();
    let files = files
        .iter()
        .map(|(path, body)| (*path, body.as_slice()))
        .collect::<Vec<_>>();
    data_export_zip(&files, CompressionMethod::Deflated).expect("a synthetic ZIP")
}

fn parse(body: &Value) -> ParsedExport {
    parse_export(&archive(&[(PATH, body)]), ArchiveLimits::default()).expect("a supported export")
}

fn refusal(files: &[(&str, &Value)]) -> &'static str {
    parse_export(&archive(files), ArchiveLimits::default())
        .expect_err("a refused export")
        .class()
}

fn warnings(parsed: &ParsedExport) -> Vec<&str> {
    parsed.warnings.iter().map(|warning| warning.code).collect()
}

/// One entry of the shape that Instagram writes since 2026.
fn entry(link: &str, caption_label: &str, caption: &str) -> Value {
    json!({"timestamp": SAVED_AT, "media": [], "fbid": "17900000000000001", "label_values": [
        {"label": "URL", "value": link, "href": link},
        {"label": caption_label, "value": caption},
        {"label": "Title", "value": ""},
        {"title": "Hashtags", "dict": []},
        {"title": "Owner", "dict": [{"title": "", "dict": [
            {"label": "URL", "value": ""},
            {"label": "Name", "value": "Synthetic Creator"},
            {"label": "Username", "value": "synthetic.creator"}]}]}]})
}

/// The one item of `items`.
fn only<T: std::fmt::Debug>(items: &[T]) -> &T {
    assert_eq!(items.len(), 1, "{items:?}");
    items.first().expect("one item")
}

#[test]
fn the_new_shape_gives_the_link_the_time_the_author_and_the_caption() {
    let link = "https://www.instagram.com/reel/NEW01/";
    let parsed = parse(&json!([entry(link, "Caption", "First line\nsecond line")]));
    let record = only(&parsed.records);
    assert_eq!(record.shortcode, "NEW01");
    assert_eq!(record.canonical_url, link);
    assert_eq!(record.observed_at_unix, SAVED_AT);
    assert_eq!(record.display_author.as_deref(), Some("synthetic.creator"));
    assert_eq!(record.text.as_deref(), Some("First line\nsecond line"));
    assert_eq!(warnings(&parsed), Vec::<&str>::new());
}

#[test]
fn a_caption_under_an_unknown_label_is_no_text_and_one_warning() {
    let parsed = parse(&json!([
        entry(
            "https://www.instagram.com/p/OTHER01/",
            "Bijschrift",
            "eerste"
        ),
        entry(
            "https://www.instagram.com/p/OTHER02/",
            "Bijschrift",
            "tweede"
        ),
    ]));
    assert_eq!(parsed.records.len(), 2, "the links do not need a label");
    assert!(parsed.records.iter().all(|record| record.text.is_none()));
    assert_eq!(warnings(&parsed), ["caption_label_unknown"]);
}

#[test]
fn an_empty_or_unusable_caption_is_no_text() {
    let long = "x".repeat(65_537);
    let parsed = parse(&json!([
        entry("https://www.instagram.com/p/EMPTY01/", "Caption", " \n"),
        entry("https://www.instagram.com/p/LONG01/", "Caption", &long),
        entry("https://www.instagram.com/p/NUL01/", "Caption", "a\u{0}b"),
    ]));
    assert_eq!(parsed.records.len(), 3);
    assert!(parsed.records.iter().all(|record| record.text.is_none()));
    assert_eq!(warnings(&parsed), ["caption_unusable"]);
}

#[test]
fn damaged_text_is_repaired_only_when_it_decodes_cleanly() {
    let parsed = parse(&json!([
        entry(
            "https://www.instagram.com/p/A01/",
            "Caption",
            "caf\u{c3}\u{a9}"
        ),
        entry("https://www.instagram.com/p/B01/", "Caption", "café"),
        entry("https://www.instagram.com/p/C01/", "Caption", "Ã© — ok"),
    ]));
    let texts = parsed
        .records
        .iter()
        .map(|record| record.text.as_deref())
        .collect::<Vec<_>>();
    assert_eq!(texts, [Some("café"), Some("café"), Some("Ã© — ok")]);
}

#[test]
fn the_old_shape_needs_no_label_and_has_no_text() {
    let parsed = parse(&json!({"saved_saved_media": [
        {"title": "synthetic_a", "string_map_data": {"Enregistr\u{c3}\u{a9} le": {
            "href": "https://www.instagram.com/p/OLD01/", "timestamp": SAVED_AT}}},
        {"title": "synthetic_b", "string_list_data": [{
            "href": "https://www.instagram.com/p/OLD02/", "value": "synthetic_b",
            "timestamp": SAVED_AT}]},
    ]}));
    let found = parsed
        .records
        .iter()
        .map(|record| (record.shortcode.as_str(), record.display_author.as_deref()))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            ("OLD01", Some("synthetic_a")),
            ("OLD02", Some("synthetic_b"))
        ]
    );
    assert!(parsed.records.iter().all(|record| record.text.is_none()));
    assert_eq!(warnings(&parsed), Vec::<&str>::new());
}

#[test]
fn an_entry_with_links_to_two_posts_is_kept_as_unknown() {
    let mut value = entry("https://www.instagram.com/p/ONE01/", "Caption", "text");
    value["label_values"][2] =
        json!({"label": "Title", "href": "https://www.instagram.com/p/TWO01/"});
    let parsed = parse(&json!([value]));
    assert_eq!(parsed.records, []);
    assert_eq!(parsed.unknown_records.len(), 1);
    assert_eq!(warnings(&parsed), ["unknown_saved_record"]);
}

#[test]
fn a_post_that_the_export_names_twice_is_one_record_with_the_newest_time() {
    let link = "https://www.instagram.com/p/TWICE01/";
    let mut later = entry(link, "Caption", "later");
    later["timestamp"] = json!(SAVED_AT + 60);
    let parsed = parse(&json!([
        entry(link, "Caption", "earlier"),
        later,
        entry(link, "Caption", "earlier"),
    ]));
    let record = only(&parsed.records);
    assert_eq!(record.text.as_deref(), Some("later"));
    assert_eq!(record.observed_at_unix, SAVED_AT + 60);
}

#[test]
fn an_unknown_entry_with_a_nul_character_can_be_stored() {
    let parsed = parse(&json!([{"opaque": "a\u{0}b"}]));
    let unknown = only(&parsed.unknown_records);
    assert_eq!(unknown.raw, json!({"opaque": "a\u{fffd}b"}));
}

#[test]
fn the_file_is_found_below_any_folder() {
    let body = json!([entry(
        "https://www.instagram.com/p/DEEP01/",
        "Caption",
        "text"
    )]);
    for path in [
        "saved/saved_posts.json",
        "instagram-synthetic/your_instagram_activity/saved/saved_posts.json",
    ] {
        let parsed = parse_export(&archive(&[(path, &body)]), ArchiveLimits::default())
            .expect("the file is found");
        assert_eq!(parsed.records.len(), 1, "{path}");
        assert_eq!(parsed.known_entry_path, path);
    }
}

#[test]
fn an_archive_without_a_readable_file_says_what_is_missing() {
    let list = json!([]);
    let page = json!("synthetic page");
    let own = "your_instagram_activity/media/posts_1.json";
    assert_eq!(refusal(&[(own, &list)]), "parser_saved_posts_missing");
    let html = "your_instagram_activity/saved/saved_posts.html";
    assert_eq!(refusal(&[(html, &page)]), "parser_html_format");
    assert_eq!(
        refusal(&[("your_instagram_activity/likes/liked_posts.html", &page)]),
        "parser_html_format"
    );
    assert_eq!(
        refusal(&[
            ("a/saved/saved_posts.json", &list),
            ("b/saved/saved_posts.json", &list)
        ]),
        "parser_several_exports"
    );
    assert_eq!(
        refusal(&[(PATH, &json!({"future": []}))]),
        "parser_unsupported_layout"
    );
    let broken = data_export_zip(&[(PATH, b"[{")], CompressionMethod::Stored).expect("a ZIP");
    assert_eq!(
        parse_export(&broken, ArchiveLimits::default()).expect_err("broken JSON"),
        ParserError::InvalidJson
    );
}

#[test]
fn an_export_without_saved_posts_is_a_finished_import() {
    let parsed = parse(&json!([]));
    assert_eq!(parsed.records, []);
    assert_eq!(warnings(&parsed), Vec::<&str>::new());
}

/// Writes the directory of a small ZIP as ZIP64, which a streaming writer may do.
fn with_zip64_directory(mut archive: Vec<u8>, sentinels: bool) -> Vec<u8> {
    let end = archive.split_off(archive.len() - 22);
    let field = |from: usize, to: usize| {
        end.get(from..to)
            .expect("an end record")
            .iter()
            .rev()
            .fold(0_u64, |value, byte| (value << 8) | u64::from(*byte))
    };
    let (entries, size, offset) = (field(10, 12), field(12, 16), field(16, 20));
    let record_at = u64::try_from(archive.len()).expect("a small archive");
    archive.extend_from_slice(b"PK\x06\x06");
    archive.extend_from_slice(&44_u64.to_le_bytes());
    archive.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for value in [entries, entries, size, offset] {
        archive.extend_from_slice(&value.to_le_bytes());
    }
    archive.extend_from_slice(b"PK\x06\x07\0\0\0\0");
    archive.extend_from_slice(&record_at.to_le_bytes());
    archive.extend_from_slice(&1_u32.to_le_bytes());
    if sentinels {
        archive.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        archive.extend_from_slice(&[0xff; 12]);
        archive.extend_from_slice(&[0, 0]);
    } else {
        archive.extend_from_slice(&end);
    }
    archive
}

#[test]
fn a_zip64_directory_in_a_small_file_is_read() {
    let body = json!([entry(
        "https://www.instagram.com/p/ZIP6401/",
        "Caption",
        "text"
    )]);
    let plain = archive(&[(PATH, &body), ("other/file.json", &json!({}))]);
    for sentinels in [true, false] {
        let parsed = parse_export(
            &with_zip64_directory(plain.clone(), sentinels),
            ArchiveLimits::default(),
        )
        .expect("a ZIP64 directory is no refusal");
        assert_eq!(parsed.records.len(), 1, "sentinels: {sentinels}");
    }
    let mut torn = with_zip64_directory(plain, true);
    let locator = torn.len() - 22 - 20;
    torn.get_mut(locator + 8..locator + 16)
        .expect("a locator")
        .copy_from_slice(&u64::MAX.to_le_bytes());
    inspect_archive(&torn, ArchiveLimits::default()).expect_err("a locator outside the file");
}

#[test]
fn the_folders_of_a_repacked_archive_are_no_refusal() {
    let body = json!([entry(
        "https://www.instagram.com/p/FOLDER01/",
        "Caption",
        "text"
    )])
    .to_string();
    let packed = data_export_zip(
        &[
            ("export/saved/", b""),
            ("export/saved/saved_posts.json", body.as_bytes()),
        ],
        CompressionMethod::Stored,
    )
    .expect("a repacked ZIP");
    let parsed = parse_export(&packed, ArchiveLimits::default()).expect("a folder is no refusal");
    assert_eq!(parsed.records.len(), 1);
    assert!(parsed.unknown_entries.is_empty(), "a folder is no section");
}
