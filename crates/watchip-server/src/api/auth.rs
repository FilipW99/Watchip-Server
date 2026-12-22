//! First-run setup, sign-in and sign-out.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::auth::{AuthUser, hash_password, new_token, validate_credentials, verify_password};
use crate::db::users::{self, User};
use crate::error::{ApiError, ApiResult};
use crate::media::language;
use crate::sign_in_codes::{self, Approval, Poll};
use crate::state::AppState;
use crate::subtitles::UNKNOWN_LANGUAGE;

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
    device_name: Option<String>,
}

#[derive(Serialize)]
pub struct LoginResponse {
    token: String,
    user: User,
}

/// Creates the first (admin) account. Only allowed while no users exist.
pub async fn setup(
    State(state): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<Json<LoginResponse>> {
    validate_credentials(&body.username, &body.password)?;
    if users::count(&state.db).await? > 0 {
        return Err(ApiError::Conflict(
            "setup has already been completed".into(),
        ));
    }
    let hash = hash_password(body.password).await?;
    let user = users::create(&state.db, body.username.trim(), &hash, true).await?;
    tracing::info!("created admin account {:?}", user.username);
    let token = start_session(&state, user.id, body.device_name.as_deref()).await?;
    Ok(Json(LoginResponse { token, user }))
}

pub async fn login(
    State(state): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<Json<LoginResponse>> {
    let found = users::find_with_hash(&state.db, body.username.trim()).await?;
    let verified = match found {
        Some(row) => verify_password(body.password, row.password_hash)
            .await
            .then_some(row.id),
        None => None,
    };
    let Some(user_id) = verified else {
        // Slow down password guessing.
        tokio::time::sleep(Duration::from_millis(750)).await;
        return Err(ApiError::BadRequest("wrong username or password".into()));
    };
    let user = users::get(&state.db, user_id).await?;
    let token = start_session(&state, user.id, body.device_name.as_deref()).await?;
    Ok(Json(LoginResponse { token, user }))
}

async fn start_session(state: &AppState, user_id: i64, device: Option<&str>) -> ApiResult<String> {
    let (token, hash) = new_token();
    let device = device_name(device);
    users::create_session(&state.db, &hash, user_id, device.as_deref()).await?;
    Ok(token)
}

/// Device names are shown in lists; keep them short.
fn device_name(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().filter(|c| !c.is_control()).take(100).collect())
}

#[derive(Deserialize)]
pub struct CodeRequest {
    device_name: Option<String>,
}

#[derive(Serialize)]
pub struct CodeResponse {
    /// Shown on the device, entered on the `/link` page.
    code: String,
    /// The device polls with this; never shown.
    secret: String,
    /// Seconds the code can be entered.
    expires_in: u64,
    /// Seconds between polls.
    interval: u64,
}

/// Public: a device asks for a code to sign in with (see `sign_in_codes`).
pub async fn create_code(
    State(state): State<AppState>,
    Json(body): Json<CodeRequest>,
) -> ApiResult<Json<CodeResponse>> {
    if users::count(&state.db).await? == 0 {
        return Err(ApiError::Conflict(
            "the server has no accounts yet; set it up in a browser first".into(),
        ));
    }
    let device = device_name(body.device_name.as_deref()).unwrap_or_else(|| "A device".into());
    let new = state.sign_in_codes.create(&device).ok_or_else(|| {
        ApiError::Unavailable(
            "too many sign-in codes are waiting; try again in a few minutes".into(),
        )
    })?;
    Ok(Json(CodeResponse {
        code: new.code,
        secret: new.secret,
        expires_in: sign_in_codes::LIFETIME.as_secs(),
        interval: sign_in_codes::POLL_INTERVAL_SECS,
    }))
}

#[derive(Deserialize)]
pub struct PollRequest {
    secret: String,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum PollResponse {
    Pending,
    Approved { token: String, user: User },
    Expired,
}

/// Public: the device asks whether its code was entered; once it has been,
/// the answer carries a token (only that once).
pub async fn poll_code(
    State(state): State<AppState>,
    Json(body): Json<PollRequest>,
) -> ApiResult<Json<PollResponse>> {
    Ok(Json(match state.sign_in_codes.poll(&body.secret) {
        Poll::Waiting => PollResponse::Pending,
        Poll::Expired => PollResponse::Expired,
        Poll::Approved {
            user_id,
            device_name,
        } => {
            let user = users::get(&state.db, user_id).await?;
            let token = start_session(&state, user.id, Some(&device_name)).await?;
            tracing::info!(
                "signed in {device_name:?} as {:?} with a code",
                user.username
            );
            PollResponse::Approved { token, user }
        }
    }))
}

#[derive(Deserialize)]
pub struct ApproveRequest {
    code: String,
}

#[derive(Serialize)]
pub struct ApproveResponse {
    /// The device that showed the code, now signed in as the caller.
    device_name: String,
}

/// Signs the device showing `code` in as the caller.
pub async fn approve_code(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<ApproveRequest>,
) -> ApiResult<Json<ApproveResponse>> {
    let code = sign_in_codes::normalize(&body.code);
    if code.len() != sign_in_codes::CODE_LENGTH {
        return Err(ApiError::bad_request(format!(
            "a sign-in code has {} letters and digits",
            sign_in_codes::CODE_LENGTH
        )));
    }
    match state.sign_in_codes.approve(&code, auth.user.id) {
        Approval::Approved { device_name } => Ok(Json(ApproveResponse { device_name })),
        Approval::NotFound => Err(ApiError::BadRequest(
            "that code isn't waiting to be entered; check it, or get a new one on the device"
                .into(),
        )),
        Approval::TakenByOther => Err(ApiError::Conflict(
            "someone else already entered that code".into(),
        )),
    }
}

pub async fn logout(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Json<serde_json::Value>> {
    users::delete_session(&state.db, &auth.token_hash).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn me(auth: AuthUser) -> Json<User> {
    Json(auth.user)
}

/// Per-user playback preferences.
#[derive(Serialize)]
pub struct Preferences {
    /// Subtitles to show when starting a video: an ISO 639 language code,
    /// "und" for subtitles without a language, or null for none (forced
    /// subtitles are still shown).
    subtitle_language: Option<String>,
    /// Start the next episode by itself when one ends.
    autoplay_next: bool,
}

/// Changes to the preferences. Fields that are left out stay as they are.
#[derive(Deserialize)]
pub struct PreferencesUpdate {
    /// A language code, or null to turn subtitles off.
    #[serde(default, deserialize_with = "present")]
    subtitle_language: Option<Option<String>>,
    autoplay_next: Option<bool>,
}

/// Tells a field that was left out (`None`) from one set to null
/// (`Some(None)`).
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

async fn load_preferences(state: &AppState, user_id: i64) -> ApiResult<Preferences> {
    Ok(Preferences {
        subtitle_language: users::subtitle_language(&state.db, user_id).await?,
        autoplay_next: users::autoplay_next(&state.db, user_id).await?,
    })
}

pub async fn preferences(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Json<Preferences>> {
    Ok(Json(load_preferences(&state, auth.user.id).await?))
}

pub async fn set_preferences(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(body): Json<PreferencesUpdate>,
) -> ApiResult<Json<Preferences>> {
    if let Some(requested) = body.subtitle_language {
        let subtitle_language = match requested.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(UNKNOWN_LANGUAGE) => Some(UNKNOWN_LANGUAGE.to_string()),
            Some(code) => Some(
                language::normalize(code)
                    .ok_or_else(|| ApiError::bad_request("unknown subtitle language"))?,
            ),
        };
        users::set_subtitle_language(&state.db, auth.user.id, subtitle_language.as_deref()).await?;
    }
    if let Some(on) = body.autoplay_next {
        users::set_autoplay_next(&state.db, auth.user.id, on).await?;
    }
    Ok(Json(load_preferences(&state, auth.user.id).await?))
}
