//! Libraries and the folders they cover.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::util::now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "TEXT", rename_all = "lowercase")]
pub enum LibraryKind {
    Movies,
    Shows,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Library {
    pub id: i64,
    pub name: String,
    pub kind: LibraryKind,
    pub created_at: i64,
    pub last_scan_at: Option<i64>,
    #[sqlx(skip)]
    pub paths: Vec<String>,
}

pub async fn list(pool: &SqlitePool) -> sqlx::Result<Vec<Library>> {
    let mut libraries: Vec<Library> = sqlx::query_as(
        "SELECT id, name, kind, created_at, last_scan_at FROM libraries ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await?;
    let paths: Vec<(i64, String)> =
        sqlx::query_as("SELECT library_id, path FROM library_paths ORDER BY path")
            .fetch_all(pool)
            .await?;
    for library in &mut libraries {
        library.paths = paths
            .iter()
            .filter(|(id, _)| *id == library.id)
            .map(|(_, path)| path.clone())
            .collect();
    }
    Ok(libraries)
}

pub async fn get(pool: &SqlitePool, id: i64) -> sqlx::Result<Library> {
    let mut library: Library = sqlx::query_as(
        "SELECT id, name, kind, created_at, last_scan_at FROM libraries WHERE id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    library.paths =
        sqlx::query_scalar("SELECT path FROM library_paths WHERE library_id = ? ORDER BY path")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(library)
}

pub async fn create(
    pool: &SqlitePool,
    name: &str,
    kind: LibraryKind,
    paths: &[String],
) -> sqlx::Result<Library> {
    let mut tx = pool.begin().await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO libraries (name, kind, created_at) VALUES (?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(kind)
    .bind(now())
    .fetch_one(&mut *tx)
    .await?;
    for path in paths {
        sqlx::query("INSERT OR IGNORE INTO library_paths (library_id, path) VALUES (?, ?)")
            .bind(id)
            .bind(path)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    get(pool, id).await
}

pub async fn update(
    pool: &SqlitePool,
    id: i64,
    name: Option<&str>,
    paths: Option<&[String]>,
) -> sqlx::Result<Library> {
    let mut tx = pool.begin().await?;
    if let Some(name) = name {
        sqlx::query("UPDATE libraries SET name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(paths) = paths {
        sqlx::query("DELETE FROM library_paths WHERE library_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for path in paths {
            sqlx::query("INSERT OR IGNORE INTO library_paths (library_id, path) VALUES (?, ?)")
                .bind(id)
                .bind(path)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    get(pool, id).await
}

pub async fn delete(pool: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM libraries WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn mark_scanned(pool: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE libraries SET last_scan_at = ? WHERE id = ?")
        .bind(now())
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// A video file a scan found but couldn't place.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
    pub found_at: i64,
}

pub async fn skipped_files(pool: &SqlitePool, library_id: i64) -> sqlx::Result<Vec<SkippedFile>> {
    sqlx::query_as(
        "SELECT path, reason, found_at FROM skipped_files WHERE library_id = ? ORDER BY path",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await
}

/// How many files each library's scans skipped, by library id.
pub async fn skipped_counts(pool: &SqlitePool) -> sqlx::Result<HashMap<i64, i64>> {
    let rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT library_id, COUNT(*) FROM skipped_files GROUP BY library_id")
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

/// Forgets the skipped files in `remove` and records those in `add`
/// (path, reason), keeping when a file was first skipped.
pub async fn update_skipped(
    pool: &SqlitePool,
    library_id: i64,
    remove: &[String],
    add: &[(String, String)],
) -> sqlx::Result<()> {
    if remove.is_empty() && add.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for path in remove {
        sqlx::query("DELETE FROM skipped_files WHERE library_id = ? AND path = ?")
            .bind(library_id)
            .bind(path)
            .execute(&mut *tx)
            .await?;
    }
    let found_at = now();
    for (path, reason) in add {
        sqlx::query(
            "INSERT INTO skipped_files (library_id, path, reason, found_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT (library_id, path) DO UPDATE SET reason = excluded.reason",
        )
        .bind(library_id)
        .bind(path)
        .bind(reason)
        .bind(found_at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}
