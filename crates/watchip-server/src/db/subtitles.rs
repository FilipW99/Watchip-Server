//! Downloaded subtitles and automatic-search bookkeeping.

use sqlx::SqlitePool;

use crate::util::now;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Downloaded {
    pub id: i64,
    pub media_file_id: i64,
    pub path: String,
    pub language: String,
}

pub struct NewDownload<'a> {
    pub media_file_id: i64,
    pub path: &'a str,
    pub language: &'a str,
    pub provider: &'a str,
    pub provider_id: &'a str,
    pub automatic: bool,
}

/// Records a downloaded file, replacing an earlier record for the same path.
pub async fn record_download(pool: &SqlitePool, download: &NewDownload<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO downloaded_subtitles
             (media_file_id, path, language, provider, provider_id, automatic, downloaded_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (path) DO UPDATE SET
             media_file_id = excluded.media_file_id, language = excluded.language,
             provider = excluded.provider, provider_id = excluded.provider_id,
             automatic = excluded.automatic, downloaded_at = excluded.downloaded_at",
    )
    .bind(download.media_file_id)
    .bind(download.path)
    .bind(download.language)
    .bind(download.provider)
    .bind(download.provider_id)
    .bind(download.automatic)
    .bind(now())
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether Watchip wrote the file at `path` (and may overwrite it).
pub async fn is_downloaded(pool: &SqlitePool, path: &str) -> sqlx::Result<bool> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM downloaded_subtitles WHERE path = ?")
        .bind(path)
        .fetch_one(pool)
        .await?;
    Ok(count > 0)
}

pub async fn downloads_for_file(
    pool: &SqlitePool,
    media_file_id: i64,
) -> sqlx::Result<Vec<Downloaded>> {
    sqlx::query_as(
        "SELECT id, media_file_id, path, language FROM downloaded_subtitles
         WHERE media_file_id = ? ORDER BY id",
    )
    .bind(media_file_id)
    .fetch_all(pool)
    .await
}

/// When automatic downloading last searched for a language for a file.
pub async fn last_search(
    pool: &SqlitePool,
    media_file_id: i64,
    language: &str,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT searched_at FROM subtitle_searches WHERE media_file_id = ? AND language = ?",
    )
    .bind(media_file_id)
    .bind(language)
    .fetch_optional(pool)
    .await
}

pub async fn record_search(
    pool: &SqlitePool,
    media_file_id: i64,
    language: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO subtitle_searches (media_file_id, language, searched_at) VALUES (?, ?, ?)
         ON CONFLICT (media_file_id, language) DO UPDATE SET searched_at = excluded.searched_at",
    )
    .bind(media_file_id)
    .bind(language)
    .bind(now())
    .execute(pool)
    .await?;
    Ok(())
}

/// A playable file and what automatic downloading needs to know about it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Candidate {
    pub media_file_id: i64,
    pub item_id: i64,
    pub path: String,
    pub added_at: i64,
}

/// Every file of the given libraries' movies and episodes, newest first.
pub async fn files_newest_first(
    pool: &SqlitePool,
    library_id: Option<i64>,
) -> sqlx::Result<Vec<Candidate>> {
    sqlx::query_as(
        "SELECT f.id AS media_file_id, f.item_id, f.path, f.added_at
         FROM media_files f JOIN items i ON i.id = f.item_id
         WHERE i.kind IN ('movie', 'episode') AND (? IS NULL OR f.library_id = ?)
         ORDER BY f.added_at DESC, f.id DESC",
    )
    .bind(library_id)
    .bind(library_id)
    .fetch_all(pool)
    .await
}
