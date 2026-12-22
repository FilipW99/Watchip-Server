//! Keyframes found by reading files through (see `playback::keyframes`).

use sqlx::{AssertSqlSafe, SqlitePool};

use super::items::{FILE_COLUMNS, MediaFile};
use crate::util::now;

/// A stored scan of a file, which counts only while the file has the size
/// and modification time it had then.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoredScan {
    pub size: i64,
    pub mtime: i64,
    pub start_secs: Option<f64>,
    pub times: Option<Vec<u8>>,
    pub error: Option<String>,
}

impl StoredScan {
    pub fn is_current(&self, file: &MediaFile) -> bool {
        self.size == file.size && self.mtime == file.mtime
    }

    /// The keyframe times, or why the scan failed.
    pub fn result(&self) -> Result<(f64, Vec<f64>), String> {
        match &self.times {
            Some(bytes) => Ok((self.start_secs.unwrap_or(0.0), decode_times(bytes))),
            None => Err(self
                .error
                .clone()
                .unwrap_or_else(|| "the file couldn't be read".into())),
        }
    }
}

pub fn encode_times(times: &[f64]) -> Vec<u8> {
    times.iter().flat_map(|t| t.to_le_bytes()).collect()
}

pub fn decode_times(bytes: &[u8]) -> Vec<f64> {
    let (chunks, _) = bytes.as_chunks::<8>();
    chunks
        .iter()
        .map(|chunk| f64::from_le_bytes(*chunk))
        .collect()
}

pub async fn get(pool: &SqlitePool, file_id: i64) -> sqlx::Result<Option<StoredScan>> {
    sqlx::query_as(
        "SELECT size, mtime, start_secs, times, error FROM keyframe_scans WHERE file_id = ?",
    )
    .bind(file_id)
    .fetch_optional(pool)
    .await
}

/// Stores the outcome of scanning `file`: (start time, keyframe times) or
/// why it failed.
pub async fn put(
    pool: &SqlitePool,
    file: &MediaFile,
    result: &Result<(f64, Vec<f64>), String>,
) -> sqlx::Result<()> {
    let (start, times, error) = match result {
        Ok((start, times)) => (Some(*start), Some(encode_times(times)), None),
        Err(error) => (None, None, Some(error.as_str())),
    };
    sqlx::query(
        "INSERT INTO keyframe_scans (file_id, size, mtime, start_secs, times, error, scanned_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(file_id) DO UPDATE SET size = excluded.size, mtime = excluded.mtime,
             start_secs = excluded.start_secs, times = excluded.times,
             error = excluded.error, scanned_at = excluded.scanned_at",
    )
    .bind(file.id)
    .bind(file.size)
    .bind(file.mtime)
    .bind(start)
    .bind(times)
    .bind(error)
    .bind(now())
    .execute(pool)
    .await
    .map(|_| ())
}

/// Files whose video could be copied if their keyframes were known, in
/// containers without a seek index, that haven't been scanned since they
/// last changed.
pub async fn unscanned(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<MediaFile>> {
    let columns = FILE_COLUMNS
        .split(',')
        .map(|column| format!("f.{}", column.trim()))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {columns} FROM media_files f
         LEFT JOIN keyframe_scans k ON k.file_id = f.id
         WHERE f.probed_at IS NOT NULL AND f.duration_secs IS NOT NULL
           AND f.video_codec IN ('h264', 'hevc')
           AND f.container IS NOT NULL
           AND f.container NOT IN ('mkv', 'webm', 'mp4', 'mov')
           AND (k.file_id IS NULL OR k.size != f.size OR k.mtime != f.mtime)
         ORDER BY f.added_at DESC
         LIMIT ?"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_times_as_bytes() {
        let times = [0.0, 1.483, 3986.000001];
        assert_eq!(decode_times(&encode_times(&times)), times);
    }
}
