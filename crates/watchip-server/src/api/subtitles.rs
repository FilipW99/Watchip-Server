//! Searching for subtitles online and downloading them.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use super::playback::{SubtitleView, subtitle_views};
use super::subtitle_timing::attach_timings;
use crate::auth::AuthUser;
use crate::db::items::{self, ItemKind, MediaFile};
use crate::db::users;
use crate::error::{ApiError, ApiResult};
use crate::media::language;
use crate::media::probe::{StreamInfo, default_audio_stream};
use crate::state::AppState;
use crate::subtitles::online::{self, Candidate, OnlineError, Sources};
use crate::subtitles::{TrackSource, find_tracks};

#[derive(Deserialize)]
pub struct SearchParams {
    /// ISO 639 code; defaults to the first suggested language.
    language: Option<String>,
    file_id: Option<i64>,
}

#[derive(Serialize)]
pub struct ProviderView {
    key: &'static str,
    name: &'static str,
}

#[derive(Serialize)]
pub struct SearchResponse {
    /// The language searched, ISO 639-2/B.
    language: String,
    /// Languages to offer for searching.
    languages: Vec<String>,
    providers: Vec<ProviderView>,
    /// Best first.
    results: Vec<Candidate>,
    /// Sources that failed, with why.
    errors: Vec<String>,
}

async fn playable_file(
    state: &AppState,
    item_id: i64,
    file_id: Option<i64>,
) -> ApiResult<MediaFile> {
    let item = items::get(&state.db, item_id).await?;
    if !matches!(item.kind, ItemKind::Movie | ItemKind::Episode) {
        return Err(ApiError::bad_request(
            "only movies and episodes have subtitles",
        ));
    }
    let files = items::files_for_item(&state.db, item_id).await?;
    match file_id {
        Some(id) => files.into_iter().find(|f| f.id == id),
        None => files.into_iter().next(),
    }
    .ok_or(ApiError::NotFound)
}

fn online_error(err: OnlineError) -> ApiError {
    match err {
        OnlineError::Other(err) => {
            tracing::warn!("online subtitles: {err:#}");
            ApiError::Unavailable("the subtitle site couldn't be reached; try again later".into())
        }
        other => ApiError::Unavailable(other.to_string()),
    }
}

async fn sources(state: &AppState) -> ApiResult<Sources> {
    let sources = Sources::load(state).await?;
    if !sources.any() {
        return Err(ApiError::Unavailable(
            "no subtitle sites are set up; an admin can add them under Settings".into(),
        ));
    }
    Ok(sources)
}

pub async fn search(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(item_id): Path<i64>,
    Query(params): Query<SearchParams>,
) -> ApiResult<Json<SearchResponse>> {
    let file = playable_file(&state, item_id, params.file_id).await?;
    let sources = sources(&state).await?;
    let streams: Vec<StreamInfo> = file
        .streams
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let audio_language = default_audio_stream(&streams)
        .and_then(|a| a.language.as_deref())
        .and_then(language::normalize);
    let preferred = users::subtitle_language(&state.db, auth.user.id).await?;
    let languages =
        online::suggested_languages(&state, preferred.as_deref(), audio_language.as_deref())
            .await?;
    let language = match params.language.as_deref() {
        Some(code) => {
            language::normalize(code).ok_or_else(|| ApiError::bad_request("unknown language"))?
        }
        None => languages.first().cloned().unwrap_or_else(|| "eng".into()),
    };

    let query = online::query_for(&state, &file, &language).await?;
    let (results, errors) = sources.search(&state, &query).await;
    Ok(Json(SearchResponse {
        language,
        languages,
        providers: sources
            .providers()
            .into_iter()
            .map(|p| ProviderView {
                key: p.key(),
                name: p.name(),
            })
            .collect(),
        results,
        errors,
    }))
}

#[derive(Deserialize)]
pub struct DownloadRequest {
    candidate: Candidate,
    file_id: Option<i64>,
    /// A playback session to add the new track to.
    session_id: Option<String>,
}

#[derive(Serialize)]
pub struct DownloadResponse {
    /// The new track in the session's list.
    track_id: Option<String>,
    /// The session's tracks, including the new one.
    subtitles: Option<Vec<SubtitleView>>,
}

pub async fn download(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(item_id): Path<i64>,
    Json(body): Json<DownloadRequest>,
) -> ApiResult<Json<DownloadResponse>> {
    let file = playable_file(&state, item_id, body.file_id).await?;
    let mut candidate = body.candidate;
    candidate.language = language::normalize(&candidate.language)
        .ok_or_else(|| ApiError::bad_request("unknown language"))?;
    let sources = sources(&state).await?;
    let query = online::query_for(&state, &file, &candidate.language).await?;
    let (data, extension) = sources
        .fetch(&state, &candidate, &query)
        .await
        .map_err(online_error)?;
    let saved = online::save(&state, &file, &candidate, &data, &extension, false).await?;

    let session = body
        .session_id
        .as_deref()
        .and_then(|id| state.playback.get(id))
        .filter(|s| s.user_id == auth.user.id && s.file_id == file.id);
    let Some(session) = session else {
        return Ok(Json(DownloadResponse {
            track_id: None,
            subtitles: None,
        }));
    };
    let streams: Vec<StreamInfo> = file
        .streams
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let video = session.file_path.clone();
    let root = state.paths.downloaded_subtitles.clone();
    let tracks = tokio::task::spawn_blocking(move || find_tracks(&video, &streams, &root))
        .await
        .map_err(|err| anyhow::anyhow!("finding subtitles: {err}"))?;
    let track_id = tracks
        .iter()
        .find(|t| matches!(&t.source, TrackSource::External { path, .. } if *path == saved))
        .map(|t| t.id.clone());
    session.set_subtitles(tracks);
    let mut subtitles = subtitle_views(&session);
    attach_timings(&state, file.id, &session.file_path, &mut subtitles).await?;
    Ok(Json(DownloadResponse {
        track_id,
        subtitles: Some(subtitles),
    }))
}
