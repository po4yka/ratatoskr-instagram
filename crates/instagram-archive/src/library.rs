//! What one owner collected: the captured and imported posts, and the data exports.
//!
//! Every query names the owner, reads at most one page plus one row, and starts from an index
//! on the page key. A page key never changes after its row is written, so a walk from page to
//! page meets a row once, also while an import writes.

use ratatoskr_identifiers::WireTimestamp;
use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::database::{Database, PersistenceError};
use crate::publishing::{instant_from_time, own_media_source_identity, source_identity};

/// How many characters of a text a list shows.
pub const EXCERPT_CHARACTERS: i32 = 280;

/// The page key of a row: its instant, then its identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageKey {
    /// The instant that orders the list.
    pub at: OffsetDateTime,
    /// The identifier that separates equal instants.
    pub id: Uuid,
}

/// One page of a list, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    /// The rows of this page.
    pub items: Vec<T>,
    /// The key of the last row when at least one more row follows.
    pub next: Option<PageKey>,
}

/// What the archive knows about one media item of a post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostMedia {
    /// The type that the evidence proves, or `unknown`.
    #[serde(rename = "type")]
    pub media_type: String,
    /// Whether the archive holds the bytes.
    pub archived: bool,
}

/// How a post came into the archive, and what that proves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Acquisition {
    /// The acquisition method of the published fact.
    pub method: String,
    /// The saved authority of the published fact.
    pub saved_authority: String,
    /// The first data export that named the post; empty for a capture.
    pub data_export_id: Option<Uuid>,
}

/// The newest observation of the source at Instagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Availability {
    /// The kind of the observation, or `unknown` without one.
    pub state: String,
    /// When it was observed.
    pub observed_at: Option<WireTimestamp>,
}

/// The members that a listed post and a single post share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PostFacts {
    /// The `social_source_id` of the published facts.
    pub source_id: Uuid,
    /// The canonical permalink.
    pub permalink: String,
    /// The display author, when the source names one.
    pub author: Option<String>,
    /// When the owner captured the post, or the time that the export gives for its entry.
    pub collected_at: WireTimestamp,
    /// The media items the archive knows of.
    pub media: Vec<PostMedia>,
    /// How the post came into the archive.
    pub acquisition: Acquisition,
    /// The state of the source at Instagram.
    pub availability: Availability,
}

/// A post in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListedPost {
    /// The shared members.
    #[serde(flatten)]
    pub facts: PostFacts,
    /// The first [`EXCERPT_CHARACTERS`] characters of the text.
    pub excerpt: Option<String>,
}

/// One post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Post {
    /// The shared members.
    #[serde(flatten)]
    pub facts: PostFacts,
    /// The whole text of the source, as plain text.
    pub text: Option<String>,
}

/// What the parser found in one data export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportRecords {
    /// Entries that the parser recognized as posts.
    pub posts: i64,
    /// Entries of the recognized file that the parser kept without understanding them.
    pub unknown_records: i64,
    /// Files of the archive that no parser reads.
    pub unknown_sections: i64,
}

/// How one data export compares with the captures of the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportCompleteness {
    /// Posts in the export and in the captures.
    pub matched: i64,
    /// Posts only in the export.
    pub export_only: i64,
    /// Captures that the export does not name.
    pub capture_only: i64,
    /// Captures without an identity to compare.
    pub not_comparable: i64,
    /// The categories found in the archive.
    pub categories: Vec<String>,
    /// The closed warning codes of the parser.
    pub warnings: Vec<String>,
    /// What the comparison does not prove.
    pub disclaimer: String,
}

/// One data export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DataExport {
    /// The identifier of the import run.
    pub data_export_id: Uuid,
    /// The state of the import run.
    pub state: String,
    /// When the archive was received.
    pub received_at: WireTimestamp,
    /// The size of the archive.
    pub size_bytes: i64,
    /// The closed failure class of a failed run.
    pub failure: Option<String>,
    /// What the parser found; empty before the archive is parsed.
    pub records: Option<ExportRecords>,
    /// The completeness report; empty before the run is reconciled.
    pub completeness: Option<ExportCompleteness>,
}

/// Adds a new capture to the posts of its owner.
pub(crate) async fn insert_captured(
    transaction: &mut PgConnection,
    owner: Uuid,
    capture_id: Uuid,
    canonical_url: &str,
    captured_at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into instagram_archive.library_posts
         (source_id, user_ref, capture_id, canonical_url, collected_at)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(source_identity(owner, canonical_url))
    .bind(owner)
    .bind(capture_id)
    .bind(canonical_url)
    .bind(captured_at)
    .execute(transaction)
    .await?;
    Ok(())
}

/// Adds an imported post to the posts of its owner. A later export of the same post changes
/// nothing, because the page key of a row must not move.
pub(crate) async fn insert_imported(
    transaction: &mut PgConnection,
    owner: Uuid,
    import_run_id: Uuid,
    provider_id: &str,
    canonical_url: &str,
    record: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into instagram_archive.library_posts
         (source_id, user_ref, import_run_id, canonical_url, author, collected_at)
         values ($1, $2, $3, $4, $5 ->> 'display_author',
                 to_timestamp(($5 ->> 'observed_at_unix')::bigint))
         on conflict (source_id) do nothing",
    )
    .bind(own_media_source_identity(owner, provider_id))
    .bind(owner)
    .bind(import_run_id)
    .bind(canonical_url)
    .bind(record)
    .execute(transaction)
    .await?;
    Ok(())
}

struct PostRow {
    source_id: Uuid,
    canonical_url: String,
    author: Option<String>,
    collected_at: OffsetDateTime,
    import_run_id: Option<Uuid>,
    method: String,
    saved_authority: String,
    media_type: Option<String>,
    archived: Option<bool>,
    text: Option<String>,
    availability: Option<String>,
    observed_at: Option<OffsetDateTime>,
}

impl FromRow<'_, PgRow> for PostRow {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            source_id: row.try_get("source_id")?,
            canonical_url: row.try_get("canonical_url")?,
            author: row.try_get("author")?,
            collected_at: row.try_get("collected_at")?,
            import_run_id: row.try_get("import_run_id")?,
            method: row.try_get("method")?,
            saved_authority: row.try_get("saved_authority")?,
            media_type: row.try_get("media_type")?,
            archived: row.try_get("archived")?,
            text: row.try_get("text")?,
            availability: row.try_get("availability")?,
            observed_at: row.try_get("observed_at")?,
        })
    }
}

struct ExportRow {
    run_id: Uuid,
    state: String,
    received_at: OffsetDateTime,
    archive_byte_size: i64,
    failure_class: Option<String>,
    parsed: bool,
    post_count: i64,
    unknown_record_count: i64,
    unknown_section_count: i64,
    matched_count: Option<i64>,
    export_only_count: Option<i64>,
    capture_only_count: Option<i64>,
    non_comparable_count: Option<i64>,
    categories: Option<sqlx::types::Json<Vec<String>>>,
    warnings: Option<sqlx::types::Json<Vec<String>>>,
    authority_disclaimer: Option<String>,
}

impl FromRow<'_, PgRow> for ExportRow {
    fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            run_id: row.try_get("run_id")?,
            state: row.try_get("state")?,
            received_at: row.try_get("received_at")?,
            archive_byte_size: row.try_get("archive_byte_size")?,
            failure_class: row.try_get("failure_class")?,
            parsed: row.try_get("parsed")?,
            post_count: row.try_get("post_count")?,
            unknown_record_count: row.try_get("unknown_record_count")?,
            unknown_section_count: row.try_get("unknown_section_count")?,
            matched_count: row.try_get("matched_count")?,
            export_only_count: row.try_get("export_only_count")?,
            capture_only_count: row.try_get("capture_only_count")?,
            non_comparable_count: row.try_get("non_comparable_count")?,
            categories: row.try_get("categories")?,
            warnings: row.try_get("warnings")?,
            authority_disclaimer: row.try_get("authority_disclaimer")?,
        })
    }
}

// An imported post borrows no text and no media facts from the shared media row: another
// source may have filled them, and the export did not name them.
macro_rules! post_query {
    ($text:literal, $rest:literal) => {
        concat!(
            "select p.source_id, p.canonical_url, p.author, p.collected_at, p.import_run_id,
                    coalesce(c.acquisition_method, 'data_export') as method,
                    coalesce(c.saved_authority, 'export_observation') as saved_authority,
                    m.media_type, m.media_state = 'bytes_archived' as archived, ",
            $text,
            " as text, o.availability, o.observed_at
             from instagram_archive.library_posts p
             left join instagram_archive.captures c on c.capture_id = p.capture_id
             left join instagram_archive.media m on m.media_id = c.media_id
             left join lateral (
                 select availability, observed_at
                 from instagram_archive.availability_observations
                 where capture_id = p.capture_id
                 order by observed_at desc, observation_id desc limit 1) o on true ",
            $rest
        )
    };
}

macro_rules! export_query {
    ($rest:literal) => {
        concat!(
            "select r.run_id, r.state, r.received_at, s.archive_byte_size, r.failure_class,
                    r.parser_id is not null as parsed, r.post_count, r.unknown_record_count,
                    r.unknown_section_count, c.matched_count, c.export_only_count,
                    c.capture_only_count, c.non_comparable_count, c.categories, c.warnings,
                    c.authority_disclaimer
             from instagram_archive.import_runs r
             join instagram_archive.export_snapshots s on s.snapshot_id = r.snapshot_id
             left join instagram_archive.export_completeness_reports c on c.run_id = r.run_id ",
            $rest
        )
    };
}

/// One page of posts: owner, instant and identifier of the last key, row limit, excerpt length.
/// The coalesced bounds keep the row comparison an index condition on the first page too.
pub const POSTS_PAGE_QUERY: &str = post_query!(
    "left(m.caption, $5)",
    "where p.user_ref = $1
       and (p.collected_at, p.source_id)
           < (coalesce($2, 'infinity'::timestamptz),
              coalesce($3, 'ffffffff-ffff-ffff-ffff-ffffffffffff'::uuid))
     order by p.collected_at desc, p.source_id desc limit $4"
);

/// One page of data exports: owner, instant and identifier of the last key, row limit.
pub const EXPORTS_PAGE_QUERY: &str = export_query!(
    "where r.user_ref = $1
       and (r.received_at, r.run_id)
           < (coalesce($2, 'infinity'::timestamptz),
              coalesce($3, 'ffffffff-ffff-ffff-ffff-ffffffffffff'::uuid))
     order by r.received_at desc, r.run_id desc limit $4"
);

impl Database {
    /// Reads one page of the captured and imported posts of `owner`, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`PersistenceError`] when the query fails.
    pub async fn posts_page(
        &self,
        owner: Uuid,
        after: Option<PageKey>,
        limit: u8,
    ) -> Result<Page<ListedPost>, PersistenceError> {
        let rows: Vec<PostRow> = sqlx::query_as(POSTS_PAGE_QUERY)
            .bind(owner)
            .bind(after.map(|key| key.at))
            .bind(after.map(|key| key.id))
            .bind(i64::from(limit) + 1)
            .bind(EXCERPT_CHARACTERS)
            .fetch_all(self.pool())
            .await
            .map_err(PersistenceError::Query)?;
        page(rows, limit, PostRow::key, |row| {
            let (facts, excerpt) = row.into_parts()?;
            Ok(ListedPost { facts, excerpt })
        })
    }

    /// Reads one post of `owner`. A post of another owner is as absent as a missing one.
    ///
    /// # Errors
    ///
    /// Returns [`PersistenceError`] when the query fails.
    pub async fn post(
        &self,
        owner: Uuid,
        source_id: Uuid,
    ) -> Result<Option<Post>, PersistenceError> {
        let row: Option<PostRow> = sqlx::query_as(post_query!(
            "m.caption",
            "where p.source_id = $1 and p.user_ref = $2"
        ))
        .bind(source_id)
        .bind(owner)
        .fetch_optional(self.pool())
        .await
        .map_err(PersistenceError::Query)?;
        row.map(|row| {
            let (facts, text) = row.into_parts()?;
            Ok(Post { facts, text })
        })
        .transpose()
    }

    /// Reads one page of the data exports of `owner`, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`PersistenceError`] when the query fails.
    pub async fn data_exports_page(
        &self,
        owner: Uuid,
        after: Option<PageKey>,
        limit: u8,
    ) -> Result<Page<DataExport>, PersistenceError> {
        let rows: Vec<ExportRow> = sqlx::query_as(EXPORTS_PAGE_QUERY)
            .bind(owner)
            .bind(after.map(|key| key.at))
            .bind(after.map(|key| key.id))
            .bind(i64::from(limit) + 1)
            .fetch_all(self.pool())
            .await
            .map_err(PersistenceError::Query)?;
        page(rows, limit, ExportRow::key, ExportRow::into_export)
    }

    /// Reads one data export of `owner`. One of another owner is as absent as a missing one.
    ///
    /// # Errors
    ///
    /// Returns [`PersistenceError`] when the query fails.
    pub async fn data_export(
        &self,
        owner: Uuid,
        run_id: Uuid,
    ) -> Result<Option<DataExport>, PersistenceError> {
        let row: Option<ExportRow> =
            sqlx::query_as(export_query!("where r.run_id = $1 and r.user_ref = $2"))
                .bind(run_id)
                .bind(owner)
                .fetch_optional(self.pool())
                .await
                .map_err(PersistenceError::Query)?;
        row.map(ExportRow::into_export).transpose()
    }
}

/// Cuts the row that only proves a next page, and keys the page by its last row.
fn page<R, T>(
    mut rows: Vec<R>,
    limit: u8,
    key: impl Fn(&R) -> PageKey,
    render: impl Fn(R) -> Result<T, PersistenceError>,
) -> Result<Page<T>, PersistenceError> {
    let more = rows.len() > usize::from(limit);
    rows.truncate(usize::from(limit));
    let next = if more { rows.last().map(key) } else { None };
    let items = rows.into_iter().map(render).collect::<Result<_, _>>()?;
    Ok(Page { items, next })
}

fn wire(value: OffsetDateTime) -> Result<WireTimestamp, PersistenceError> {
    instant_from_time(value, Uuid::nil())
        .map_err(|error| PersistenceError::Query(sqlx::Error::Decode(Box::new(error))))
}

impl PostRow {
    const fn key(&self) -> PageKey {
        PageKey {
            at: self.collected_at,
            id: self.source_id,
        }
    }

    fn into_parts(self) -> Result<(PostFacts, Option<String>), PersistenceError> {
        let media = self
            .media_type
            .map(|media_type| PostMedia {
                media_type,
                archived: self.archived.unwrap_or(false),
            })
            .into_iter()
            .collect();
        let facts = PostFacts {
            source_id: self.source_id,
            permalink: self.canonical_url,
            author: self.author,
            collected_at: wire(self.collected_at)?,
            media,
            acquisition: Acquisition {
                method: self.method,
                saved_authority: self.saved_authority,
                data_export_id: self.import_run_id,
            },
            availability: Availability {
                state: self.availability.unwrap_or_else(|| "unknown".to_owned()),
                observed_at: self.observed_at.map(wire).transpose()?,
            },
        };
        Ok((facts, self.text))
    }
}

impl ExportRow {
    const fn key(&self) -> PageKey {
        PageKey {
            at: self.received_at,
            id: self.run_id,
        }
    }

    fn into_export(self) -> Result<DataExport, PersistenceError> {
        let completeness = self
            .authority_disclaimer
            .map(|disclaimer| ExportCompleteness {
                matched: self.matched_count.unwrap_or_default(),
                export_only: self.export_only_count.unwrap_or_default(),
                capture_only: self.capture_only_count.unwrap_or_default(),
                not_comparable: self.non_comparable_count.unwrap_or_default(),
                categories: self.categories.unwrap_or_default().0,
                warnings: self.warnings.unwrap_or_default().0,
                disclaimer,
            });
        Ok(DataExport {
            data_export_id: self.run_id,
            state: self.state,
            received_at: wire(self.received_at)?,
            size_bytes: self.archive_byte_size,
            failure: self.failure_class,
            records: self.parsed.then_some(ExportRecords {
                posts: self.post_count,
                unknown_records: self.unknown_record_count,
                unknown_sections: self.unknown_section_count,
            }),
            completeness,
        })
    }
}
