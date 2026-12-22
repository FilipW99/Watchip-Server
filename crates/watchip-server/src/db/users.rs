//! Users and login sessions.

use serde::Serialize;
use sqlx::SqlitePool;

use crate::util::now;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub is_admin: bool,
    pub created_at: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct UserWithHash {
    pub id: i64,
    pub password_hash: String,
}

pub async fn count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
}

pub async fn create(
    pool: &SqlitePool,
    username: &str,
    password_hash: &str,
    is_admin: bool,
) -> sqlx::Result<User> {
    sqlx::query_as(
        "INSERT INTO users (username, password_hash, is_admin, created_at)
         VALUES (?, ?, ?, ?)
         RETURNING id, username, is_admin, created_at",
    )
    .bind(username)
    .bind(password_hash)
    .bind(is_admin)
    .bind(now())
    .fetch_one(pool)
    .await
}

pub async fn list(pool: &SqlitePool) -> sqlx::Result<Vec<User>> {
    sqlx::query_as("SELECT id, username, is_admin, created_at FROM users ORDER BY username")
        .fetch_all(pool)
        .await
}

pub async fn get(pool: &SqlitePool, id: i64) -> sqlx::Result<User> {
    sqlx::query_as("SELECT id, username, is_admin, created_at FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn find_with_hash(
    pool: &SqlitePool,
    username: &str,
) -> sqlx::Result<Option<UserWithHash>> {
    sqlx::query_as("SELECT id, password_hash FROM users WHERE username = ?")
        .bind(username)
        .fetch_optional(pool)
        .await
}

/// The subtitle language the user last chose (`None` for off).
pub async fn subtitle_language(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT subtitle_language FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn set_subtitle_language(
    pool: &SqlitePool,
    id: i64,
    language: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET subtitle_language = ? WHERE id = ?")
        .bind(language)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether the player starts the next episode by itself when one ends.
pub async fn autoplay_next(pool: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT autoplay_next FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn set_autoplay_next(pool: &SqlitePool, id: i64, on: bool) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET autoplay_next = ? WHERE id = ?")
        .bind(on)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_password(pool: &SqlitePool, id: i64, password_hash: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(password_hash)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &SqlitePool, id: i64) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn admin_count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE is_admin = 1")
        .fetch_one(pool)
        .await
}

pub async fn create_session(
    pool: &SqlitePool,
    token_hash: &str,
    user_id: i64,
    device_name: Option<&str>,
) -> sqlx::Result<()> {
    let now = now();
    sqlx::query(
        "INSERT INTO auth_sessions (token_hash, user_id, device_name, created_at, last_seen_at)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(token_hash)
    .bind(user_id)
    .bind(device_name)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

/// Looks up the user behind a session token hash and records the activity.
pub async fn user_for_session(pool: &SqlitePool, token_hash: &str) -> sqlx::Result<Option<User>> {
    let user: Option<User> = sqlx::query_as(
        "SELECT u.id, u.username, u.is_admin, u.created_at
         FROM auth_sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ?",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    if user.is_some() {
        // Only touch the row once a minute to keep writes down.
        let now = now();
        sqlx::query(
            "UPDATE auth_sessions SET last_seen_at = ? WHERE token_hash = ? AND last_seen_at < ?",
        )
        .bind(now)
        .bind(token_hash)
        .bind(now - 60)
        .execute(pool)
        .await?;
    }
    Ok(user)
}

pub async fn delete_session(pool: &SqlitePool, token_hash: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_sessions_for_user(pool: &SqlitePool, user_id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM auth_sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}
