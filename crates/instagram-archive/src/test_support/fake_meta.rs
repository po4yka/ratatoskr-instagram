//! A fake of the Instagram API on a loopback port.
//!
//! It answers in the shapes of the public documentation of Meta. It proves nothing about what Meta
//! really answers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::{Query, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse as _, Response};
use axum::{Json, Router};
use serde_json::{Value, json};

/// A fake with one account.
#[derive(Debug)]
pub struct FakeMeta {
    /// The value for `RATATOSKR__PROVIDER__BASE_URL`.
    pub origin: String,
    state: Arc<Mutex<Account>>,
    server: tokio::task::JoinHandle<()>,
}

/// The account and what the fake was asked.
#[derive(Debug)]
struct Account {
    token: String,
    refreshes: u32,
    profile: Value,
    posts: Vec<Value>,
    faults: Vec<Fault>,
    requests: Vec<String>,
}

#[derive(Debug)]
struct Fault {
    path_end: String,
    after_answers: u32,
    status: u16,
    body: Value,
}

/// The body of an error of Meta with `code`.
#[must_use]
pub fn meta_fault(code: u32) -> Value {
    json!({"error": {"message": "synthetic private text", "type": "OAuthException", "code": code,
                     "fbtrace_id": "synthetic"}})
}

/// A post as Meta states it.
#[must_use]
pub fn own_post(shortcode: &str, published_at: &str, caption: Option<&str>) -> Value {
    let id = shortcode.bytes().fold(17_u64, |id, byte| {
        (id * 131 + u64::from(byte)) % 1_000_000_007
    });
    let mut post = json!({
        "id": id.to_string(),
        "media_type": "IMAGE",
        "media_product_type": "FEED",
        "permalink": format!("https://www.instagram.com/p/{shortcode}/"),
        "timestamp": published_at,
        "a_member_of_tomorrow": true,
    });
    if let (Some(caption), Some(members)) = (caption, post.as_object_mut()) {
        members.insert("caption".to_owned(), caption.into());
    }
    post
}

impl FakeMeta {
    /// Starts a fake whose business account `synthetic.owner` accepts `token`.
    ///
    /// # Errors
    ///
    /// An error when no loopback port can be opened.
    pub async fn start(token: &str) -> std::io::Result<Self> {
        let state = Arc::new(Mutex::new(Account {
            token: token.to_owned(),
            refreshes: 0,
            profile: json!({"user_id": "17841400000000001", "username": "synthetic.owner",
                            "account_type": "Business"}),
            posts: Vec::new(),
            faults: Vec::new(),
            requests: Vec::new(),
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let router = Router::new()
            .fallback(answer)
            .with_state((origin.clone(), Arc::clone(&state)));
        let server = tokio::spawn(async move {
            let _stopped = axum::serve(listener, router).await;
        });
        Ok(Self {
            origin,
            state,
            server,
        })
    }

    fn account(&self) -> MutexGuard<'_, Account> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets one member of the profile.
    pub fn set_profile(&self, member: &str, value: Value) {
        if let Some(profile) = self.account().profile.as_object_mut() {
            profile.insert(member.to_owned(), value);
        }
    }

    /// Sets the only token that is accepted.
    pub fn accept_token(&self, token: &str) {
        token.clone_into(&mut self.account().token);
    }

    /// The token that is accepted now.
    #[must_use]
    pub fn token(&self) -> String {
        self.account().token.clone()
    }

    /// Sets the posts, newest first.
    pub fn set_posts(&self, posts: Vec<Value>) {
        self.account().posts = posts;
    }

    /// Answers with an error on every path with this end, after `after_answers` good answers.
    pub fn fail(&self, path_end: &str, after_answers: u32, status: u16, body: Value) {
        self.account().faults.push(Fault {
            path_end: path_end.to_owned(),
            after_answers,
            status,
            body,
        });
    }

    /// Ends every error of [`FakeMeta::fail`].
    pub fn recover(&self) {
        self.account().faults.clear();
    }

    /// The requests since the last call: path, limit and cursor, without the token.
    #[must_use]
    pub fn take_requests(&self) -> Vec<String> {
        std::mem::take(&mut self.account().requests)
    }
}

impl Drop for FakeMeta {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn answer(
    State((origin, state)): State<(String, Arc<Mutex<Account>>)>,
    uri: Uri,
    Query(query): Query<BTreeMap<String, String>>,
) -> Response {
    let mut account = state.lock().unwrap_or_else(PoisonError::into_inner);
    let path = uri.path();
    let mut request = path.to_owned();
    for member in ["limit", "after"] {
        if let Some(value) = query.get(member) {
            request.extend([" ", member, "=", value.as_str()]);
        }
    }
    account.requests.push(request);
    if let Some(fault) = account
        .faults
        .iter_mut()
        .find(|fault| path.ends_with(&fault.path_end))
    {
        if fault.after_answers == 0 {
            let status = StatusCode::from_u16(fault.status).unwrap_or(StatusCode::IM_A_TEAPOT);
            return (status, Json(fault.body.clone())).into_response();
        }
        fault.after_answers -= 1;
    }
    if query.get("access_token") != Some(&account.token) {
        return (StatusCode::BAD_REQUEST, Json(meta_fault(190))).into_response();
    }
    if path == "/refresh_access_token" {
        account.refreshes += 1;
        account.token = format!("synthetic-refreshed-{}", account.refreshes);
        return Json(
            json!({"access_token": account.token, "token_type": "bearer",
                           "expires_in": 5_183_944}),
        )
        .into_response();
    }
    if path == "/v27.0/me" {
        return Json(json!({"data": [account.profile]})).into_response();
    }
    let edge = account
        .profile
        .get("user_id")
        .and_then(Value::as_str)
        .map(|id| format!("/v27.0/{id}/media"));
    if edge.as_deref() != Some(path) {
        return (StatusCode::BAD_REQUEST, Json(meta_fault(100))).into_response();
    }
    let number = |member: &str| {
        query
            .get(member)
            .and_then(|value| value.parse::<usize>().ok())
    };
    let (start, limit) = (
        number("after").unwrap_or_default(),
        number("limit").unwrap_or(25),
    );
    let page: Vec<Value> = account
        .posts
        .iter()
        .skip(start)
        .take(limit)
        .cloned()
        .collect();
    let end = start + page.len();
    let mut paging = json!({"cursors": {"before": start.to_string(), "after": end.to_string()}});
    if end < account.posts.len()
        && let Some(members) = paging.as_object_mut()
    {
        let next = format!("{origin}{path}?access_token={}&after={end}", account.token);
        members.insert("next".to_owned(), next.into());
    }
    Json(json!({"data": page, "paging": paging})).into_response()
}
