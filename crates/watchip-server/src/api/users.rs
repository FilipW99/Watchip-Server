//! Managing user accounts.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;

use crate::auth::{AdminUser, AuthUser, hash_password, validate_credentials, verify_password};
use crate::db::users::{self, User};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub async fn list(State(state): State<AppState>, _admin: AdminUser) -> ApiResult<Json<Vec<User>>> {
    Ok(Json(users::list(&state.db).await?))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
    password: String,
    #[serde(default)]
    is_admin: bool,
}

pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<NewUser>,
) -> ApiResult<Json<User>> {
    validate_credentials(&body.username, &body.password)?;
    if users::find_with_hash(&state.db, body.username.trim())
        .await?
        .is_some()
    {
        return Err(ApiError::Conflict("that username is taken".into()));
    }
    let hash = hash_password(body.password).await?;
    let user = users::create(&state.db, body.username.trim(), &hash, body.is_admin).await?;
    Ok(Json(user))
}

pub async fn delete(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    if id == admin.user.id {
        return Err(ApiError::bad_request("you can't delete your own account"));
    }
    let target = users::get(&state.db, id).await?;
    if target.is_admin && users::admin_count(&state.db).await? <= 1 {
        return Err(ApiError::bad_request("the last admin can't be deleted"));
    }
    users::delete(&state.db, id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    password: String,
    /// Required when changing your own password.
    current_password: Option<String>,
}

/// Admins can set anyone's password; users can change their own.
pub async fn set_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<PasswordChange>,
) -> ApiResult<Json<serde_json::Value>> {
    let target = users::get(&state.db, id).await?;
    validate_credentials(&target.username, &body.password)?;
    if id == auth.user.id {
        let current = users::find_with_hash(&state.db, &target.username)
            .await?
            .ok_or(ApiError::NotFound)?;
        let given = body.current_password.unwrap_or_default();
        if !verify_password(given, current.password_hash).await {
            return Err(ApiError::bad_request("current password is wrong"));
        }
    } else if !auth.user.is_admin {
        return Err(ApiError::Forbidden);
    }
    let hash = hash_password(body.password).await?;
    users::set_password(&state.db, id, &hash).await?;
    if id != auth.user.id {
        users::delete_sessions_for_user(&state.db, id).await?;
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}
