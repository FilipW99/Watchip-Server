//! Server settings editable from the web client.

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::auth::AdminUser;
use crate::db::settings::{self as store, METADATA_LANGUAGE, TMDB_API_KEY};
use crate::error::{ApiError, ApiResult};
use crate::metadata::tmdb::{TmdbClient, TmdbError};
use crate::state::AppState;

#[derive(Serialize)]
pub struct Settings {
    server_name: String,
    /// Whether a TMDB key is configured (the key itself is never returned).
    tmdb_api_key_set: bool,
    /// The key comes from the config file or environment and can't be
    /// changed here.
    tmdb_api_key_from_config: bool,
    metadata_language: String,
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
    Ok(Settings {
        server_name: state.config.server.name.clone(),
        tmdb_api_key_set: from_config || stored_key.is_some(),
        tmdb_api_key_from_config: from_config,
        metadata_language: language,
    })
}

#[derive(Deserialize)]
pub struct SettingsUpdate {
    /// A new key; an empty string removes the stored key.
    tmdb_api_key: Option<String>,
    metadata_language: Option<String>,
}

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
    load(&state).await.map(Json)
}
