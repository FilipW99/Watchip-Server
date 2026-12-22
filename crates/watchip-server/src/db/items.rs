//! Items (movies, shows, seasons, episodes) and the media files behind them.
//!
//! Queries marked `AssertSqlSafe` are built with `format!`, but only ever
//! splice in constant column lists, ORDER BY clauses chosen from an enum and
//! `?` placeholders. Values always go through `.bind()`.

use serde::{Deserialize, Serialize, Serializer};
use sqlx::{AssertSqlSafe, SqlitePool};

use crate::util::{now, sort_title};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum ItemKind {
    Movie,
    Show,
    Season,
    Episode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum MetadataStatus {
    Pending,
    Matched,
    Unmatched,
    Error,
    /// Metadata was set by hand and won't be replaced by automatic matching.
    Locked,
}

/// Serializes a JSON-array column (stored as text) as a real JSON array.
fn as_json_list<S: Serializer>(value: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    let list: Vec<String> = value
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    list.serialize(serializer)
}

/// Serializes a JSON column (stored as text) as raw JSON.
fn as_json_value<S: Serializer>(value: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    let parsed: serde_json::Value = value
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or(serde_json::Value::Array(Vec::new()));
    parsed.serialize(serializer)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Item {
    pub id: i64,
    pub library_id: i64,
    pub kind: ItemKind,
    pub parent_id: Option<i64>,
    #[serde(skip)]
    pub match_key: String,
    pub title: String,
    #[serde(skip)]
    pub sort_title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    #[serde(serialize_with = "as_json_list")]
    pub genres: Option<String>,
    pub rating: Option<f64>,
    pub runtime_minutes: Option<i64>,
    pub release_date: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub still_path: Option<String>,
    pub tmdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    pub metadata_status: MetadataStatus,
    pub metadata_updated_at: Option<i64>,
    pub added_at: i64,
    pub updated_at: i64,
}

const ITEM_COLUMNS: &str = "id, library_id, kind, parent_id, match_key, title, sort_title, \
    original_title, year, season_number, episode_number, overview, tagline, genres, rating, \
    runtime_minutes, release_date, poster_path, backdrop_path, still_path, tmdb_id, imdb_id, \
    metadata_status, metadata_updated_at, added_at, updated_at";

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MediaFile {
    pub id: i64,
    pub item_id: i64,
    pub library_id: i64,
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub container: Option<String>,
    pub duration_secs: Option<f64>,
    pub bitrate: Option<i64>,
    pub video_codec: Option<String>,
    pub video_profile: Option<String>,
    pub pix_fmt: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<i64>,
    #[serde(serialize_with = "as_json_value")]
    pub streams: Option<String>,
    pub probe_error: Option<String>,
    pub probed_at: Option<i64>,
    pub added_at: i64,
}

pub(crate) const FILE_COLUMNS: &str = "id, item_id, library_id, path, size, mtime, container, duration_secs, \
    bitrate, video_codec, video_profile, pix_fmt, width, height, audio_codec, audio_channels, \
    streams, probe_error, probed_at, added_at";

/// What the scanner knows about a new item before metadata matching.
#[derive(Debug, Clone)]
pub struct NewItem<'a> {
    pub library_id: i64,
    pub kind: ItemKind,
    pub parent_id: Option<i64>,
    pub match_key: &'a str,
    pub title: &'a str,
    pub year: Option<i64>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub tmdb_id: Option<i64>,
}

/// Inserts an item unless one with the same match key exists; returns its id.
pub async fn upsert_item(pool: &SqlitePool, item: &NewItem<'_>) -> sqlx::Result<i64> {
    let now = now();
    sqlx::query_scalar(
        "INSERT INTO items (library_id, kind, parent_id, match_key, title, sort_title, year,
                            season_number, episode_number, tmdb_id, added_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (library_id, match_key) DO UPDATE SET parent_id = excluded.parent_id
         RETURNING id",
    )
    .bind(item.library_id)
    .bind(item.kind)
    .bind(item.parent_id)
    .bind(item.match_key)
    .bind(item.title)
    .bind(sort_title(item.title))
    .bind(item.year)
    .bind(item.season_number)
    .bind(item.episode_number)
    .bind(item.tmdb_id)
    .bind(now)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn get(pool: &SqlitePool, id: i64) -> sqlx::Result<Item> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items WHERE id = ?"
    )))
    .bind(id)
    .fetch_one(pool)
    .await
}

pub async fn get_many(pool: &SqlitePool, ids: &[i64]) -> sqlx::Result<Vec<Item>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!("SELECT {ITEM_COLUMNS} FROM items WHERE id IN ({placeholders})");
    let mut query = sqlx::query_as(AssertSqlSafe(sql));
    for id in ids {
        query = query.bind(id);
    }
    query.fetch_all(pool).await
}

pub async fn children(pool: &SqlitePool, parent_id: i64) -> sqlx::Result<Vec<Item>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items WHERE parent_id = ?
         ORDER BY season_number, episode_number, sort_title"
    )))
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// The episode to play after `episode`: the next one in its season, else the
/// first one of the following season. Specials (season 0) are kept apart:
/// a special leads to the next special, and the last episode of the last
/// season leads nowhere rather than into the specials.
pub async fn next_episode(pool: &SqlitePool, episode: &Item) -> sqlx::Result<Option<Item>> {
    let Some(season_id) = episode.parent_id else {
        return Ok(None);
    };
    let specials = episode.season_number == Some(0);
    // Same order as the show's page: seasons by number, then episodes.
    let episodes: Vec<Item> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items
         WHERE kind = 'episode' AND parent_id IN (
             SELECT s.id FROM items s
             WHERE s.kind = 'season'
               AND s.parent_id = (SELECT parent_id FROM items WHERE id = ?)
               AND (COALESCE(s.season_number, 1) = 0) = ?)
         ORDER BY season_number, episode_number, sort_title"
    )))
    .bind(season_id)
    .bind(specials)
    .fetch_all(pool)
    .await?;
    Ok(episodes
        .into_iter()
        .skip_while(|e| e.id != episode.id)
        .nth(1))
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Title,
    Added,
    Year,
    Rating,
}

/// Top-level items of a library (movies or shows), paged.
pub async fn list_top_level(
    pool: &SqlitePool,
    library_id: i64,
    sort: SortOrder,
    offset: i64,
    limit: i64,
) -> sqlx::Result<(Vec<Item>, i64)> {
    let order = match sort {
        SortOrder::Title => "sort_title ASC",
        SortOrder::Added => "added_at DESC, id DESC",
        SortOrder::Year => "year DESC, sort_title ASC",
        SortOrder::Rating => "rating DESC, sort_title ASC",
    };
    let items = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items
         WHERE library_id = ? AND kind IN ('movie', 'show')
         ORDER BY {order} LIMIT ? OFFSET ?"
    )))
    .bind(library_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let total = sqlx::query_scalar(
        "SELECT COUNT(*) FROM items WHERE library_id = ? AND kind IN ('movie', 'show')",
    )
    .bind(library_id)
    .fetch_one(pool)
    .await?;
    Ok((items, total))
}

/// Movies by date added, or shows by their most recently added episode.
pub async fn recently_added(
    pool: &SqlitePool,
    library_id: i64,
    limit: i64,
) -> sqlx::Result<Vec<Item>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items i
         WHERE i.library_id = ? AND i.kind IN ('movie', 'show')
         ORDER BY CASE WHEN i.kind = 'show' THEN
             (SELECT MAX(e.added_at) FROM items s JOIN items e ON e.parent_id = s.id
              WHERE s.parent_id = i.id)
           ELSE i.added_at END DESC,
           i.id DESC
         LIMIT ?"
    )))
    .bind(library_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn search(pool: &SqlitePool, query: &str, limit: i64) -> sqlx::Result<Vec<Item>> {
    let escaped = query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("%{escaped}%");
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items
         WHERE kind IN ('movie', 'show')
           AND (title LIKE ? ESCAPE '\\' OR original_title LIKE ? ESCAPE '\\')
         ORDER BY sort_title LIMIT ?"
    )))
    .bind(&pattern)
    .bind(&pattern)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Movies and shows that still need automatic metadata matching.
pub async fn pending_metadata(pool: &SqlitePool, library_id: i64) -> sqlx::Result<Vec<Item>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items
         WHERE library_id = ? AND kind IN ('movie', 'show') AND metadata_status = 'pending'
         ORDER BY id"
    )))
    .bind(library_id)
    .fetch_all(pool)
    .await
}

/// Shows whose seasons or episodes were added after the show was matched.
pub async fn shows_with_pending_children(
    pool: &SqlitePool,
    library_id: i64,
) -> sqlx::Result<Vec<Item>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {ITEM_COLUMNS} FROM items sh
         WHERE sh.library_id = ? AND sh.kind = 'show' AND sh.metadata_status IN ('matched', 'locked')
           AND sh.tmdb_id IS NOT NULL
           AND EXISTS (
             SELECT 1 FROM items s LEFT JOIN items e ON e.parent_id = s.id
             WHERE s.parent_id = sh.id
               AND (s.metadata_status = 'pending' OR e.metadata_status = 'pending'))
         ORDER BY sh.id"
    )))
    .bind(library_id)
    .fetch_all(pool)
    .await
}

/// Resets matching so the next metadata pass looks items up again.
pub async fn reset_metadata(pool: &SqlitePool, library_id: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE items SET metadata_status = 'pending'
         WHERE library_id = ? AND metadata_status != 'locked'",
    )
    .bind(library_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Metadata fetched from a provider.
#[derive(Debug, Clone, Default)]
pub struct ItemMetadata {
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub genres: Vec<String>,
    pub rating: Option<f64>,
    pub runtime_minutes: Option<i64>,
    pub release_date: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub still_path: Option<String>,
    pub tmdb_id: Option<i64>,
    pub imdb_id: Option<String>,
}

pub async fn apply_metadata(
    pool: &SqlitePool,
    id: i64,
    meta: &ItemMetadata,
    status: MetadataStatus,
) -> sqlx::Result<()> {
    let genres = if meta.genres.is_empty() {
        None
    } else {
        serde_json::to_string(&meta.genres).ok()
    };
    let now = now();
    sqlx::query(
        "UPDATE items SET
            title = COALESCE(?, title),
            sort_title = COALESCE(?, sort_title),
            original_title = ?,
            year = COALESCE(?, year),
            overview = ?,
            tagline = ?,
            genres = ?,
            rating = ?,
            runtime_minutes = ?,
            release_date = ?,
            poster_path = ?,
            backdrop_path = ?,
            still_path = ?,
            tmdb_id = COALESCE(?, tmdb_id),
            imdb_id = ?,
            metadata_status = ?,
            metadata_updated_at = ?,
            updated_at = ?
         WHERE id = ?",
    )
    .bind(meta.title.as_deref())
    .bind(meta.title.as_deref().map(sort_title))
    .bind(meta.original_title.as_deref())
    .bind(meta.year)
    .bind(meta.overview.as_deref())
    .bind(meta.tagline.as_deref())
    .bind(genres)
    .bind(meta.rating)
    .bind(meta.runtime_minutes)
    .bind(meta.release_date.as_deref())
    .bind(meta.poster_path.as_deref())
    .bind(meta.backdrop_path.as_deref())
    .bind(meta.still_path.as_deref())
    .bind(meta.tmdb_id)
    .bind(meta.imdb_id.as_deref())
    .bind(status)
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn set_metadata_status(
    pool: &SqlitePool,
    id: i64,
    status: MetadataStatus,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE items SET metadata_status = ?, metadata_updated_at = ? WHERE id = ?")
        .bind(status)
        .bind(now())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Points an item at a specific TMDB entry and queues it for matching.
pub async fn set_tmdb_id(pool: &SqlitePool, id: i64, tmdb_id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE items SET tmdb_id = ?, metadata_status = 'pending' WHERE id = ?")
        .bind(tmdb_id)
        .bind(id)
        .execute(pool)
        .await?;
    // Children are re-matched against the new show.
    sqlx::query(
        "UPDATE items SET metadata_status = 'pending'
         WHERE parent_id = ? OR parent_id IN (SELECT id FROM items WHERE parent_id = ?)",
    )
    .bind(id)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

// ----- media files -----

/// Minimal view of a known file, used by the scanner to skip unchanged files.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct KnownFile {
    pub id: i64,
    pub item_id: i64,
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub probed_at: Option<i64>,
}

pub async fn known_files(pool: &SqlitePool, library_id: i64) -> sqlx::Result<Vec<KnownFile>> {
    sqlx::query_as(
        "SELECT id, item_id, path, size, mtime, probed_at FROM media_files WHERE library_id = ?",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await
}

pub async fn files_for_item(pool: &SqlitePool, item_id: i64) -> sqlx::Result<Vec<MediaFile>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {FILE_COLUMNS} FROM media_files WHERE item_id = ? ORDER BY height DESC, size DESC"
    )))
    .bind(item_id)
    .fetch_all(pool)
    .await
}

pub async fn get_file(pool: &SqlitePool, id: i64) -> sqlx::Result<MediaFile> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {FILE_COLUMNS} FROM media_files WHERE id = ?"
    )))
    .bind(id)
    .fetch_one(pool)
    .await
}

/// Probe results for a file.
#[derive(Debug, Clone, Default)]
pub struct FileInfo {
    pub container: Option<String>,
    pub duration_secs: Option<f64>,
    pub bitrate: Option<i64>,
    pub video_codec: Option<String>,
    pub video_profile: Option<String>,
    pub pix_fmt: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<i64>,
    pub streams_json: Option<String>,
    pub probe_error: Option<String>,
    pub probed: bool,
}

pub async fn insert_file(
    pool: &SqlitePool,
    item_id: i64,
    library_id: i64,
    path: &str,
    size: i64,
    mtime: i64,
    info: &FileInfo,
) -> sqlx::Result<i64> {
    let now = now();
    sqlx::query_scalar(
        "INSERT INTO media_files (item_id, library_id, path, size, mtime, container, duration_secs,
             bitrate, video_codec, video_profile, pix_fmt, width, height, audio_codec,
             audio_channels, streams, probe_error, probed_at, added_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(item_id)
    .bind(library_id)
    .bind(path)
    .bind(size)
    .bind(mtime)
    .bind(info.container.as_deref())
    .bind(info.duration_secs)
    .bind(info.bitrate)
    .bind(info.video_codec.as_deref())
    .bind(info.video_profile.as_deref())
    .bind(info.pix_fmt.as_deref())
    .bind(info.width)
    .bind(info.height)
    .bind(info.audio_codec.as_deref())
    .bind(info.audio_channels)
    .bind(info.streams_json.as_deref())
    .bind(info.probe_error.as_deref())
    .bind(info.probed.then_some(now))
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn update_file(
    pool: &SqlitePool,
    id: i64,
    item_id: i64,
    size: i64,
    mtime: i64,
    info: &FileInfo,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET item_id = ?, size = ?, mtime = ?, container = ?, duration_secs = ?,
             bitrate = ?, video_codec = ?, video_profile = ?, pix_fmt = ?, width = ?, height = ?,
             audio_codec = ?, audio_channels = ?, streams = ?, probe_error = ?, probed_at = ?
         WHERE id = ?",
    )
    .bind(item_id)
    .bind(size)
    .bind(mtime)
    .bind(info.container.as_deref())
    .bind(info.duration_secs)
    .bind(info.bitrate)
    .bind(info.video_codec.as_deref())
    .bind(info.video_profile.as_deref())
    .bind(info.pix_fmt.as_deref())
    .bind(info.width)
    .bind(info.height)
    .bind(info.audio_codec.as_deref())
    .bind(info.audio_channels)
    .bind(info.streams_json.as_deref())
    .bind(info.probe_error.as_deref())
    .bind(info.probed.then(now))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn relink_file(pool: &SqlitePool, id: i64, item_id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_files SET item_id = ? WHERE id = ?")
        .bind(item_id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_file(pool: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM media_files WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Removes movies and episodes without files, then empty seasons and shows.
pub async fn prune_empty(pool: &SqlitePool, library_id: i64) -> sqlx::Result<u64> {
    let mut removed = 0;
    for sql in [
        "DELETE FROM items WHERE library_id = ? AND kind IN ('movie', 'episode')
           AND NOT EXISTS (SELECT 1 FROM media_files f WHERE f.item_id = items.id)",
        "DELETE FROM items WHERE library_id = ? AND kind = 'season'
           AND NOT EXISTS (SELECT 1 FROM items c WHERE c.parent_id = items.id)",
        "DELETE FROM items WHERE library_id = ? AND kind = 'show'
           AND NOT EXISTS (SELECT 1 FROM items c WHERE c.parent_id = items.id)",
    ] {
        removed += sqlx::query(sql)
            .bind(library_id)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::libraries::{self, LibraryKind};

    async fn add(
        pool: &SqlitePool,
        library_id: i64,
        kind: ItemKind,
        parent_id: Option<i64>,
        season: Option<i64>,
        episode: Option<i64>,
    ) -> i64 {
        let key = format!("{parent_id:?}|{kind:?}|{season:?}|{episode:?}");
        upsert_item(
            pool,
            &NewItem {
                library_id,
                kind,
                parent_id,
                match_key: &key,
                title: &key,
                year: None,
                season_number: season,
                episode_number: episode,
                tmdb_id: None,
            },
        )
        .await
        .unwrap()
    }

    async fn next_id(pool: &SqlitePool, id: i64) -> Option<i64> {
        let episode = get(pool, id).await.unwrap();
        next_episode(pool, &episode).await.unwrap().map(|e| e.id)
    }

    #[tokio::test]
    async fn next_episode_follows_viewing_order() {
        let pool = crate::db::connect_in_memory().await.unwrap();
        let library = libraries::create(&pool, "Shows", LibraryKind::Shows, &[])
            .await
            .unwrap()
            .id;
        let show = add(&pool, library, ItemKind::Show, None, None, None).await;
        let other_show = add(&pool, library, ItemKind::Show, None, Some(9), None).await;
        // Added out of order, with a gap in the numbering.
        let s2 = add(&pool, library, ItemKind::Season, Some(show), Some(2), None).await;
        let s1 = add(&pool, library, ItemKind::Season, Some(show), Some(1), None).await;
        let specials = add(&pool, library, ItemKind::Season, Some(show), Some(0), None).await;
        let s2e1 = add(
            &pool,
            library,
            ItemKind::Episode,
            Some(s2),
            Some(2),
            Some(1),
        )
        .await;
        let s1e3 = add(
            &pool,
            library,
            ItemKind::Episode,
            Some(s1),
            Some(1),
            Some(3),
        )
        .await;
        let s1e1 = add(
            &pool,
            library,
            ItemKind::Episode,
            Some(s1),
            Some(1),
            Some(1),
        )
        .await;
        let sp2 = add(
            &pool,
            library,
            ItemKind::Episode,
            Some(specials),
            Some(0),
            Some(2),
        )
        .await;
        let sp1 = add(
            &pool,
            library,
            ItemKind::Episode,
            Some(specials),
            Some(0),
            Some(1),
        )
        .await;
        let other_season = add(
            &pool,
            library,
            ItemKind::Season,
            Some(other_show),
            Some(3),
            None,
        )
        .await;
        add(
            &pool,
            library,
            ItemKind::Episode,
            Some(other_season),
            Some(3),
            Some(1),
        )
        .await;

        assert_eq!(next_id(&pool, s1e1).await, Some(s1e3), "skips the gap");
        assert_eq!(
            next_id(&pool, s1e3).await,
            Some(s2e1),
            "into the next season"
        );
        assert_eq!(
            next_id(&pool, s2e1).await,
            None,
            "not into the specials or another show"
        );
        assert_eq!(
            next_id(&pool, sp1).await,
            Some(sp2),
            "specials lead to specials"
        );
        assert_eq!(next_id(&pool, sp2).await, None);
    }
}
