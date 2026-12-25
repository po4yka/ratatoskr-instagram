//! The client of the Instagram API with Instagram Login.
//!
//! It asks only about the account that the token belongs to: who the account is, which posts it has,
//! and for a new token. Every request is one that Meta documents, with the token in the
//! `access_token` parameter as the documentation shows it. So a URL of this module is a secret: it
//! never enters an error or a log.

use std::time::Duration;

use reqwest::Url;
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::http_client;
use crate::permalink;

/// The one origin of Meta that this service calls.
pub const META_ORIGIN: &str = "https://graph.instagram.com";

/// The version of the API that the requests and the parser of this module follow.
pub const API_VERSION: &str = "v27.0";

/// Posts asked for in one page. Meta documents no largest value.
pub const PAGE_SIZE: u32 = 50;

/// What a page states about each post. Without `media_url`: the service downloads no media.
const POST_FIELDS: &str = "id,caption,media_type,media_product_type,permalink,timestamp";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// The largest answer that is read. JSON can need six bytes for one letter of a caption, so a full
/// page can be larger than a megabyte.
const MAX_ANSWER_BYTES: usize = 4 * 1024 * 1024;

/// The longest caption that the contract of a social source can carry.
const MAX_CAPTION_BYTES: usize = 65_536;

/// How long a token lives when a refresh does not say it.
const TOKEN_LIFETIME: time::Duration = time::Duration::days(60);

/// Why a call to Meta gave no answer. No variant holds a URL, a token or a text of Meta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MetaError {
    /// The token is expired, revoked or not a token. Only a new one helps.
    #[error("Meta refused the token")]
    TokenRefused,
    /// The token does not have the permission for the call. Only a new one helps.
    #[error("the token does not have the permission instagram_business_basic")]
    PermissionMissing,
    /// Too many calls.
    #[error("Meta limits the number of calls now")]
    RateLimited,
    /// No connection, no answer in time, or a fault at Meta.
    #[error("Meta cannot be reached or has a fault")]
    Unavailable,
    /// An answer that this service does not understand.
    #[error("Meta gave an answer that this service does not understand")]
    Unexpected,
}

/// The kinds of professional accounts, which are the ones that the API can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfessionalType {
    /// A business account.
    Business,
    /// A creator account.
    Creator,
}

impl ProfessionalType {
    /// The value stored in `accounts.account_type`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Business => "business",
            Self::Creator => "creator",
        }
    }
}

/// Whose token it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// The identity of the professional account, which also names its media edge.
    pub provider_account_id: String,
    /// The current user name.
    pub username: String,
    /// `None` for a personal account and for a type that this service does not know.
    pub account_type: Option<ProfessionalType>,
}

/// A refreshed token.
#[derive(Debug, Clone)]
pub struct RefreshedToken {
    /// The new token.
    pub token: SecretString,
    /// How long it lives.
    pub lifetime: time::Duration,
}

/// What Meta states about one post of the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatedPost {
    /// The identity of the post at Meta.
    pub provider_media_id: String,
    /// The canonical permalink.
    pub permalink: String,
    /// `image`, `video`, `carousel`, `reel`, or `unknown` for a type that this service does not know.
    pub media_type: &'static str,
    /// The caption, when it holds more than white space.
    pub caption: Option<String>,
    /// When the post was published.
    pub published_at: OffsetDateTime,
    /// The whole answer about this post.
    pub answer: Vec<u8>,
}

/// One page of posts, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostPage {
    /// The posts that can be read.
    pub posts: Vec<StatedPost>,
    /// Posts without a usable identity, permalink, time or caption.
    pub unreadable: u32,
    /// Where the next page starts; `None` on the last page.
    pub next: Option<String>,
}

/// The client.
#[derive(Debug, Clone)]
pub struct MetaClient {
    client: reqwest::Client,
    origin: Url,
}

impl MetaClient {
    /// Builds the client for `origin`, which is [`META_ORIGIN`] or a local fake of it.
    ///
    /// # Errors
    ///
    /// [`MetaError::Unavailable`] when the origin or the TLS configuration is not usable.
    pub fn new(origin: &str) -> Result<Self, MetaError> {
        let origin = Url::parse(origin).map_err(|_| MetaError::Unavailable)?;
        let client = http_client::build(|builder| {
            builder
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
        })
        .ok_or(MetaError::Unavailable)?;
        Ok(Self { client, origin })
    }

    /// Asks whose token it is.
    ///
    /// # Errors
    ///
    /// Returns [`MetaError`].
    pub async fn profile(&self, token: &SecretString) -> Result<Profile, MetaError> {
        let answer = self
            .get(
                &[API_VERSION, "me"],
                &[("fields", "user_id,username,account_type")],
                token,
            )
            .await?;
        parse_profile(&answer).ok_or(MetaError::Unexpected)
    }

    /// Exchanges a token that is at least 24 hours old for a new one.
    ///
    /// # Errors
    ///
    /// Returns [`MetaError`].
    pub async fn refresh(&self, token: &SecretString) -> Result<RefreshedToken, MetaError> {
        #[derive(Deserialize)]
        struct Answer {
            access_token: String,
            expires_in: Option<u32>,
        }
        let answer = self
            .get(
                &["refresh_access_token"],
                &[("grant_type", "ig_refresh_token")],
                token,
            )
            .await?;
        let answer: Answer = serde_json::from_slice(&answer).map_err(|_| MetaError::Unexpected)?;
        if answer.access_token.is_empty() {
            return Err(MetaError::Unexpected);
        }
        Ok(RefreshedToken {
            token: SecretString::from(answer.access_token),
            lifetime: answer.expires_in.map_or(TOKEN_LIFETIME, |seconds| {
                time::Duration::seconds(i64::from(seconds))
            }),
        })
    }

    /// Reads one page of the posts of the account, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`MetaError`].
    pub async fn posts(
        &self,
        token: &SecretString,
        provider_account_id: &str,
        limit: u32,
        after: Option<&str>,
    ) -> Result<PostPage, MetaError> {
        let limit = limit.to_string();
        let mut query = vec![("fields", POST_FIELDS), ("limit", limit.as_str())];
        if let Some(after) = after {
            query.push(("after", after));
        }
        let answer = self
            .get(&[API_VERSION, provider_account_id, "media"], &query, token)
            .await?;
        parse_page(&answer).ok_or(MetaError::Unexpected)
    }

    async fn get(
        &self,
        path: &[&str],
        query: &[(&str, &str)],
        token: &SecretString,
    ) -> Result<Vec<u8>, MetaError> {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|()| MetaError::Unavailable)?
            .clear()
            .extend(path);
        url.query_pairs_mut()
            .extend_pairs(query)
            .append_pair("access_token", token.expose_secret());
        // The error of the client holds the URL, so it ends here.
        let mut response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| MetaError::Unavailable)?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| MetaError::Unavailable)? {
            if body.len().saturating_add(chunk.len()) > MAX_ANSWER_BYTES {
                return Err(MetaError::Unexpected);
            }
            body.extend_from_slice(&chunk);
        }
        if status == 200 {
            return Ok(body);
        }
        Err(classify(status, &body))
    }
}

/// Reads the code that Meta puts into the body of an error. Meta answers a refused token, a missing
/// permission and a limit with the same HTTP statuses, so the status decides only without a code.
fn classify(status: u16, body: &[u8]) -> MetaError {
    #[derive(Deserialize)]
    struct Answer {
        error: Fault,
    }
    #[derive(Deserialize)]
    struct Fault {
        code: u32,
        #[serde(default)]
        is_transient: bool,
    }
    let fault = serde_json::from_slice::<Answer>(body)
        .ok()
        .map(|answer| answer.error);
    match fault {
        Some(fault) if fault.is_transient => MetaError::Unavailable,
        Some(Fault { code, .. }) => match code {
            102 | 190 => MetaError::TokenRefused,
            3 | 10 | 200..=299 => MetaError::PermissionMissing,
            4 | 17 | 32 | 341 | 613 | 80_000..=80_014 => MetaError::RateLimited,
            1 | 2 => MetaError::Unavailable,
            _ if status >= 500 => MetaError::Unavailable,
            _ => MetaError::Unexpected,
        },
        None => match status {
            401 => MetaError::TokenRefused,
            429 => MetaError::RateLimited,
            500.. => MetaError::Unavailable,
            _ => MetaError::Unexpected,
        },
    }
}

/// Reads the profile. The documentation shows it as the first entry of a `data` list, and the API
/// also gives the bare object, so both are accepted.
fn parse_profile(answer: &[u8]) -> Option<Profile> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let profile = answer.pointer("/data/0").unwrap_or(&answer);
    let account_type = match profile
        .get("account_type")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("business") => Some(ProfessionalType::Business),
        Some("media_creator" | "creator") => Some(ProfessionalType::Creator),
        _ => None,
    };
    Some(Profile {
        provider_account_id: identifier(profile.get("user_id")?)?,
        username: profile
            .get("username")?
            .as_str()
            .filter(|name| !name.is_empty())?
            .to_owned(),
        account_type,
    })
}

fn parse_page(answer: &[u8]) -> Option<PostPage> {
    #[derive(Deserialize)]
    struct Answer {
        data: Vec<Value>,
        paging: Option<Paging>,
    }
    #[derive(Deserialize)]
    struct Paging {
        cursors: Option<Cursors>,
        next: Option<serde::de::IgnoredAny>,
    }
    #[derive(Deserialize)]
    struct Cursors {
        after: Option<String>,
    }
    let answer: Answer = serde_json::from_slice(answer).ok()?;
    let mut posts = Vec::with_capacity(answer.data.len());
    let mut unreadable = 0;
    for post in &answer.data {
        match parse_post(post) {
            Some(post) => posts.push(post),
            None => unreadable += 1,
        }
    }
    // A cursor is also on the last page. Only `next` says that there is more, and it holds the token.
    let next = match answer.paging {
        Some(Paging {
            next: Some(_),
            cursors,
        }) => Some(cursors?.after?),
        _ => None,
    };
    Some(PostPage {
        posts,
        unreadable,
        next,
    })
}

fn parse_post(post: &Value) -> Option<StatedPost> {
    let text = |member: &str| post.get(member).and_then(Value::as_str);
    let caption = text("caption").filter(|caption| !caption.trim().is_empty());
    // The database and the contract cannot hold such a caption, and a part of it is not the caption.
    if caption.is_some_and(|caption| caption.contains('\0') || caption.len() > MAX_CAPTION_BYTES) {
        return None;
    }
    Some(StatedPost {
        provider_media_id: identifier(post.get("id")?)?,
        permalink: permalink::canonicalize(text("permalink")?).ok()?.url,
        media_type: match (text("media_product_type"), text("media_type")) {
            (Some("REELS"), _) => "reel",
            (_, Some("IMAGE")) => "image",
            (_, Some("VIDEO")) => "video",
            (_, Some("CAROUSEL_ALBUM")) => "carousel",
            _ => "unknown",
        },
        caption: caption.map(str::to_owned),
        published_at: parse_time(text("timestamp")?)?,
        answer: serde_json::to_vec(post).ok()?,
    })
}

/// An identifier of Meta: digits, as a string or as a number.
fn identifier(value: &Value) -> Option<String> {
    let id = match value {
        Value::String(id) => id.clone(),
        Value::Number(id) => id.to_string(),
        _ => return None,
    };
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_digit())).then_some(id)
}

/// Reads the time of a post. Meta writes the offset without a colon (`+0000`).
fn parse_time(value: &str) -> Option<OffsetDateTime> {
    if let Ok(time) = OffsetDateTime::parse(value, &Rfc3339) {
        return Some(time);
    }
    let (rest, minutes) = value.split_at_checked(value.len().checked_sub(2)?)?;
    OffsetDateTime::parse(&format!("{rest}:{minutes}"), &Rfc3339).ok()
}
