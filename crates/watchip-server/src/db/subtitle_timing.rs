//! Corrected timing of subtitle tracks (see `subtitles::sync`).

use sqlx::SqlitePool;

use crate::util::now;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct TrackTiming {
    pub track_id: String,
    /// Which version of the subtitles this is for (see the migration).
    pub version: String,
    pub offset_ms: i64,
    pub speed: f64,
    /// Set by a user rather than by syncing.
    pub manual: bool,
    /// What syncing to the speech found, if it ran: "synced", "in_sync" or
    /// "unsure".
    pub sync_result: Option<String>,
}

pub async fn for_file(pool: &SqlitePool, media_file_id: i64) -> sqlx::Result<Vec<TrackTiming>> {
    sqlx::query_as(
        "SELECT track_id, version, offset_ms, speed, manual, sync_result
         FROM subtitle_timing WHERE media_file_id = ?",
    )
    .bind(media_file_id)
    .fetch_all(pool)
    .await
}

pub async fn get(
    pool: &SqlitePool,
    media_file_id: i64,
    track_id: &str,
) -> sqlx::Result<Option<TrackTiming>> {
    sqlx::query_as(
        "SELECT track_id, version, offset_ms, speed, manual, sync_result
         FROM subtitle_timing WHERE media_file_id = ? AND track_id = ?",
    )
    .bind(media_file_id)
    .bind(track_id)
    .fetch_optional(pool)
    .await
}

pub async fn save(pool: &SqlitePool, media_file_id: i64, timing: &TrackTiming) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO subtitle_timing
             (media_file_id, track_id, version, offset_ms, speed, manual, sync_result, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (media_file_id, track_id) DO UPDATE SET
             version = excluded.version, offset_ms = excluded.offset_ms,
             speed = excluded.speed, manual = excluded.manual,
             sync_result = excluded.sync_result, updated_at = excluded.updated_at",
    )
    .bind(media_file_id)
    .bind(&timing.track_id)
    .bind(&timing.version)
    .bind(timing.offset_ms)
    .bind(timing.speed)
    .bind(timing.manual)
    .bind(&timing.sync_result)
    .bind(now())
    .execute(pool)
    .await?;
    Ok(())
}
