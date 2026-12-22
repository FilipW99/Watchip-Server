//! Updates: status, settings, checking and installing (admins only).

use axum::Json;
use axum::extract::State;
use serde::Deserialize;

use crate::auth::AdminUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::update::{self, UpdateSettings, UpdateStatus};

pub async fn status(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> ApiResult<Json<UpdateStatus>> {
    Ok(Json(update::status(&state).await?))
}

#[derive(Deserialize)]
pub struct SettingsChange {
    check: Option<bool>,
    automatic: Option<bool>,
    prereleases: Option<bool>,
}

pub async fn change_settings(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<SettingsChange>,
) -> ApiResult<Json<UpdateStatus>> {
    let old = UpdateSettings::load(&state.db).await?;
    let new = UpdateSettings {
        check: body.check.unwrap_or(old.check),
        automatic: body.automatic.unwrap_or(old.automatic),
        prereleases: body.prereleases.unwrap_or(old.prereleases),
    };
    new.save(&state.db).await?;
    if new.check && (!old.check || new.prereleases != old.prereleases) {
        update::check_if_enabled(&state).await;
    }
    Ok(Json(update::status(&state).await?))
}

/// Checks GitHub now, even when automatic checks are off.
pub async fn check(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> ApiResult<Json<UpdateStatus>> {
    if !state.updater.check_allowed() {
        return Err(ApiError::bad_request(
            "checking for updates is turned off in the configuration file",
        ));
    }
    let settings = UpdateSettings::load(&state.db).await?;
    state.updater.check(&state.http, settings.prereleases).await;
    Ok(Json(update::status(&state).await?))
}

#[derive(Deserialize)]
pub struct InstallRequest {
    /// The version shown to the admin, so a newer release published in the
    /// meantime isn't installed unseen.
    version: String,
}

/// Starts installing; progress is in the status.
pub async fn install(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<InstallRequest>,
) -> ApiResult<Json<UpdateStatus>> {
    let version = semver::Version::parse(body.version.trim_start_matches('v'))
        .map_err(|_| ApiError::bad_request("that isn't a version number"))?;
    update::start_install(&state, &version, false).map_err(ApiError::Conflict)?;
    Ok(Json(update::status(&state).await?))
}
