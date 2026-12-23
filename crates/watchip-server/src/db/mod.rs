//! Database access. SQLite through sqlx; migrations are embedded in the binary.

pub mod items;
pub mod keyframes;
pub mod libraries;
pub mod markers;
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
    /// A UUID made on first start; see `server_id`.
    pub const SERVER_ID: &str = "server_id";

    /// The server's id, made the first time it starts: apps use it to tell
    /// servers apart and to recognise one at a new address.
    pub async fn server_id(pool: &SqlitePool) -> sqlx::Result<String> {
        if let Some(id) = get(pool, SERVER_ID).await? {
            return Ok(id);
        }
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT (key) DO NOTHING")
            .bind(SERVER_ID)
            .bind(new_uuid())
            .execute(pool)
            .await?;
        Ok(get(pool, SERVER_ID).await?.unwrap_or_default())
    }

    /// A random (version 4) UUID.
    fn new_uuid() -> String {
        let mut bytes = [0u8; 16];
        rand::fill(&mut bytes[..]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex = hex::encode(bytes);
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn server_id_is_made_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("watchip.db");
        let db = connect(&path).await.unwrap();
        let id = settings::server_id(&db).await.unwrap();
        assert_eq!(id.len(), 36, "{id}");
        assert_eq!(id.matches('-').count(), 4, "{id}");
        assert_eq!(&id[14..15], "4", "version 4: {id}");
        assert_eq!(settings::server_id(&db).await.unwrap(), id);
        db.close().await;
        let db = connect(&path).await.unwrap();
        assert_eq!(settings::server_id(&db).await.unwrap(), id);
        let other = connect_in_memory().await.unwrap();
        assert_ne!(settings::server_id(&other).await.unwrap(), id);
    }
}
