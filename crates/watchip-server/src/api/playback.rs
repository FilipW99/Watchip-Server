//! Starting playback and serving direct streams and HLS.

use std::sync::Arc;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use super::items::{FileView, file_view};
use super::subtitle_timing::{self, TimingView, attach_timings};
use crate::auth::AuthUser;
use crate::db::items::MediaFile;
use crate::db::items::{self, ItemKind};
use crate::db::{users, watch};
use crate::error::{ApiError, ApiResult};
use crate::markers::{self, MarkerView};
use crate::media::ffmpeg::FfmpegInfo;
use crate::media::language;
use crate::media::probe::{self, StreamInfo, default_audio_stream};
use crate::playback::decision::{self, ClientCapabilities, PlayMethod};
use crate::playback::hls::{
    self, BurnIn, CopiedVideo, CudaFilters, SegmentFormat, Segments, SubtitleRendition,
    TranscodePlan, Transcoder, VideoLabels,
};
use crate::playback::keyframes;
use crate::playback::{NewSession, PlaySession, Renditions};
use crate::state::AppState;
use crate::subtitles::convert::{ConvertJob, Prepared, TextFormat};
use crate::subtitles::online::Sources;
use crate::subtitles::{self, SubtitleFormat, SubtitleTrack, TrackSource};

#[derive(Deserialize, Default)]
pub struct PlayRequest {
    /// Which version to play when an item has several files.
    pub file_id: Option<i64>,
    /// ffprobe stream index of the audio track to play.
    pub audio_stream: Option<i64>,
    /// Id of the subtitle track to show, or "none". When left out, the
    /// user's subtitle language decides.
    pub subtitle: Option<String>,
    #[serde(default)]
    pub capabilities: ClientCapabilities,
    /// Always transcode, encoding the video and audio, e.g. when direct
    /// play or a copied stream failed on the client.
    #[serde(default)]
    pub force_transcode: bool,
    /// List the text subtitle tracks in an HLS playlist as WebVTT
    /// renditions, for a player that shows them itself (an Apple TV, which
    /// AirPlay hands the playlist to).
    #[serde(default)]
    pub hls_subtitles: bool,
}

#[derive(Serialize)]
pub struct PlayResponse {
    pub session_id: String,
    pub method: PlayMethod,
    /// Path (relative to the server) of the stream or HLS playlist.
    pub url: String,
    pub duration_secs: Option<f64>,
    /// Where the user left off, if anywhere.
    pub resume_secs: Option<f64>,
    /// Why direct play wasn't possible.
    pub reasons: Vec<String>,
    /// HLS with the video copied unchanged (only the container changes).
    pub copy_video: bool,
    /// HLS with the audio copied unchanged too.
    pub copy_audio: bool,
    pub file: FileView,
    pub audio_streams: Vec<StreamInfo>,
    pub selected_audio: Option<i64>,
    pub subtitles: Vec<SubtitleView>,
    /// Id of the subtitle track to show, if any.
    pub subtitle: Option<String>,
    /// Whether subtitles can be searched for online.
    pub online_subtitles: bool,
    /// The intro and end credits, where they've been found.
    pub markers: Vec<MarkerView>,
}

#[derive(Serialize)]
pub struct SubtitleView {
    #[serde(flatten)]
    pub track: SubtitleTrack,
    /// Text tracks: ASS for ASS/SSA tracks, otherwise WebVTT. Image tracks
    /// are burned into the video.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// How the cues are moved to match the video, when they are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<TimingView>,
}

/// A session's subtitle tracks with their URLs.
pub fn subtitle_views(session: &PlaySession) -> Vec<SubtitleView> {
    session
        .subtitles()
        .into_iter()
        .map(|track| SubtitleView {
            url: (track.format == SubtitleFormat::Text).then(|| {
                format!(
                    "/api/play/{}/subtitles/{}.{}",
                    session.id,
                    track.id,
                    TextFormat::for_codec(&track.codec).extension()
                )
            }),
            track,
            timing: None,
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
    start_session(&state, &auth, item_id, request)
        .await
        .map(Json)
}

/// Starts playing an item for a client with the given capabilities (a
/// browser, or a Chromecast the server casts to).
pub async fn start_session(
    state: &AppState,
    auth: &AuthUser,
    item_id: i64,
    request: PlayRequest,
) -> ApiResult<PlayResponse> {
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
        let config = &state.config.transcode;
        let segment_secs = config.segment_seconds.clamp(2, 10);
        // Copy the video when the client plays it as it is.
        let copy_video = async {
            match video {
                Some(video) if decision.copy_video && config.remux && !request.force_transcode => {
                    copied_video(state, &file, video, duration, segment_secs).await
                }
                _ => None,
            }
        };
        let (copy_video, audio_start_secs) =
            tokio::join!(copy_video, audio_start(ffmpeg, &file, selected_audio));
        // Audio that starts late is converted, so that silence can go first.
        let copy_audio = selected_audio
            .filter(|_| {
                copy_video.is_some()
                    && decision.copy_audio
                    && !hls::audio_starts_late(audio_start_secs)
            })
            .and_then(hls::audio_codec_name);
        let hdr = video
            .and_then(|v| v.color_transfer.as_deref())
            .is_some_and(|t| t == "smpte2084" || t == "arib-std-b67");
        // Decode on the card when it's known to handle the format; HDR
        // conversion happens there too with tonemap_cuda.
        let cuda = ffmpeg
            .cuda
            .as_ref()
            .filter(|cuda| copy_video.is_none() && video.is_some_and(|v| cuda.decodes(v)))
            .map(|cuda| CudaFilters {
                tonemap: hdr && cuda.tonemap,
                frame_log: ffmpeg.encoder_stats,
            });
        let max_width = request
            .capabilities
            .max_width
            .map_or(config.max_width as i64, |w| w.min(config.max_width as i64))
            .max(320);
        let plan = TranscodePlan {
            encoder: ffmpeg.video_encoder.clone(),
            x264_preset: config.x264_preset.clone(),
            x264_crf: config.x264_crf,
            segment_secs,
            video_stream: video.map(|v| v.index),
            audio_stream: selected_audio.map(|a| a.index),
            source_width: file.width,
            source_height: file.height,
            max_width,
            max_video_bitrate_kbps: config.max_video_bitrate_kbps,
            audio_bitrate_kbps: config.audio_bitrate_kbps,
            tonemap: hdr && copy_video.is_none() && ffmpeg.supports_tonemapping(),
            cuda,
            burn_in: subtitle
                .filter(|s| s.format == SubtitleFormat::Image)
                .map(|s| match &s.source {
                    TrackSource::Embedded(index) => BurnIn::Stream(*index),
                    TrackSource::External { path, stream } if s.codec == "dvd_subtitle" => {
                        BurnIn::VobSub {
                            // ffmpeg finds "Movie.sub" for "Movie.idx" by
                            // itself; other spellings it needs told.
                            pictures: subtitles::vobsub::data_file(path),
                            index: path.clone(),
                            stream: *stream,
                        }
                    }
                    TrackSource::External { path, .. } => BurnIn::File(path.clone()),
                }),
            copy_video,
            copy_audio,
            audio_start_secs,
        };
        let transcoder = Transcoder {
            ffmpeg: ffmpeg.ffmpeg.clone(),
            ffprobe: ffmpeg.ffprobe.clone(),
            cuda: ffmpeg.cuda.clone(),
        };
        Some((plan, duration, transcoder))
    } else {
        None
    };

    let copy_video = hls_setup
        .as_ref()
        .is_some_and(|(plan, ..)| plan.copy_video.is_some());
    let copy_audio = hls_setup
        .as_ref()
        .is_some_and(|(plan, ..)| plan.copy_audio.is_some());
    let renditions = request.hls_subtitles.then(|| Renditions {
        default: subtitle
            .filter(|s| s.format == SubtitleFormat::Text)
            .map(|s| s.id.clone()),
    });
    let subtitle = subtitle.map(|s| s.id.clone());
    let session = state.playback.create(NewSession {
        user_id: auth.user.id,
        item_id,
        file_id: file.id,
        file_path: file.path.clone().into(),
        hls: hls_setup,
        subtitles: tracks,
        renditions,
    });
    let url = match session.method {
        PlayMethod::Direct => format!("/api/play/{}/stream", session.id),
        PlayMethod::Hls => format!("/api/play/{}/hls/master.m3u8", session.id),
    };
    let online_subtitles = Sources::load(state).await?.any();
    let markers = markers::for_file(state, &file).await?;
    let mut subtitles = subtitle_views(&session);
    attach_timings(state, file.id, &session.file_path, &mut subtitles).await?;
    let resume_secs = watch::for_items(&state.db, auth.user.id, &[item_id])
        .await?
        .get(&item_id)
        .filter(|w| !w.watched && w.position_secs > 0.0)
        .map(|w| w.position_secs);

    Ok(PlayResponse {
        session_id: session.id.clone(),
        method: session.method,
        url,
        duration_secs: file.duration_secs,
        resume_secs,
        reasons: decision.reasons,
        copy_video,
        copy_audio,
        audio_streams: streams
            .iter()
            .filter(|s| s.kind == "audio")
            .cloned()
            .collect(),
        selected_audio: selected_audio.map(|a| a.index),
        subtitles,
        subtitle,
        online_subtitles,
        markers,
        file: file_view(file, auth.user.is_admin),
    })
}

/// Where the audio track starts, in seconds from the start of the file (see
/// `TranscodePlan::audio_start_secs`); 0 when that can't be found out.
async fn audio_start(ffmpeg: &FfmpegInfo, file: &MediaFile, audio: Option<&StreamInfo>) -> f64 {
    let Some(audio) = audio else {
        return 0.0;
    };
    let path = std::path::Path::new(&file.path);
    let started = std::time::Instant::now();
    match probe::first_packet_secs(&ffmpeg.ffprobe, path, audio.index).await {
        Ok(Some(secs)) => {
            if hls::audio_starts_late(secs) {
                tracing::info!(
                    "audio track {} of {} starts {secs:.1} seconds in (found in {:?}); \
                     playing silence before it",
                    audio.index,
                    file.path,
                    started.elapsed()
                );
            }
            secs.max(0.0)
        }
        Ok(None) => {
            tracing::info!(
                "audio track {} of {} is empty; playing silence",
                audio.index,
                file.path
            );
            f64::INFINITY
        }
        Err(err) => {
            tracing::warn!("finding where the audio of {} starts: {err:#}", file.path);
            0.0
        }
    }
}

/// The video of `file` set up for copying: its segments, which need its
/// keyframes. None when they aren't known or are too far apart, and the
/// video gets encoded instead.
async fn copied_video(
    state: &AppState,
    file: &MediaFile,
    video: &StreamInfo,
    duration: f64,
    segment_secs: u32,
) -> Option<CopiedVideo> {
    let codec = hls::video_codec_name(video)?;
    let started = std::time::Instant::now();
    let segments = async {
        keyframes::find(state, file, video)
            .await
            .and_then(|keyframes| Segments::at_keyframes(&keyframes, duration, segment_secs))
    };
    let (segments, frame_rate) = tokio::join!(segments, frame_rate(state, file, video));
    match segments {
        Ok(segments) => {
            tracing::debug!(
                "copying the video of {}: {} segments, keyframes found in {:?}",
                file.path,
                segments.count(),
                started.elapsed()
            );
            let container = file.container.as_deref().unwrap_or_default();
            Some(CopiedVideo {
                segments,
                codec,
                bitrate: file.bitrate.and_then(|b| u64::try_from(b).ok()),
                format: SegmentFormat::for_codec(video.codec.as_deref().unwrap_or_default()),
                generate_pts: keyframes::generate_pts(container),
                labels: Some(VideoLabels::new(video, frame_rate)),
            })
        }
        Err(reason) => {
            tracing::info!(
                "encoding the video of {} instead of copying it: {reason}",
                file.path
            );
            None
        }
    }
}

/// The frame rate of the video, for the master playlist. Files probed
/// before it was recorded are asked now; if that fails, the usual rate is
/// close enough for Apple's players.
async fn frame_rate(state: &AppState, file: &MediaFile, video: &StreamInfo) -> f64 {
    if let Some(rate) = video.frame_rate {
        return rate;
    }
    let probed = match &state.ffmpeg {
        Some(ffmpeg) => {
            probe::video_frame_rate(
                &ffmpeg.ffprobe,
                std::path::Path::new(&file.path),
                video.index,
            )
            .await
        }
        None => Ok(None),
    };
    match probed {
        Ok(Some(rate)) => rate,
        Ok(None) => VideoLabels::USUAL_FRAME_RATE,
        Err(err) => {
            tracing::debug!("finding the frame rate of {}: {err:#}", file.path);
            VideoLabels::USUAL_FRAME_RATE
        }
    }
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
    let subtitles = match &session.renditions {
        Some(renditions) => subtitle_renditions(&session.subtitles(), renditions),
        None => Vec::new(),
    };
    Ok(playlist_response(hls::master_playlist(
        &hls.plan, &subtitles,
    )))
}

/// The text subtitle tracks as HLS renditions, each with its own playlist
/// (see `subtitle`).
fn subtitle_renditions(
    tracks: &[SubtitleTrack],
    renditions: &Renditions,
) -> Vec<SubtitleRendition> {
    let mut names: Vec<String> = Vec::new();
    tracks
        .iter()
        .filter(|t| t.format == SubtitleFormat::Text)
        .enumerate()
        .map(|(i, track)| {
            let language = track.language.as_deref();
            let mut name = track
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    language
                        .and_then(language::english_name)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| format!("Subtitles {}", i + 1));
            if track.hearing_impaired && !name.contains("SDH") {
                name.push_str(" (SDH)");
            }
            // Names must differ within the group.
            let base = name.clone();
            let mut n = 2;
            while names.contains(&name) {
                name = format!("{base} {n}");
                n += 1;
            }
            names.push(name.clone());
            SubtitleRendition {
                uri: format!("../subtitles/{}.m3u8", track.id),
                name,
                language: language.map(|l| language::to_short(l).unwrap_or(l).to_string()),
                default: renditions.default.as_deref() == Some(track.id.as_str()),
            }
        })
        .collect()
}

pub async fn media_playlist(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let session = session(&state, &id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    hls.touch();
    Ok(playlist_response(
        hls.segments.playlist(hls.plan.segment_format()),
    ))
}

/// A media segment (`N.ts` or `N.m4s`), or the initialization segment of
/// fragmented MP4 (`init.mp4`).
pub async fn segment(
    State(state): State<AppState>,
    Path((id, segment)): Path<(String, String)>,
) -> ApiResult<Response> {
    let session = session(&state, &id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    let format = hls.plan.segment_format();
    let (bytes, content_type) = if segment == hls::INIT_SEGMENT {
        let path = hls.init_segment().await?;
        (Bytes::from(tokio::fs::read(&path).await?), "video/mp4")
    } else {
        let index: u32 = segment
            .strip_suffix(format.extension())
            .and_then(|n| n.strip_suffix('.'))
            .and_then(|n| n.parse().ok())
            .ok_or(ApiError::NotFound)?;
        let path = hls.segment(index).await?;
        let bytes = Bytes::from(tokio::fs::read(&path).await?);
        match format {
            SegmentFormat::Ts => (bytes, "video/mp2t"),
            SegmentFormat::Fmp4 => {
                // Each file starts with its own copy of the init segment.
                let media = hls::fmp4_media(&bytes);
                (bytes.slice_ref(media), "video/iso.segment")
            }
        }
    };
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct SubtitleQuery {
    /// Where the viewer is, in seconds; an embedded track is read from
    /// there first.
    at: Option<f64>,
    /// WebVTT cues moved for a player that can't move them itself (a
    /// Chromecast, an Apple TV): see `subtitles::sync::Timing`.
    offset: Option<f64>,
    speed: Option<f64>,
    /// Set by HLS renditions: map the cue times to the segments'
    /// timestamps.
    hls: Option<String>,
}

/// A text subtitle track as WebVTT, or as ASS for an ASS/SSA track,
/// converted (and cached) on first use. While an embedded track is still
/// being read, the answer is 202 Accepted with what has been found so far;
/// ask again for more. WebVTT can be asked for with its cues moved
/// (`?offset=&speed=`).
pub async fn subtitle(
    State(state): State<AppState>,
    Path((id, track)): Path<(String, String)>,
    Query(query): Query<SubtitleQuery>,
) -> ApiResult<Response> {
    if let Some(track_id) = track.strip_suffix(".m3u8") {
        return subtitle_playlist(&state, &id, track_id).await;
    }
    let (track_id, format) = track
        .rsplit_once('.')
        .and_then(|(id, ext)| Some((id, TextFormat::from_extension(ext)?)))
        .ok_or(ApiError::NotFound)?;
    let session = session(&state, &id)?;
    let tracks = session.subtitles();
    let track = tracks
        .iter()
        .find(|t| t.id == track_id && t.format == SubtitleFormat::Text)
        .filter(|t| format == TextFormat::WebVtt || TextFormat::for_codec(&t.codec) == format)
        .ok_or(ApiError::NotFound)?;
    let retime = match (format, query.offset, query.speed) {
        (TextFormat::WebVtt, offset, speed) if offset.is_some() || speed.is_some() => {
            let timing = subtitles::sync::Timing {
                offset: offset.unwrap_or(0.0),
                speed: speed.unwrap_or(1.0),
            };
            if !(timing.offset.abs() <= 3600.0 && (0.5..=2.0).contains(&timing.speed)) {
                return Err(ApiError::BadRequest("that timing is out of range".into()));
            }
            Some(timing)
        }
        _ => None,
    };
    let Some(ffmpeg) = &state.ffmpeg else {
        return Err(ApiError::Unavailable(
            "subtitles need ffmpeg, which isn't installed on the server".into(),
        ));
    };
    let siblings = tracks
        .iter()
        .filter(|t| t.format == SubtitleFormat::Text)
        .filter(|t| matches!(t.source, TrackSource::Embedded(_)))
        .cloned()
        .collect();
    let prepared = state
        .subtitles
        .text(ConvertJob {
            ffmpeg: ffmpeg.ffmpeg.clone(),
            ffprobe: ffmpeg.ffprobe.clone(),
            video: session.file_path.clone(),
            track: track.clone(),
            format,
            siblings,
            at: query.at.filter(|at| at.is_finite() && *at >= 0.0),
            // The web client sends where the viewer is and asks again for
            // the rest; other players (a Chromecast) load the track once.
            partial: query.at.is_some(),
        })
        .await
        .map_err(|err| {
            tracing::warn!("subtitle track {track_id}: {err:#}");
            ApiError::Unavailable("these subtitles couldn't be converted".into())
        })?;
    session.touch();
    let content_type = HeaderValue::from_static(format.content_type());
    // For an HLS rendition, where the playlist starts in the segments'
    // timestamps.
    let map = match (&query.hls, &session.hls) {
        (Some(_), Some(hls)) if format == TextFormat::WebVtt => Some(hls.plan.playlist_start_90k()),
        _ => None,
    };
    // Cues moved first: the map is a header line.
    let adjust = |text: String| {
        let text = match retime {
            Some(timing) => subtitles::sync::retime_vtt(&text, timing),
            None => text,
        };
        match map {
            Some(start) => hls::map_vtt_timestamps(&text, start),
            None => text,
        }
    };
    Ok(match prepared {
        Prepared::Ready(path) => {
            let mut body = tokio::fs::read(&path).await?;
            if retime.is_some() || map.is_some() {
                body = adjust(String::from_utf8_lossy(&body).into_owned()).into_bytes();
            }
            (
                [
                    (header::CONTENT_TYPE, content_type),
                    (
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("private, max-age=3600"),
                    ),
                ],
                body,
            )
                .into_response()
        }
        Prepared::Partial(text) => (
            StatusCode::ACCEPTED,
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            adjust(text),
        )
            .into_response(),
    })
}

/// The playlist of a text track's HLS rendition: the whole track as one
/// WebVTT segment, with its cues moved by the track's timing (the player
/// can't move them itself).
async fn subtitle_playlist(state: &AppState, id: &str, track_id: &str) -> ApiResult<Response> {
    let session = session(state, id)?;
    let hls = session.hls.as_ref().ok_or(ApiError::NotFound)?;
    if session.renditions.is_none() {
        return Err(ApiError::NotFound);
    }
    let track = session
        .subtitles()
        .into_iter()
        .find(|t| t.id == track_id && t.format == SubtitleFormat::Text)
        .ok_or(ApiError::NotFound)?;
    // Read now: the timing can change while the video plays.
    let timing =
        subtitle_timing::moving(state, session.file_id, &track, &session.file_path).await?;
    let mut vtt = format!("{track_id}.vtt?hls=1");
    if let Some(timing) = timing {
        vtt.push_str(&format!("&offset={}&speed={}", timing.offset, timing.speed));
    }
    Ok(playlist_response(hls::subtitle_playlist(
        hls.duration,
        &vtt,
    )))
}
