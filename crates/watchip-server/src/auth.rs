//! Passwords, session tokens and the extractors that guard API routes.
//!
//! Clients send `Authorization: Bearer <token>`. Tokens are random 256-bit
//! values; only their SHA-256 hash is stored.

use anyhow::Context;
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use sha2::{Digest, Sha256};

use crate::db::users::{self, User};
use crate::error::ApiError;
use crate::state::AppState;
use crate::util::random_id;

pub const MIN_PASSWORD_LEN: usize = 6;

pub async fn hash_password(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|err| anyhow::anyhow!("hashing password: {err}"))
    })
    .await
    .context("password hashing task failed")?
}

pub async fn verify_password(password: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|parsed| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok()
            })
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

/// A new session token and the hash to store for it.
pub fn new_token() -> (String, String) {
    let token = random_id(32);
    let hash = hash_token(&token);
    (token, hash)
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn validate_credentials(username: &str, password: &str) -> Result<(), ApiError> {
    let username = username.trim();
    if username.is_empty() || username.len() > 64 {
        return Err(ApiError::bad_request("username must be 1 to 64 characters"));
    }
    if username.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request(
            "username contains invalid characters",
        ));
    }
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(ApiError::bad_request(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    Ok(())
}

/// A signed-in user. Use as a handler argument to require authentication.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user: User,
    pub token_hash: String,
}

/// A signed-in administrator.
#[derive(Debug, Clone)]
pub struct AdminUser(pub AuthUser);

fn bearer_token(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))?
        .trim();
    (!token.is_empty()).then_some(token)
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(parts).ok_or(ApiError::Unauthorized)?;
        let token_hash = hash_token(token);
        let user = users::user_for_session(&state.db, &token_hash)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        Ok(AuthUser { user, token_hash })
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = AuthUser::from_request_parts(parts, state).await?;
        if !auth.user.is_admin {
            return Err(ApiError::Forbidden);
        }
        Ok(AdminUser(auth))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hashes_and_verifies_passwords() {
        let hash = hash_password("correct horse".into()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse".into(), hash.clone()).await);
        assert!(!verify_password("wrong".into(), hash).await);
    }

    #[test]
    fn token_hashes_are_stable() {
        let (token, hash) = new_token();
        assert_eq!(token.len(), 64);
        assert_eq!(hash_token(&token), hash);
        assert_ne!(token, hash);
    }

    #[test]
    fn validates_credentials() {
        assert!(validate_credentials("filip", "secret123").is_ok());
        assert!(validate_credentials("", "secret123").is_err());
        assert!(validate_credentials("filip", "123").is_err());
    }
}
