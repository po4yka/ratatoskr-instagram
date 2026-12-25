//! One entry of `saved_posts.json`, in every shape that Instagram is known to write.
//!
//! The names of keys and labels follow the language of the account, so a link and an author are
//! found by the shape of their URL. Nothing but its label tells a caption from another text.

use ratatoskr_social_contracts::PostText;
use serde_json::{Map, Value};
use time::OffsetDateTime;

use crate::permalink::{self, CanonicalPermalink};

/// The one label of a caption that is proven. Another language needs a proven label here.
const CAPTION_LABEL: &str = "Caption";
/// Labels of an entry whose text is known to be no caption.
const OTHER_LABELS: [&str; 2] = ["URL", "Title"];

/// What an entry says about its caption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Caption {
    /// The entry holds none.
    Absent,
    /// The text of the post.
    Known(String),
    /// A text under a label that this parser does not know.
    UnknownLabel,
    /// A text that the contract refuses: too long, or with control characters.
    Unusable,
}

/// One saved post.
pub(super) struct SavedPost {
    pub(super) permalink: CanonicalPermalink,
    pub(super) author: Option<String>,
    pub(super) saved_at_unix: i64,
    pub(super) caption: Caption,
}

/// Reads one entry, or names the closed warning code of an entry that stays unknown.
pub(super) fn read(entry: &Value) -> Result<SavedPost, &'static str> {
    let entry = repaired(entry);
    let entry = entry.as_object().ok_or("unknown_saved_record")?;
    let post = match entry.get("label_values") {
        Some(items) => labelled(entry, items.as_array().ok_or("unknown_saved_record")?)?,
        None => keyed(entry)?,
    };
    if OffsetDateTime::from_unix_timestamp(post.saved_at_unix).is_err() {
        return Err("invalid_observation_timestamp");
    }
    Ok(post)
}

/// The shape since 2026: a list of labelled values.
fn labelled(entry: &Map<String, Value>, items: &[Value]) -> Result<SavedPost, &'static str> {
    let links = items.iter().filter_map(|item| text_member(item, "href"));
    Ok(SavedPost {
        permalink: one_post(links)?,
        author: author(items),
        saved_at_unix: entry
            .get("timestamp")
            .and_then(Value::as_i64)
            .ok_or("unknown_saved_record")?,
        caption: caption(items),
    })
}

/// The older shape: an object of named values, or a list of them. It holds no caption.
fn keyed(entry: &Map<String, Value>) -> Result<SavedPost, &'static str> {
    let named = entry.get("string_map_data").and_then(Value::as_object);
    let listed = entry.get("string_list_data").and_then(Value::as_array);
    let values = named
        .into_iter()
        .flat_map(Map::values)
        .chain(listed.into_iter().flatten())
        .filter(|value| text_member(value, "href").is_some())
        .collect::<Vec<_>>();
    let links = values.iter().filter_map(|value| text_member(value, "href"));
    Ok(SavedPost {
        permalink: one_post(links)?,
        author: entry
            .get("title")
            .and_then(Value::as_str)
            .and_then(display_author),
        saved_at_unix: values
            .iter()
            .find_map(|value| value.get("timestamp").and_then(Value::as_i64))
            .ok_or("unknown_saved_record")?,
        caption: Caption::Absent,
    })
}

/// The one post that `links` name. Links to two posts leave open which one was saved.
fn one_post<'a>(links: impl Iterator<Item = &'a str>) -> Result<CanonicalPermalink, &'static str> {
    let mut any = false;
    let mut found: Option<CanonicalPermalink> = None;
    for link in links {
        any = true;
        let Ok(link) = permalink::canonicalize(link) else {
            continue;
        };
        match &found {
            Some(first) if first.shortcode != link.shortcode => return Err("unknown_saved_record"),
            Some(_) => {}
            None => found = Some(link),
        }
    }
    found.ok_or(if any {
        "invalid_saved_permalink"
    } else {
        "unknown_saved_record"
    })
}

fn caption(items: &[Value]) -> Caption {
    let mut unknown_label = false;
    for item in items {
        let (Some(label), Some(text)) = (text_member(item, "label"), text_member(item, "value"))
        else {
            continue;
        };
        if label == CAPTION_LABEL {
            return if text.trim().is_empty() {
                Caption::Absent
            } else if PostText::parse(text).is_ok() {
                Caption::Known(text.to_owned())
            } else {
                Caption::Unusable
            };
        }
        unknown_label |= !OTHER_LABELS.contains(&label)
            && text_member(item, "href").is_none()
            && !text.trim().is_empty();
    }
    if unknown_label {
        Caption::UnknownLabel
    } else {
        Caption::Absent
    }
}

/// The user name in the nested values: the one profile that a link names, else the known label.
fn author(items: &[Value]) -> Option<String> {
    let mut nested = Vec::new();
    for item in items {
        collect_nested(item, &mut nested);
    }
    let mut profiles = nested
        .iter()
        .flat_map(|item| [text_member(item, "href"), text_member(item, "value")])
        .flatten()
        .filter_map(profile_name)
        .collect::<Vec<_>>();
    profiles.sort_unstable();
    profiles.dedup();
    match profiles.as_slice() {
        [name] => display_author(name),
        [] => nested
            .iter()
            .find(|item| text_member(item, "label") == Some("Username"))
            .and_then(|item| text_member(item, "value"))
            .and_then(display_author),
        _ => None,
    }
}

fn collect_nested<'a>(item: &'a Value, found: &mut Vec<&'a Value>) {
    for value in item
        .get("dict")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        found.push(value);
        collect_nested(value, found);
    }
}

/// The name in `https://www.instagram.com/<name>/`.
fn profile_name(link: &str) -> Option<&str> {
    let rest = link.strip_prefix("https://")?;
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let name = rest.strip_prefix("instagram.com/")?.trim_end_matches('/');
    ((1..=30).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_')))
    .then_some(name)
}

fn display_author(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control))
        .then(|| trimmed.to_owned())
}

fn text_member<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Value::as_str)
}

/// A copy of `value` in which every damaged text and key is repaired.
fn repaired(value: &Value) -> Value {
    map_texts(value, &|text| {
        repair(text).unwrap_or_else(|| text.to_owned())
    })
}

/// Undoes UTF-8 bytes that were written as Latin-1. `None` when `text` is not such a text.
fn repair(text: &str) -> Option<String> {
    if text.is_ascii() {
        return None;
    }
    let bytes = text
        .chars()
        .map(u8::try_from)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// A copy of `value` that PostgreSQL can store as `jsonb`, which refuses a NUL character.
pub(super) fn storable(value: &Value) -> Value {
    map_texts(value, &|text| text.replace('\0', "\u{fffd}"))
}

fn map_texts(value: &Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(change(text)),
        Value::Array(items) => items.iter().map(|item| map_texts(item, change)).collect(),
        Value::Object(members) => members
            .iter()
            .map(|(name, member)| (change(name), map_texts(member, change)))
            .collect(),
        other => other.clone(),
    }
}
