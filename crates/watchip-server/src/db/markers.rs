//! Intros and end credits found in episodes (see `markers`).

use serde::Serialize;
use sqlx::SqlitePool;

use crate::util::now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum MarkerKind {
    Intro,
    Credits,
}

/// How a marker was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum MarkerSource {
    /// A chapter's name.
    Chapters,
    /// Music the episode shares with others of its show.
    Audio,
    /// The picture.
    Video,
}

/// An intro or the end credits of a file, in seconds from its start.
#[derive(Debug, Clone, Copy, PartialEq, sqlx::FromRow)]
pub struct Marker {
    pub kind: MarkerKind,
    pub start_secs: f64,
    pub end_secs: f64,
    pub source: MarkerSource,
}

pub async fn for_file(pool: &SqlitePool, media_file_id: i64) -> sqlx::Result<Vec<Marker>> {
    sqlx::query_as(
        "SELECT kind, start_secs, end_secs, source FROM media_markers
         WHERE media_file_id = ? ORDER BY start_secs",
    )
    .bind(media_file_id)
    .fetch_all(pool)
    .await
}

/// The end credits of every file of an item, with the file's length.
pub async fn credits_of_item(
    pool: &SqlitePool,
    item_id: i64,
) -> sqlx::Result<Vec<(Marker, Option<f64>)>> {
    let rows: Vec<(MarkerKind, f64, f64, MarkerSource, Option<f64>)> = sqlx::query_as(
        "SELECT m.kind, m.start_secs, m.end_secs, m.source, f.duration_secs
         FROM media_markers m JOIN media_files f ON f.id = m.media_file_id
         WHERE f.item_id = ? AND m.kind = 'credits'",
    )
    .bind(item_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, start_secs, end_secs, source, duration)| {
            let marker = Marker {
                kind,
                start_secs,
                end_secs,
                source,
            };
            (marker, duration)
        })
        .collect())
}

/// An episode's file, with what's known of its last look for markers.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EpisodeFile {
    pub id: i64,
    pub item_id: i64,
    pub path: String,
    pub size: i64,
    pub mtime: i64,
    pub duration_secs: Option<f64>,
    pub streams: Option<String>,
    pub added_at: i64,
    pub show_id: Option<i64>,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub scan_size: Option<i64>,
    pub scan_mtime: Option<i64>,
    pub scan_compared: Option<String>,
    pub scan_version: Option<i64>,
}

/// Every probed episode file, ordered by show, season and episode.
pub async fn episode_files(pool: &SqlitePool) -> sqlx::Result<Vec<EpisodeFile>> {
    sqlx::query_as(
        "SELECT f.id, f.item_id, f.path, f.size, f.mtime, f.duration_secs, f.streams,
                f.added_at, s.parent_id AS show_id, e.season_number, e.episode_number,
                m.size AS scan_size, m.mtime AS scan_mtime, m.compared AS scan_compared,
                m.version AS scan_version
         FROM media_files f
         JOIN items e ON e.id = f.item_id AND e.kind = 'episode'
         LEFT JOIN items s ON s.id = e.parent_id
         LEFT JOIN marker_scans m ON m.media_file_id = f.id
         WHERE f.probed_at IS NOT NULL AND f.duration_secs IS NOT NULL
         ORDER BY s.parent_id, e.season_number, e.episode_number, f.id",
    )
    .fetch_all(pool)
    .await
}

/// Replaces the markers found for a file and records the look.
pub async fn store(
    pool: &SqlitePool,
    file: &EpisodeFile,
    compared: &str,
    version: i64,
    markers: &[Marker],
    error: Option<&str>,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM media_markers WHERE media_file_id = ?")
        .bind(file.id)
        .execute(&mut *tx)
        .await?;
    for marker in markers {
        sqlx::query(
            "INSERT INTO media_markers (media_file_id, kind, start_secs, end_secs, source)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(file.id)
        .bind(marker.kind)
        .bind(marker.start_secs)
        .bind(marker.end_secs)
        .bind(marker.source)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO marker_scans (media_file_id, size, mtime, compared, version, error, scanned_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(media_file_id) DO UPDATE SET size = excluded.size, mtime = excluded.mtime,
             compared = excluded.compared, version = excluded.version, error = excluded.error,
             scanned_at = excluded.scanned_at",
    )
    .bind(file.id)
    .bind(file.size)
    .bind(file.mtime)
    .bind(compared)
    .bind(version)
    .bind(error)
    .bind(now())
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}
