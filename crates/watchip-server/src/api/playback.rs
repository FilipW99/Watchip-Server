//! Starting playback and serving direct streams and HLS.

use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use super::items::{FileView, file_view};
use crate::auth::AuthUser;
use crate::db::items::{self, ItemKind};
use crate::db::{users, watch};
use crate::error::{ApiError, ApiResult};
use crate::media::language;
use crate::media::probe::{StreamInfo, default_audio_stream};
use crate::playback::decision::{self, ClientCapabilities, PlayMethod};
use crate::playback::hls::{self, BurnIn, CudaFilters, TranscodePlan, Transcoder};
use crate::playback::{NewSession, PlaySession};
use crate::state::AppState;
use crate::subtitles::online::Sources;
use crate::subtitles::webvtt::ConvertJob;
use crate::subtitles::{self, SubtitleFormat, SubtitleTrack, TrackSource};

#[derive(Deserialize, Default)]
pub struct PlayRequest {
    /// Which version to play when an item has several files.
    file_id: Option<i64>,
    /// ffprobe stream index of the audio track to play.
    audio_stream: Option<i64>,
    /// Id of the subtitle track to show, or "none". When left out, the
    /// user's subtitle language decides.
    subtitle: Option<String>,
    #[serde(default)]
    capabilities: ClientCapabilities,
    /// Always transcode, e.g. when direct play failed on the client.
    #[serde(default)]
    force_transcode: bool,
}

#[derive(Serialize)]
pub struct PlayResponse {
    session_id: String,
    method: PlayMethod,
    /// Path (relative to the server) of the stream or HLS playlist.
    url: String,
    duration_secs: Option<f64>,
    /// Where the user left off, if anywhere.
    resume_secs: Option<f64>,
    /// Why direct play wasn't possible.
    reasons: Vec<String>,
    file: FileView,
    audio_streams: Vec<StreamInfo>,
    selected_audio: Option<i64>,
    subtitles: Vec<SubtitleView>,
    /// Id of the subtitle track to show, if any.
    subtitle: Option<String>,
    /// Whether subtitles can be searched for online.
    online_subtitles: bool,
}

#[derive(Serialize)]
pub struct SubtitleView {
    #[serde(flatten)]
    pub track: SubtitleTrack,
    /// WebVTT for text tracks; image tracks are burned into the video.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A session's subtitle tracks with their WebVTT URLs.
pub fn subtitle_views(session: &PlaySession) -> Vec<SubtitleView> {
    session
        .subtitles()
        .into_iter()
        .map(|track| SubtitleView {
            url: (track.format == SubtitleFormat::Text)
                .then(|| format!("/api/play/{}/subtitles/{}.vtt", session.id, track.id)),
            track,
        })
        .collect()
}

pub async fn start(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(item_id): Path<i64>,
    body: Option<Json<PlayRequest>>,
) -> ApiResult<Json<PlayResponse>> {
    let request = body.map(|Json(b)| b).unwrap_or_default();
    let item = items::get(&state.db, item_id).await?;
    if !matches!(item.kind, ItemKind::Movie | ItemKind::Episode) {
        return Err(ApiError::bad_request(
            "only movies and episodes can be played",
        ));
    }
    let files = items::files_for_item(&state.db, item_id).await?;
    let file = match request.file_id {
        Some(id) => files
            .into_iter()
            .find(|f| f.id == id)
            .ok_or(ApiError::NotFound)?,
        None => files.into_iter().next().ok_or(ApiError::NotFound)?,
    };

    let streams: Vec<StreamInfo> = file
        .streams
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let default_audio = default_audio_stream(&streams);
    let selected_audio = match request.audio_stream {
        Some(index) => Some(
            streams
                .iter()
                .find(|s| s.index == index && s.kind == "audio")
                .ok_or_else(|| ApiError::bad_request("no such audio stream"))?,
        ),
        None => default_audio,
    };

    // Subtitles need ffmpeg: text tracks are converted, image tracks burned in.
    let tracks = match &state.ffmpeg {
        Some(_) => {
            let path = std::path::PathBuf::from(&file.path);
            let streams = streams.clone();
            let root = state.paths.downloaded_subtitles.clone();
            tokio::task::spawn_blocking(move || subtitles::find_tracks(&path, &streams, &root))
                .await
                .map_err(|err| anyhow::anyhow!("finding subtitles: {err}"))?
        }
        None => Vec::new(),
    };
    let subtitle = match request.subtitle.as_deref() {
        Some("none" | "") => None,
        // A track that has gone away (a deleted file) just means none.
        Some(id) => tracks.iter().find(|t| t.id == id),
        None => {
            let preferred = users::subtitle_language(&state.db, auth.user.id).await?;
            let audio_language = selected_audio
                .and_then(|a| a.language.as_deref())
                .and_then(language::normalize);
            subtitles::auto_select(&tracks, preferred.as_deref(), audio_language.as_deref())
                // Burning in needs a transcode, which needs the duration;
                // don't let a preference make the file unplayable.
                .filter(|t| t.format == SubtitleFormat::Text || file.duration_secs.is_some())
        }
    };

    let mut decision = decision::decide(
        &file,
        &request.capabilities,
        selected_audio,
        default_audio,
        subtitle,
    );
    if request.force_transcode && decision.method == PlayMethod::Direct {
        decision.method = PlayMethod::Hls;
        decision
            .reasons
            .push("the client asked for a transcode".into());
    }

    let hls_setup = if decision.method == PlayMethod::Hls {
        let Some(ffmpeg) = &state.ffmpeg else {
            return Err(ApiError::Unavailable(format!(
                "this file needs transcoding ({}), but ffmpeg isn't installed on the server",
                decision.reasons.join("; ")
            )));
        };
        let Some(duration) = file.duration_secs else {
            return Err(ApiError::Unavailable(
                "this file needs transcoding, but its duration is unknown".into(),
            ));
        };
        let video = streams.iter().find(|s| s.kind == "video");
        let hdr = video
            .and_then(|v| v.color_transfer.as_deref())
            .is_some_and(|t| t == "smpte2084" || t == "arib-std-b67");
        // Decode on the card when it's known to handle the format; HDR
        // conversion happens there too with tonemap_cuda.
        let cuda = ffmpeg
            .cuda
            .as_ref()
            .filter(|cuda| video.is_some_and(|v| cuda.decodes(v)))
            .map(|cuda| CudaFilters {
                tonemap: hdr && cuda.tonemap,
            });
        let config = &state.config.transcode;
        let max_width = request
            .capabilities
            .max_width
            .map_or(config.max_width as i64, |w| w.min(config.max_width as i64))
            .max(320);
        let plan = TranscodePlan {
            encoder: ffmpeg.video_encoder.clone(),
            x264_preset: config.x264_preset.clone(),
            x264_crf: config.x264_crf,
            segment_secs: config.segment_seconds.clamp(2, 10),
            video_stream: video.map(|v| v.index),
            audio_stream: selected_audio.map(|a| a.index),
            source_width: file.width,
            source_height: file.height,
            max_width,
            max_video_bitrate_kbps: config.max_video_bitrate_kbps,
            audio_bitrate_kbps: config.audio_bitrate_kbps,
            tonemap: hdr && ffmpeg.supports_tonemapping(),
            cuda,
            burn_in: subtitle
                .filter(|s| s.format == SubtitleFormat::Image)
                .map(|s| match &s.source {
                    TrackSource::Embedded(index) => BurnIn::Stream(*index),
                    TrackSource::External(path) => BurnIn::File(path.clone()),
                }),
        };
        let transcoder = Transcoder {
            ffmpeg: ffmpeg.ffmpeg.clone(),
            cuda: ffmpeg.cuda.clone(),
        };
        Some((plan, duration, transcoder))
    } else {
        None
    };

    let subtitle = subtitle.map(|s| s.id.clone());
    let session = state.playback.create(NewSession {
        user_id: auth.user.id,
        item_id,
        file_id: file.id,
        file_path: file.path.clone().into(),
        hls: hls_setup,
        subtitles: tracks,
    });
    let url = match session.method {
        PlayMethod::Direct => format!("/api/play/{}/stream", session.id),
        PlayMethod::Hls => format!("/api/play/{}/hls/master.m3u8", session.id),
    };
    let online_subtitles = Sources::load(&state).await?.any();
    let resume_secs = watch::for_items(&state.db, auth.user.id, &[item_id])
        .await?
        .get(&item_id)
        .filter(|w| !w.watched && w.position_secs > 0.0)
        .map(|w| w.position_secs);

    Ok(Json(PlayResponse {
        session_id: session.id.clone(),
        method: session.method,
        url,
        duration_secs: file.duration_secs,
        resume_secs,
        reasons: decision.reasons,
        audio_streams: streams
            .iter()
            .filter(|s| s.kind == "audio")
            .cloned()
            .collect(),
        selected_audio: selected_audio.map(|a| a.index),
        subtitles: subtitle_views(&session),
        subtitle,
        online_subtitles,
        file: file_view(file, auth.user.is_admin),
    }))
}

fn session(state: &AppState, id: &str) -> ApiResult<Arc<PlaySession>> {
    state.playback.get(id).ok_or(ApiError::NotFound)
}

pub async fn stop(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    // The session id is the capability; no further auth is needed to stop it.
    let stopped = state.playback.stop(&id).await;
    Ok(Json(serde_json::json!({ "ok": stopped })))
}

/// The original file, with HTTP range support for seeking.
pub async fn stream(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Request,
) -> ApiResult<Response> {
    let session = session(&state, &id)?;
    let response = ServeFile::new(&session.file_path)
        .oneshot(request)
        .await
        .map_err(|err| anyhow::anyhow!("serving file: {err}"))?;
    Ok(response.map(Body::new))
}

fn playlist_response(body: String) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/vnd.apple.mpegurl"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        body,
    )
        .into_response()
}

pub async fn master_playlist(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let session = session(&state, &id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    Ok(playlist_response(hls::master_playlist(&hls.plan)))
}

pub async fn media_playlist(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let session = session(&state, &id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    hls.touch();
    Ok(playlist_response(hls::media_playlist(
        hls.duration,
        hls.plan.segment_secs,
    )))
}

pub async fn segment(
    State(state): State<AppState>,
    Path((id, segment)): Path<(String, String)>,
) -> ApiResult<Response> {
    let index: u32 = segment
        .strip_suffix(".ts")
        .and_then(|n| n.parse().ok())
        .ok_or(ApiError::NotFound)?;
    let session = session(&state, &id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    let path = hls.segment(index).await?;
    let bytes = tokio::fs::read(&path).await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("video/mp2t")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        bytes,
    )
        .into_response())
}

/// A text subtitle track as WebVTT, converted (and cached) on first use.
pub async fn subtitle(
    State(state): State<AppState>,
    Path((id, track)): Path<(String, String)>,
) -> ApiResult<Response> {
    let track_id = track.strip_suffix(".vtt").ok_or(ApiError::NotFound)?;
    let session = session(&state, &id)?;
    let tracks = session.subtitles();
    let track = tracks
        .iter()
        .find(|t| t.id == track_id && t.format == SubtitleFormat::Text)
        .ok_or(ApiError::NotFound)?;
    let Some(ffmpeg) = &state.ffmpeg else {
        return Err(ApiError::Unavailable(
            "subtitles need ffmpeg, which isn't installed on the server".into(),
        ));
    };
    let siblings = tracks
        .iter()
        .filter(|t| t.format == SubtitleFormat::Text)
        .filter_map(|t| match t.source {
            TrackSource::Embedded(index) => Some(index),
            TrackSource::External(_) => None,
        })
        .collect();
    let path = state
        .subtitles
        .webvtt(ConvertJob {
            ffmpeg: ffmpeg.ffmpeg.clone(),
            video: session.file_path.clone(),
            track: track.clone(),
            siblings,
        })
        .await
        .map_err(|err| {
            tracing::warn!("subtitle track {track_id}: {err:#}");
            ApiError::Unavailable("these subtitles couldn't be converted".into())
        })?;
    session.touch();
    let body = tokio::fs::read(&path).await?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/vtt; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            ),
        ],
        body,
    )
        .into_response())
}
