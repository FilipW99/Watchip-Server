//! Database access. SQLite through sqlx; migrations are embedded in the binary.

pub mod items;
pub mod keyframes;
pub mod libraries;
pub mod subtitle_timing;
pub mod subtitles;
pub mod users;
pub mod watch;

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

/// Bytes of write-ahead log kept after a checkpoint.
const JOURNAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;

pub async fn connect(path: &Path) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10))
        // Shrink the write-ahead log back to this size after checkpoints;
        // a full library scan grows it to hundreds of megabytes.
        .pragma("journal_size_limit", JOURNAL_SIZE_LIMIT.to_string());
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(options)
        .await
        .with_context(|| format!("opening database {}", path.display()))?;
    migrate(&pool).await?;
    Ok(pool)
}

/// An in-memory database, used by tests.
pub async fn connect_in_memory() -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
    // A single connection, so every query sees the same in-memory database.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    migrate(&pool).await?;
    Ok(pool)
}

/// Copies the write-ahead log into the database and empties it, e.g. after a
/// library scan. Readers that are still busy can leave part of it for later.
pub async fn checkpoint(pool: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await
        .map(|_| ())
}

async fn migrate(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .context("running database migrations")
}

/// Server-wide settings stored in the `settings` table.
pub mod settings {
    use sqlx::SqlitePool;

    pub const TMDB_API_KEY: &str = "tmdb_api_key";
    pub const METADATA_LANGUAGE: &str = "metadata_language";
    pub const OPENSUBTITLES_USERNAME: &str = "opensubtitles_username";
    pub const OPENSUBTITLES_PASSWORD: &str = "opensubtitles_password";
    pub const SUBDL_API_KEY: &str = "subdl_api_key";
    /// Comma-separated ISO 639-2/B codes.
    pub const AUTO_SUBTITLE_LANGUAGES: &str = "auto_subtitle_languages";
    /// "true" or "false"; see `update::UpdateSettings`.
    pub const UPDATE_CHECK: &str = "update_check";
    pub const UPDATE_AUTOMATIC: &str = "update_automatic";
    pub const UPDATE_PRERELEASES: &str = "update_prereleases";
    /// JSON `update::LastUpdate`.
    pub const UPDATE_LAST: &str = "update_last";
    /// JSON list of `cast::ManualDevice`: Chromecasts added by address.
    pub const CAST_DEVICES: &str = "cast_devices";

    pub async fn get(pool: &SqlitePool, key: &str) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await
    }

    pub async fn set(pool: &SqlitePool, key: &str, value: Option<&str>) -> sqlx::Result<()> {
        match value {
            Some(value) => {
                sqlx::query(
                    "INSERT INTO settings (key, value) VALUES (?, ?)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                )
                .bind(key)
                .bind(value)
                .execute(pool)
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM settings WHERE key = ?")
                    .bind(key)
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }
}
