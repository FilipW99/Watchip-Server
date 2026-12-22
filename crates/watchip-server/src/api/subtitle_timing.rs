//! Subtitle timing: syncing a track to the speech in the video, and timing
//! set by hand in the player. Kept per file and track for everyone.

use std::path::Path;
use std::time::SystemTime;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use serde::{Deserialize, Serialize};

use super::playback::SubtitleView;
use crate::auth::AuthUser;
use crate::db::items::{self, MediaFile};
use crate::db::subtitle_timing::{self, TrackTiming};
use crate::error::{ApiError, ApiResult};
use crate::media::probe::{StreamInfo, default_audio_stream};
use crate::media::speech::AudioTrack;
use crate::playback::PlaySession;
use crate::state::AppState;
use crate::subtitles::convert::{ConvertJob, Prepared, TextFormat};
use crate::subtitles::sync::{self, Outcome, Timing};
use crate::subtitles::{SubtitleFormat, SubtitleTrack, TrackSource};

/// Largest offset that can be set by hand, in seconds.
const MAX_OFFSET_SECS: f64 = 3600.0;

/// How a track's cues are moved: a cue written for time `t` is shown at
/// `speed * t + offset` seconds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimingView {
    pub offset: f64,
    pub speed: f64,
    /// Set in the player rather than found by syncing.
    pub manual: bool,
    /// What syncing to the speech found, once it has run: "synced",
    /// "in_sync" or "unsure".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
}

impl TimingView {
    /// Whether the cues are shown anywhere else than the file says.
    pub fn moves(&self) -> bool {
        self.offset.abs() >= 0.0005 || (self.speed - 1.0).abs() > 1e-9
    }
}

impl From<&TrackTiming> for TimingView {
    fn from(timing: &TrackTiming) -> Self {
        Self {
            offset: timing.offset_ms as f64 / 1000.0,
            speed: timing.speed,
            manual: timing.manual,
            sync: timing.sync_result.clone(),
        }
    }
}

/// Identifies the version of a track's subtitles: the size and modification
/// time of its file, or of the video for an embedded track.
async fn track_version(track: &SubtitleTrack, video: &Path) -> Option<String> {
    let path = match &track.source {
        TrackSource::External { path, .. } => path.as_path(),
        TrackSource::Embedded(_) => video,
    };
    let metadata = tokio::fs::metadata(path).await.ok()?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(format!("{}-{mtime}", metadata.len()))
}

/// The stored timing of a track, if it is for the track's current version.
async fn stored(
    state: &AppState,
    file_id: i64,
    track: &SubtitleTrack,
    version: Option<&str>,
) -> ApiResult<Option<TrackTiming>> {
    let row = subtitle_timing::get(&state.db, file_id, &track.id).await?;
    Ok(row.filter(|row| Some(row.version.as_str()) == version))
}

/// A track's stored timing when it moves the cues, for players the server
/// moves them for.
pub async fn moving(
    state: &AppState,
    file_id: i64,
    track: &SubtitleTrack,
    video: &Path,
) -> ApiResult<Option<TimingView>> {
    let version = track_version(track, video).await;
    Ok(stored(state, file_id, track, version.as_deref())
        .await?
        .map(|row| TimingView::from(&row))
        .filter(TimingView::moves))
}

/// Adds the stored timing to the tracks that have one.
pub async fn attach_timings(
    state: &AppState,
    file_id: i64,
    video: &Path,
    views: &mut [SubtitleView],
) -> ApiResult<()> {
    let rows = subtitle_timing::for_file(&state.db, file_id).await?;
    if rows.is_empty() {
        return Ok(());
    }
    for view in views.iter_mut() {
        let Some(row) = rows.iter().find(|row| row.track_id == view.track.id) else {
            continue;
        };
        if track_version(&view.track, video).await.as_deref() == Some(row.version.as_str()) {
            view.timing = Some(TimingView::from(row));
        }
    }
    Ok(())
}

/// The user's playback session of the item and one of its text tracks.
fn session_track(
    state: &AppState,
    auth: &AuthUser,
    item_id: i64,
    session_id: &str,
    track_id: &str,
) -> ApiResult<(std::sync::Arc<PlaySession>, SubtitleTrack)> {
    let session = state
        .playback
        .get(session_id)
        .filter(|s| s.user_id == auth.user.id && s.item_id == item_id)
        .ok_or(ApiError::NotFound)?;
    let track = session
        .subtitles()
        .into_iter()
        .find(|t| t.id == track_id)
        .ok_or(ApiError::NotFound)?;
    if track.format != SubtitleFormat::Text {
        return Err(ApiError::bad_request(
            "only text subtitles can be moved; picture subtitles are part of the video",
        ));
    }
    Ok((session, track))
}

async fn session_file(state: &AppState, session: &PlaySession) -> ApiResult<MediaFile> {
    items::files_for_item(&state.db, session.item_id)
        .await?
        .into_iter()
        .find(|f| f.id == session.file_id)
        .ok_or(ApiError::NotFound)
}

#[derive(Deserialize)]
pub struct SyncRequest {
    session_id: String,
    track: String,
    /// Only sync a subtitle file that hasn't been synced or set by hand
    /// before (the player asks when it first shows one).
    #[serde(default)]
    automatic: bool,
    /// The audio track to listen to; the file's default when left out.
    audio_stream: Option<i64>,
}

#[derive(Serialize)]
pub struct SyncResponse {
    /// The track's timing now; null when it is as in the file.
    timing: Option<TimingView>,
    /// "synced", "in_sync", "unsure", or "skipped" when automatic syncing
    /// didn't run.
    result: &'static str,
}

/// Syncs a text track to the speech in the video.
pub async fn sync(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(item_id): UrlPath<i64>,
    Json(body): Json<SyncRequest>,
) -> ApiResult<Json<SyncResponse>> {
    let (session, track) = session_track(&state, &auth, item_id, &body.session_id, &body.track)?;
    let Some(ffmpeg) = state.ffmpeg.clone() else {
        return Err(ApiError::Unavailable(
            "syncing subtitles needs ffmpeg, which isn't installed on the server".into(),
        ));
    };
    let file = session_file(&state, &session).await?;
    let version = track_version(&track, &session.file_path).await;
    let existing = stored(&state, file.id, &track, version.as_deref()).await?;
    if body.automatic
        && (!state.config.subtitles.sync_automatically || !track.external || existing.is_some())
    {
        return Ok(Json(SyncResponse {
            timing: existing.as_ref().map(TimingView::from),
            result: "skipped",
        }));
    }
    let Some(version) = version else {
        return Err(ApiError::NotFound);
    };
    let duration = file
        .duration_secs
        .filter(|d| *d > 0.0)
        .ok_or_else(|| ApiError::Unavailable("the video's length isn't known".into()))?;
    let streams: Vec<StreamInfo> = file
        .streams
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let audio = match body.audio_stream {
        Some(index) => streams
            .iter()
            .find(|s| s.index == index && s.kind == "audio"),
        None => default_audio_stream(&streams),
    }
    .map(|s| AudioTrack {
        index: s.index,
        channels: s.channels,
    })
    .ok_or_else(|| ApiError::Unavailable("the video has no sound to sync to".into()))?;
    let siblings = session
        .subtitles()
        .iter()
        .filter(|t| t.format == SubtitleFormat::Text)
        .filter(|t| matches!(t.source, TrackSource::Embedded(_)))
        .cloned()
        .collect();
    // The cue times are read from WebVTT, also for ASS tracks, and from the
    // whole track.
    let job = ConvertJob {
        ffmpeg: ffmpeg.ffmpeg.clone(),
        ffprobe: ffmpeg.ffprobe.clone(),
        video: session.file_path.clone(),
        track: track.clone(),
        format: TextFormat::WebVtt,
        siblings,
        at: None,
        partial: false,
    };

    // Listening takes a while; it carries on if the player gives up
    // waiting, so the result is there next time.
    let task_state = state.clone();
    let video = session.file_path.clone();
    let alignment = tokio::spawn(async move {
        let Prepared::Ready(vtt) = task_state.subtitles.text(job).await? else {
            anyhow::bail!("the subtitles were only read in part");
        };
        let text = tokio::fs::read_to_string(&vtt).await?;
        let cues = sync::dialogue_cues(&text);
        let speech = task_state
            .speech
            .speech(&ffmpeg.ffmpeg, &video, &audio, duration)
            .await?;
        let alignment = tokio::task::spawn_blocking(move || sync::align(&speech, &cues)).await?;
        Ok::<_, anyhow::Error>(alignment)
    })
    .await
    .map_err(|err| anyhow::anyhow!("syncing subtitles: {err}"))?
    .map_err(|err| {
        tracing::warn!(
            "syncing subtitle track {} of {}: {err:#}",
            track.id,
            file.path
        );
        ApiError::Unavailable("the subtitles couldn't be synced".into())
    })?;
    tracing::info!(
        "synced subtitle track {} of {}: {:?}, {:+.2} s at {:.4}x (match {:.2})",
        track.id,
        file.path,
        alignment.outcome,
        alignment.timing.offset,
        alignment.timing.speed,
        alignment.prominence
    );

    // A user may have set the timing by hand meanwhile.
    let now = stored(&state, file.id, &track, Some(&version)).await?;
    if body.automatic && now.is_some() {
        return Ok(Json(SyncResponse {
            timing: now.as_ref().map(TimingView::from),
            result: "skipped",
        }));
    }
    let (timing, result) = match alignment.outcome {
        Outcome::Synced => (alignment.timing, "synced"),
        Outcome::InSync => (Timing::UNCHANGED, "in_sync"),
        // Keep whatever timing the track had.
        Outcome::Unsure => (
            now.as_ref().map_or(Timing::UNCHANGED, |row| Timing {
                offset: row.offset_ms as f64 / 1000.0,
                speed: row.speed,
            }),
            "unsure",
        ),
    };
    let row = TrackTiming {
        track_id: track.id.clone(),
        version,
        offset_ms: (timing.offset * 1000.0).round() as i64,
        speed: timing.speed,
        manual: alignment.outcome == Outcome::Unsure && now.as_ref().is_some_and(|r| r.manual),
        sync_result: Some(result.to_string()),
    };
    subtitle_timing::save(&state.db, file.id, &row).await?;
    Ok(Json(SyncResponse {
        timing: Some(TimingView::from(&row)),
        result,
    }))
}

#[derive(Deserialize)]
pub struct TimingRequest {
    session_id: String,
    track: String,
    /// Seconds to move the subtitles by: positive shows them later.
    offset: f64,
    /// Cue times are multiplied by this; kept as it is when left out.
    speed: Option<f64>,
}

/// Sets a track's timing by hand.
pub async fn set_timing(
    State(state): State<AppState>,
    auth: AuthUser,
    UrlPath(item_id): UrlPath<i64>,
    Json(body): Json<TimingRequest>,
) -> ApiResult<Json<TimingView>> {
    if !body.offset.is_finite() || body.offset.abs() > MAX_OFFSET_SECS {
        return Err(ApiError::bad_request("the offset is out of range"));
    }
    if body.speed.is_some_and(|s| !(0.5..=2.0).contains(&s)) {
        return Err(ApiError::bad_request("the speed is out of range"));
    }
    let (session, track) = session_track(&state, &auth, item_id, &body.session_id, &body.track)?;
    let version = track_version(&track, &session.file_path)
        .await
        .ok_or(ApiError::NotFound)?;
    let existing = stored(&state, session.file_id, &track, Some(&version)).await?;
    let row = TrackTiming {
        track_id: track.id.clone(),
        version,
        offset_ms: (body.offset * 1000.0).round() as i64,
        speed: body
            .speed
            .or(existing.as_ref().map(|row| row.speed))
            .unwrap_or(1.0),
        manual: true,
        sync_result: existing.and_then(|row| row.sync_result),
    };
    subtitle_timing::save(&state.db, session.file_id, &row).await?;
    Ok(Json(TimingView::from(&row)))
}
