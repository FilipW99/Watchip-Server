//! Server settings editable from the web client.

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::auth::AdminUser;
use crate::cast::{self, ManualDevice};
use crate::db::settings::{
    self as store, AUTO_SUBTITLE_LANGUAGES, CAST_DEVICES, METADATA_LANGUAGE,
    OPENSUBTITLES_PASSWORD, OPENSUBTITLES_USERNAME, SUBDL_API_KEY, TMDB_API_KEY,
};
use crate::error::{ApiError, ApiResult};
use crate::media::language;
use crate::metadata::tmdb::{TmdbClient, TmdbError};
use crate::state::AppState;
use crate::subtitles::online::{OnlineError, Sources, auto};

#[derive(Serialize)]
pub struct Settings {
    server_name: String,
    /// Whether a TMDB key is configured (the key itself is never returned).
    tmdb_api_key_set: bool,
    /// The key comes from the config file or environment and can't be
    /// changed here.
    tmdb_api_key_from_config: bool,
    metadata_language: String,
    subtitles: SubtitleSettings,
    cast: CastSettings,
}

#[derive(Serialize)]
pub struct CastSettings {
    /// False when the configuration file turns casting off.
    enabled: bool,
    /// `[cast] server_url` from the configuration file, if set.
    server_url: Option<String>,
    /// Chromecasts added by address.
    devices: Vec<ManualDevice>,
}

#[derive(Serialize)]
pub struct SubtitleSettings {
    /// Whether this build (or the config) has an OpenSubtitles API key.
    opensubtitles_available: bool,
    /// The signed-in OpenSubtitles account (the password is never returned).
    opensubtitles_username: Option<String>,
    /// e.g. "Signed in, 20 downloads a day", or why signing in failed.
    opensubtitles_status: Option<String>,
    /// Whether a SubDL key was entered under Settings.
    subdl_api_key_set: bool,
    /// Whether this build (or the config) has a SubDL key of its own.
    subdl_builtin: bool,
    /// Languages downloaded automatically, ISO 639-2/B.
    auto_languages: Vec<String>,
}

pub async fn get(State(state): State<AppState>, _admin: AdminUser) -> ApiResult<Json<Settings>> {
    load(&state).await.map(Json)
}

async fn load(state: &AppState) -> ApiResult<Settings> {
    let from_config = state
        .config
        .metadata
        .tmdb_api_key
        .as_deref()
        .is_some_and(|k| !k.trim().is_empty());
    let stored_key = store::get(&state.db, TMDB_API_KEY).await?;
    let language = store::get(&state.db, METADATA_LANGUAGE)
        .await?
        .unwrap_or_else(|| state.config.metadata.language.clone());
    let username = store::get(&state.db, OPENSUBTITLES_USERNAME).await?;
    let opensubtitles_status = match &username {
        Some(name) => state.online.opensubtitles_login.lock().await.status(name),
        None => None,
    };
    Ok(Settings {
        server_name: state.config.server.name.clone(),
        tmdb_api_key_set: from_config || stored_key.is_some(),
        tmdb_api_key_from_config: from_config,
        metadata_language: language,
        subtitles: SubtitleSettings {
            opensubtitles_available: state.config.subtitles.opensubtitles_key().is_some(),
            opensubtitles_username: username,
            opensubtitles_status,
            subdl_api_key_set: store::get(&state.db, SUBDL_API_KEY).await?.is_some(),
            subdl_builtin: state.config.subtitles.subdl_key().is_some(),
            auto_languages: auto::languages(state).await?,
        },
        cast: CastSettings {
            enabled: state.config.cast.enabled,
            server_url: state.config.cast.server_url.clone(),
            devices: super::cast::manual_devices(state).await?,
        },
    })
}

#[derive(Deserialize)]
pub struct SettingsUpdate {
    /// A new key; an empty string removes the stored key.
    tmdb_api_key: Option<String>,
    metadata_language: Option<String>,
    /// With `opensubtitles_password`; an empty username signs out.
    opensubtitles_username: Option<String>,
    opensubtitles_password: Option<String>,
    /// An empty string removes the key.
    subdl_api_key: Option<String>,
    /// ISO 639 codes; an empty list turns automatic downloads off.
    auto_subtitle_languages: Option<Vec<String>>,
    /// Replaces the Chromecasts added by address.
    cast_devices: Option<Vec<ManualDevice>>,
}

/// Most Chromecasts added by address.
const MAX_CAST_DEVICES: usize = 32;

pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<SettingsUpdate>,
) -> ApiResult<Json<Settings>> {
    if let Some(language) = &body.metadata_language {
        let language = language.trim();
        let valid = language.len() <= 10
            && !language.is_empty()
            && language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(ApiError::bad_request("language should look like en-US"));
        }
        store::set(&state.db, METADATA_LANGUAGE, Some(language)).await?;
    }

    if let Some(key) = &body.tmdb_api_key {
        let key = key.trim();
        if key.is_empty() {
            store::set(&state.db, TMDB_API_KEY, None).await?;
        } else {
            let client = TmdbClient::new(
                state.http.clone(),
                &state.config.metadata.tmdb_api_url,
                key,
                &state.config.metadata.language,
            );
            match client.verify().await {
                Ok(()) => {}
                Err(TmdbError::InvalidKey) => {
                    return Err(ApiError::bad_request("TMDB rejected that API key"));
                }
                Err(TmdbError::Other(err)) => {
                    // Keep the key; TMDB may just be unreachable right now.
                    tracing::warn!("couldn't verify TMDB key: {err:#}");
                }
            }
            store::set(&state.db, TMDB_API_KEY, Some(key)).await?;
        }
    }

    if let Some(username) = &body.opensubtitles_username {
        let username = username.trim();
        if username.is_empty() {
            store::set(&state.db, OPENSUBTITLES_USERNAME, None).await?;
            store::set(&state.db, OPENSUBTITLES_PASSWORD, None).await?;
        } else {
            let password = body
                .opensubtitles_password
                .as_deref()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| ApiError::bad_request("enter the OpenSubtitles password"))?;
            match Sources::verify_opensubtitles(&state, username, password).await {
                Ok(_) => {}
                Err(OnlineError::Account(message)) => return Err(ApiError::BadRequest(message)),
                Err(err) => {
                    return Err(ApiError::Unavailable(format!(
                        "couldn't check the account with OpenSubtitles: {err}"
                    )));
                }
            }
            // Kept so the server can sign in again each day; it lives in
            // the database in Watchip's data folder.
            store::set(&state.db, OPENSUBTITLES_USERNAME, Some(username)).await?;
            store::set(&state.db, OPENSUBTITLES_PASSWORD, Some(password)).await?;
        }
    }

    if let Some(key) = &body.subdl_api_key {
        let key = key.trim();
        store::set(
            &state.db,
            SUBDL_API_KEY,
            Some(key).filter(|k| !k.is_empty()),
        )
        .await?;
    }

    if let Some(codes) = &body.auto_subtitle_languages {
        let mut normalized: Vec<String> = Vec::new();
        for code in codes {
            let code = language::normalize(code)
                .ok_or_else(|| ApiError::bad_request(format!("unknown language {code:?}")))?;
            if !normalized.contains(&code) {
                normalized.push(code);
            }
        }
        let value = normalized.join(",");
        store::set(
            &state.db,
            AUTO_SUBTITLE_LANGUAGES,
            Some(value.as_str()).filter(|v| !v.is_empty()),
        )
        .await?;
    }

    if let Some(devices) = &body.cast_devices {
        if devices.len() > MAX_CAST_DEVICES {
            return Err(ApiError::bad_request(format!(
                "at most {MAX_CAST_DEVICES} Chromecasts can be added"
            )));
        }
        let mut checked: Vec<ManualDevice> = Vec::new();
        for device in devices {
            let address = cast::parse_address(&device.address).map_err(ApiError::BadRequest)?;
            let name = device
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| n.chars().take(64).collect::<String>());
            let added = checked
                .iter()
                .any(|d| cast::parse_address(&d.address).as_deref() == Ok(address.as_str()));
            if !added {
                checked.push(ManualDevice {
                    address: device.address.trim().to_string(),
                    name,
                });
            }
        }
        let json = serde_json::to_string(&checked).map_err(anyhow::Error::from)?;
        store::set(
            &state.db,
            CAST_DEVICES,
            (!checked.is_empty()).then_some(json.as_str()),
        )
        .await?;
    }

    let changed_subtitles = body.opensubtitles_username.is_some()
        || body.subdl_api_key.is_some()
        || body.auto_subtitle_languages.is_some();
    if changed_subtitles {
        // Look for missing subtitles with the new settings.
        auto::start(&state, None);
    }
    load(&state).await.map(Json)
}
