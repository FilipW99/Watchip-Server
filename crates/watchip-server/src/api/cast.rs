//! Casting to Chromecasts: listing devices, playing an item on one, and
//! controlling it. The device protocol is in `crate::cast`.
//!
//! A cast belongs to the server, not to the browser that started it: it
//! keeps playing when that browser leaves the player or closes, the
//! server saves the watch progress, and any signed-in client can pick it
//! up again by asking for the device's status.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use super::playback::{PlayRequest, PlayResponse, start_session};
use crate::auth::AuthUser;
use crate::cast::discovery::DiscoveryState;
use crate::cast::receiver::{PlayerState, Receiver};
use crate::cast::{
    self, ActiveCast, CastState, Device, Ended, ManualDevice, Media, Metadata, TextTrack,
};
use crate::db::items::{self, ItemKind};
use crate::db::settings::{self as store, CAST_DEVICES};
use crate::db::watch;
use crate::error::{ApiError, ApiResult};
use crate::media::language;
use crate::playback::decision::PlayMethod;
use crate::state::AppState;
use crate::subtitles::convert::{ConvertJob, TextFormat};
use crate::subtitles::{SubtitleFormat, TrackSource};
use crate::update::InstallationKind;

/// How often watch progress is saved while a cast plays.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// How often the device is asked for its exact position.
const REFRESH_EVERY: Duration = Duration::from_secs(5);
/// Status right after loading can still be about the previous video.
const SETTLE: Duration = Duration::from_secs(3);
/// When the device fails on the original file or a copied stream within
/// this long, it gets a fully encoded stream instead.
const FALLBACK_WINDOW: Duration = Duration::from_secs(120);
/// How long clients can still see how a cast ended.
const KEEP_ENDED: Duration = Duration::from_secs(10 * 60);

// ----- devices -----

#[derive(Serialize)]
pub struct DevicesResponse {
    /// False when casting is turned off in the server's configuration.
    enabled: bool,
    devices: Vec<DeviceView>,
    /// "running", "off" or "failed": looking for devices on the network.
    discovery: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    discovery_error: Option<String>,
    /// Watchip runs in Docker, where finding devices needs host networking.
    docker: bool,
}

#[derive(Serialize)]
pub struct DeviceView {
    #[serde(flatten)]
    device: Device,
    /// What Watchip plays there now, if anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    playing: Option<PlayingView>,
}

#[derive(Serialize)]
pub struct PlayingView {
    item_id: i64,
    user_id: i64,
    state: &'static str,
}

pub async fn devices(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> ApiResult<Json<DevicesResponse>> {
    let enabled = state.config.cast.enabled;
    let devices = if enabled {
        all_devices(&state).await?
    } else {
        Vec::new()
    };
    let (discovery, discovery_error) = match state.cast.discovery.state() {
        DiscoveryState::Running => ("running", None),
        DiscoveryState::Off => ("off", None),
        DiscoveryState::Failed(err) => ("failed", Some(err)),
    };
    let devices = devices
        .into_iter()
        .map(|device| {
            let playing = state.cast.cast(&device.id).map(|cast| {
                let view = view(&cast);
                PlayingView {
                    item_id: cast.item_id,
                    user_id: cast.user.user.id,
                    state: view.state,
                }
            });
            DeviceView { device, playing }
        })
        .collect();
    let docker = matches!(
        state.updater.installation().kind(),
        InstallationKind::Docker | InstallationKind::DockerSource
    );
    Ok(Json(DevicesResponse {
        enabled,
        devices,
        discovery,
        discovery_error,
        docker,
    }))
}

/// Devices added by address under Settings.
pub(super) async fn manual_devices(state: &AppState) -> ApiResult<Vec<ManualDevice>> {
    Ok(store::get(&state.db, CAST_DEVICES)
        .await?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

/// Devices found on the network and added by address, by name.
async fn all_devices(state: &AppState) -> ApiResult<Vec<Device>> {
    let mut devices = state.cast.discovery.devices();
    for manual in manual_devices(state).await? {
        let device = manual.device();
        match devices.iter_mut().find(|d| d.address == device.address) {
            Some(found) => found.manual = true,
            None => devices.push(device),
        }
    }
    devices.sort_by_key(|d| d.name.to_lowercase());
    Ok(devices)
}

async fn find_device(state: &AppState, id: &str) -> ApiResult<Device> {
    if let Some(device) = all_devices(state).await?.into_iter().find(|d| d.id == id) {
        return Ok(device);
    }
    // A device that stopped announcing itself while something plays there.
    state
        .cast
        .cast(id)
        .map(|cast| cast.device.clone())
        .ok_or(ApiError::NotFound)
}

// ----- starting a cast -----

#[derive(Deserialize)]
pub struct CastPlayRequest {
    item_id: i64,
    file_id: Option<i64>,
    audio_stream: Option<i64>,
    /// A subtitle track id or "none"; left out, the user's language decides.
    subtitle: Option<String>,
    #[serde(default)]
    start_secs: f64,
    /// The address the browser reaches Watchip at (its location.origin),
    /// which the device can likely reach too.
    origin: Option<String>,
}

/// Plays an item on a device, replacing whatever Watchip played there.
pub async fn play(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(device_id): Path<String>,
    Json(body): Json<CastPlayRequest>,
) -> ApiResult<Json<CastView>> {
    if !state.config.cast.enabled {
        return Err(ApiError::Unavailable(
            "casting is turned off in the server's configuration".into(),
        ));
    }
    if !body.start_secs.is_finite() || body.start_secs < 0.0 {
        return Err(ApiError::bad_request("invalid start position"));
    }
    let device = find_device(&state, &device_id).await?;
    let _starting = state.cast.start_lock.lock().await;
    let receiver = state
        .cast
        .receiver(&device)
        .await
        .map_err(|err| device_error(&device, err))?;
    receiver
        .launch()
        .await
        .map_err(|err| device_error(&device, err))?;
    let server_url = cast::server_url(
        state.config.cast.server_url.as_deref(),
        body.origin.as_deref(),
        receiver.local_addr(),
        state.config.server.bind.port(),
    );
    let previous = state.cast.cast(&device.id);
    let options = LoadOptions {
        file_id: body.file_id,
        audio_stream: body.audio_stream,
        subtitle: body.subtitle,
        force_transcode: false,
        start_secs: body.start_secs,
    };
    let loaded = load(
        &state,
        &auth,
        &device,
        &receiver,
        body.item_id,
        &server_url,
        options,
    )
    .await?;
    if let Some(previous) = previous {
        // Something new on the same device: the old cast ends here.
        end(
            &state,
            &previous,
            Ended::Interrupted("Something else was cast".into()),
        )
        .await;
    }
    let cast = Arc::new(ActiveCast {
        device,
        receiver,
        user: auth,
        item_id: body.item_id,
        state: Mutex::new(loaded.into_state(server_url, body.start_secs)),
    });
    state.cast.set_cast(cast.clone());
    tokio::spawn(supervise(state.clone(), cast.clone()));
    tracing::info!(
        "casting item {} to {} ({})",
        cast.item_id,
        cast.device.name,
        cast.device.address
    );
    Ok(Json(view(&cast)))
}

struct LoadOptions {
    file_id: Option<i64>,
    audio_stream: Option<i64>,
    subtitle: Option<String>,
    force_transcode: bool,
    start_secs: f64,
}

/// A playback session loaded on a device.
struct Loaded {
    play: PlayResponse,
    tracks: Vec<TextTrack>,
    encoded: bool,
    forced: bool,
    media_session_id: Option<i64>,
}

impl Loaded {
    fn into_state(self, server_url: String, position: f64) -> CastState {
        CastState {
            session_id: self.play.session_id.clone(),
            file_id: self.play.file.file.id,
            audio_stream: self.play.selected_audio,
            subtitle: self.play.subtitle.clone(),
            tracks: self.tracks,
            encoded: self.encoded,
            forced: self.forced,
            duration: self.play.duration_secs,
            play: serde_json::to_value(&self.play).unwrap_or(Value::Null),
            server_url,
            media_session_id: self.media_session_id,
            loaded_at: Instant::now(),
            reloading: false,
            ended: None,
            position,
            saved_at: Instant::now(),
        }
    }
}

/// Starts a playback session for the device and loads it there. When the
/// device can't load the original file or a copied stream, it gets a fully
/// encoded one instead.
async fn load(
    state: &AppState,
    auth: &AuthUser,
    device: &Device,
    receiver: &Receiver,
    item_id: i64,
    server_url: &str,
    options: LoadOptions,
) -> ApiResult<Loaded> {
    let mut force_transcode = options.force_transcode;
    loop {
        let request = PlayRequest {
            file_id: options.file_id,
            audio_stream: options.audio_stream,
            subtitle: options.subtitle.clone(),
            capabilities: cast::capabilities(),
            force_transcode,
            // The Chromecast gets text subtitles as side tracks.
            hls_subtitles: false,
        };
        let play = start_session(state, auth, item_id, request).await?;
        let encoded = play.method == PlayMethod::Hls && !play.copy_video && !play.copy_audio;
        let tracks = text_tracks(&play, server_url);
        let media = media(state, item_id, &play, server_url, tracks.clone()).await?;
        let active: Vec<i64> = tracks
            .iter()
            .filter(|t| play.subtitle.as_deref() == Some(t.track_id.as_str()))
            .map(|t| t.cast_id)
            .collect();
        if let Some(track) = &play.subtitle {
            prepare_subtitles(state, &play.session_id, track);
        }
        match receiver
            .load(media.information(), options.start_secs, &active)
            .await
        {
            Ok(media_session_id) => {
                return Ok(Loaded {
                    play,
                    tracks,
                    encoded,
                    forced: force_transcode,
                    media_session_id,
                });
            }
            Err(err) => {
                state.playback.stop(&play.session_id).await;
                if !encoded && !force_transcode && receiver.is_connected() {
                    tracing::info!(
                        "{} couldn't load {} ({err:#}); trying an encoded stream",
                        device.name,
                        play.url
                    );
                    force_transcode = true;
                    continue;
                }
                return Err(device_error(device, err));
            }
        }
    }
}

/// The text subtitle tracks of a session as side tracks for the device.
fn text_tracks(play: &PlayResponse, server_url: &str) -> Vec<TextTrack> {
    play.subtitles
        .iter()
        .filter(|s| s.track.format == SubtitleFormat::Text)
        .enumerate()
        .map(|(i, s)| {
            let track = &s.track;
            let language = track.language.as_deref();
            let name = track
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    language
                        .and_then(language::english_name)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| format!("Subtitles {}", i + 1));
            // Always WebVTT, whatever the track's own format, with the
            // cues moved by the track's timing (the device can't).
            let mut url = format!(
                "{server_url}/api/play/{}/subtitles/{}.vtt",
                play.session_id, track.id
            );
            if let Some(timing) = s.timing.as_ref().filter(|t| t.moves()) {
                url.push_str(&format!("?offset={}&speed={}", timing.offset, timing.speed));
            }
            TextTrack {
                cast_id: i as i64 + 1,
                track_id: track.id.clone(),
                url,
                language: language.map(|l| language::to_short(l).unwrap_or(l).to_string()),
                name,
                hearing_impaired: track.hearing_impaired,
            }
        })
        .collect()
}

/// What the device shows about the video, and where it fetches it from.
async fn media(
    state: &AppState,
    item_id: i64,
    play: &PlayResponse,
    server_url: &str,
    tracks: Vec<TextTrack>,
) -> ApiResult<Media> {
    let item = items::get(&state.db, item_id).await?;
    let image = |size: &str, path: &Option<String>| {
        path.as_ref()
            .map(|p| format!("{server_url}/api/images/{size}{p}"))
    };
    let mut metadata = Metadata {
        title: item.title.clone(),
        year: item.year,
        release_date: item.release_date.clone(),
        ..Default::default()
    };
    if item.kind == ItemKind::Episode {
        let season = match item.parent_id {
            Some(id) => items::get(&state.db, id).await.ok(),
            None => None,
        };
        let show = match season.as_ref().and_then(|s| s.parent_id) {
            Some(id) => items::get(&state.db, id).await.ok(),
            None => None,
        };
        metadata.series_title = Some(show.as_ref().map_or_else(String::new, |s| s.title.clone()));
        metadata.season = item.season_number;
        metadata.episode = item.episode_number;
        metadata.images = [
            image("w780", &item.still_path),
            show.as_ref().and_then(|s| image("w1280", &s.backdrop_path)),
            show.as_ref().and_then(|s| image("w500", &s.poster_path)),
        ]
        .into_iter()
        .flatten()
        .collect();
    } else {
        metadata.images = [
            image("w1280", &item.backdrop_path),
            image("w500", &item.poster_path),
        ]
        .into_iter()
        .flatten()
        .collect();
    }
    Ok(Media {
        url: format!("{server_url}{}", play.url),
        hls: play.method == PlayMethod::Hls,
        container: play.file.file.container.clone(),
        duration: play.duration_secs,
        metadata,
        tracks,
    })
}

/// Converts a text track to WebVTT ahead of the device asking for it:
/// embedded tracks are read out of the whole video file the first time.
fn prepare_subtitles(state: &AppState, session_id: &str, track_id: &str) {
    let Some(ffmpeg) = state.ffmpeg.as_ref() else {
        return;
    };
    let Some(session) = state.playback.get(session_id) else {
        return;
    };
    let tracks = session.subtitles();
    let Some(track) = tracks
        .iter()
        .find(|t| t.id == track_id && t.format == SubtitleFormat::Text)
        .cloned()
    else {
        return;
    };
    // The device only ever asks for WebVTT, even for ASS tracks.
    let siblings = tracks
        .iter()
        .filter(|t| t.format == SubtitleFormat::Text)
        .filter(|t| matches!(t.source, TrackSource::Embedded(_)))
        .cloned()
        .collect();
    let job = ConvertJob {
        ffmpeg: ffmpeg.ffmpeg.clone(),
        ffprobe: ffmpeg.ffprobe.clone(),
        video: session.file_path.clone(),
        track,
        format: TextFormat::WebVtt,
        siblings,
        at: None,
        partial: false,
    };
    let cache = state.subtitles.clone();
    tokio::spawn(async move {
        if let Err(err) = cache.text(job).await {
            tracing::debug!("preparing subtitles for a cast: {err:#}");
        }
    });
}

// ----- following a cast -----

/// Watches a cast until it ends: saves progress, notices when it finishes
/// or is stopped elsewhere, and falls back to an encoded stream when the
/// device can't play what it got.
async fn supervise(state: AppState, cast: Arc<ActiveCast>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut refreshed = Instant::now();
    loop {
        tick.tick().await;
        if !state.cast.is_current(&cast) {
            return;
        }
        if cast.state.lock().unwrap().ended.is_some() {
            break;
        }
        if refreshed.elapsed() >= REFRESH_EVERY {
            cast.receiver.refresh();
            refreshed = Instant::now();
        }
        match check(&cast) {
            Check::Playing { save } => {
                if save {
                    save_progress(&state, &cast).await;
                }
            }
            Check::Ended(ended) => {
                end(&state, &cast, ended).await;
                break;
            }
            Check::Fallback => {
                tracing::info!(
                    "{} couldn't play item {}; trying an encoded stream",
                    cast.device.name,
                    cast.item_id
                );
                let position = cast.state.lock().unwrap().position;
                let result = reload(&state, &cast, Reload::encode(position)).await;
                if let Err(err) = result {
                    tracing::warn!("casting to {}: {err}", cast.device.name);
                    let message = format!("{} couldn't play this video", cast.device.name);
                    end(&state, &cast, Ended::Failed(message)).await;
                    break;
                }
            }
            Check::Wait => {}
        }
    }
    // Clients still see how it ended for a while.
    tokio::time::sleep(KEEP_ENDED).await;
    let _busy = state.cast.start_lock.lock().await;
    if state.cast.is_current(&cast) {
        state.cast.remove_cast(&cast);
        state.cast.disconnect(&cast.device.id).await;
    }
}

enum Check {
    Wait,
    Playing { save: bool },
    Ended(Ended),
    Fallback,
}

fn check(cast: &ActiveCast) -> Check {
    let status = cast.receiver.status();
    let mut st = cast.state.lock().unwrap();
    if st.reloading || st.ended.is_some() {
        return Check::Wait;
    }
    let name = &cast.device.name;
    if !status.connected {
        return Check::Ended(Ended::Interrupted(format!("Lost the connection to {name}")));
    }
    if !status.app_running {
        return Check::Ended(Ended::Interrupted(format!("Casting to {name} ended")));
    }
    let settled = st.loaded_at.elapsed() >= SETTLE;
    let ours = status.media_session_id.is_none() || status.media_session_id == st.media_session_id;
    if !ours {
        return match settled {
            true => Check::Ended(Ended::Interrupted(format!(
                "Something else is playing on {name}"
            ))),
            false => Check::Wait,
        };
    }
    if status.duration.is_some() {
        st.duration = status.duration;
    }
    match status.player_state {
        PlayerState::Idle => {
            if !settled {
                return Check::Wait;
            }
            match status.idle_reason.as_deref() {
                Some("FINISHED") => Check::Ended(Ended::Finished),
                Some("ERROR") => {
                    if !st.encoded && st.loaded_at.elapsed() < FALLBACK_WINDOW {
                        Check::Fallback
                    } else {
                        Check::Ended(Ended::Failed(format!("{name} couldn't play this video")))
                    }
                }
                Some("CANCELLED") => Check::Ended(Ended::Interrupted(format!(
                    "Playback was stopped on {name}"
                ))),
                Some("INTERRUPTED") => Check::Ended(Ended::Interrupted(format!(
                    "Something else is playing on {name}"
                ))),
                // Still loading.
                _ => Check::Wait,
            }
        }
        PlayerState::Playing | PlayerState::Paused | PlayerState::Buffering => {
            let position = status.position();
            let moved = (position - st.position).abs() >= 1.0;
            st.position = position;
            let due = st.saved_at.elapsed() >= SAVE_EVERY;
            Check::Playing { save: due && moved }
        }
    }
}

async fn save_progress(state: &AppState, cast: &ActiveCast) {
    let (position, duration) = {
        let mut st = cast.state.lock().unwrap();
        st.saved_at = Instant::now();
        let position = match &st.ended {
            Some(Ended::Finished) => st.duration.unwrap_or(st.position),
            _ => st.position,
        };
        (position, st.duration)
    };
    if position <= 0.0 {
        return;
    }
    let watched_from = crate::markers::watched_from(state, cast.item_id)
        .await
        .unwrap_or_default();
    if let Err(err) = watch::report_progress(
        &state.db,
        cast.user.user.id,
        cast.item_id,
        position,
        duration,
        watched_from,
    )
    .await
    {
        tracing::warn!("saving cast progress: {err}");
    }
}

/// Ends a cast: saves the progress and stops its playback session. The
/// device itself is left alone (it shows its idle screen).
async fn end(state: &AppState, cast: &ActiveCast, ended: Ended) {
    let session_id = {
        let mut st = cast.state.lock().unwrap();
        if st.ended.is_some() {
            return;
        }
        if ended != Ended::Finished {
            // The last position the device reported.
            let status = cast.receiver.status();
            if status.media_session_id.is_none() || status.media_session_id == st.media_session_id {
                let position = status.position();
                if position > 0.0 {
                    st.position = position;
                }
            }
        }
        st.ended = Some(ended.clone());
        st.session_id.clone()
    };
    match &ended {
        Ended::Finished => tracing::info!("cast to {} finished", cast.device.name),
        Ended::Stopped => tracing::info!("cast to {} stopped", cast.device.name),
        Ended::Interrupted(why) | Ended::Failed(why) => {
            tracing::info!("cast to {} ended: {why}", cast.device.name)
        }
    }
    save_progress(state, cast).await;
    state.playback.stop(&session_id).await;
}

/// What a reload changes.
struct Reload {
    position: f64,
    audio_stream: Option<Option<i64>>,
    subtitle: Option<String>,
    force_transcode: bool,
}

impl Reload {
    fn encode(position: f64) -> Self {
        Self {
            position,
            audio_stream: None,
            subtitle: None,
            force_transcode: true,
        }
    }
}

/// Loads the cast's item again with other settings, at `position`.
async fn reload(state: &AppState, cast: &Arc<ActiveCast>, change: Reload) -> ApiResult<()> {
    let _starting = state.cast.start_lock.lock().await;
    if !state.cast.is_current(cast) {
        return Err(ApiError::Conflict(
            "something else is being cast now".into(),
        ));
    }
    let (options, server_url, old_session) = {
        let mut st = cast.state.lock().unwrap();
        if st.ended.is_some() {
            return Err(ApiError::Conflict("the cast has ended".into()));
        }
        st.reloading = true;
        let options = LoadOptions {
            file_id: Some(st.file_id),
            audio_stream: change.audio_stream.unwrap_or(st.audio_stream),
            subtitle: Some(
                change
                    .subtitle
                    .clone()
                    .or_else(|| st.subtitle.clone())
                    .unwrap_or_else(|| "none".into()),
            ),
            // A cast that fell back to encoding stays encoded.
            force_transcode: change.force_transcode || st.forced,
            start_secs: change.position,
        };
        (options, st.server_url.clone(), st.session_id.clone())
    };
    let result = load(
        state,
        &cast.user,
        &cast.device,
        &cast.receiver,
        cast.item_id,
        &server_url,
        options,
    )
    .await;
    let loaded = {
        let mut st = cast.state.lock().unwrap();
        st.reloading = false;
        result.map(|loaded| {
            let ended = st.ended.take();
            let saved_at = st.saved_at;
            *st = loaded.into_state(st.server_url.clone(), change.position);
            st.ended = ended;
            st.saved_at = saved_at;
        })
    };
    loaded?;
    state.playback.stop(&old_session).await;
    Ok(())
}

// ----- status and control -----

#[derive(Serialize)]
pub struct CastView {
    device: Device,
    item_id: i64,
    user_id: i64,
    /// loading, buffering, playing, paused, finished, stopped,
    /// interrupted or failed.
    state: &'static str,
    /// For interrupted and failed: what happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    position_secs: f64,
    duration_secs: Option<f64>,
    subtitle: Option<String>,
    audio_stream: Option<i64>,
    /// The playback session, as `POST /api/items/{id}/play` describes it.
    play: Value,
}

fn view(cast: &ActiveCast) -> CastView {
    let status = cast.receiver.status();
    let st = cast.state.lock().unwrap();
    let ours = status.media_session_id.is_none() || status.media_session_id == st.media_session_id;
    let (state, message) = match &st.ended {
        Some(Ended::Finished) => ("finished", None),
        Some(Ended::Stopped) => ("stopped", None),
        Some(Ended::Interrupted(why)) => ("interrupted", Some(why.clone())),
        Some(Ended::Failed(why)) => ("failed", Some(why.clone())),
        None if st.reloading || !ours => ("loading", None),
        None => match status.player_state {
            PlayerState::Idle => ("loading", None),
            PlayerState::Buffering => ("buffering", None),
            PlayerState::Playing => ("playing", None),
            PlayerState::Paused => ("paused", None),
        },
    };
    let live =
        st.ended.is_none() && !st.reloading && ours && status.player_state != PlayerState::Idle;
    CastView {
        device: cast.device.clone(),
        item_id: cast.item_id,
        user_id: cast.user.user.id,
        state,
        message,
        position_secs: if live { status.position() } else { st.position },
        duration_secs: st.duration,
        subtitle: st.subtitle.clone(),
        audio_stream: st.audio_stream,
        play: st.play.clone(),
    }
}

fn current(state: &AppState, device_id: &str) -> ApiResult<Arc<ActiveCast>> {
    state.cast.cast(device_id).ok_or(ApiError::NotFound)
}

/// What Watchip plays on a device, or null.
pub async fn status(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(device_id): Path<String>,
) -> ApiResult<Json<Option<CastView>>> {
    Ok(Json(state.cast.cast(&device_id).map(|cast| view(&cast))))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Control {
    Play,
    Pause,
    Seek {
        position_secs: f64,
    },
    /// Stops playback and closes the player on the device.
    Stop,
}

pub async fn control(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(device_id): Path<String>,
    Json(control): Json<Control>,
) -> ApiResult<Json<CastView>> {
    let cast = current(&state, &device_id)?;
    if cast.state.lock().unwrap().ended.is_some() {
        return match control {
            Control::Stop => Ok(Json(view(&cast))),
            _ => Err(ApiError::Conflict("the cast has ended".into())),
        };
    }
    let receiver = &cast.receiver;
    let result = match control {
        Control::Play => receiver.play().await,
        Control::Pause => receiver.pause().await,
        Control::Seek { position_secs } => {
            if !position_secs.is_finite() || position_secs < 0.0 {
                return Err(ApiError::bad_request("invalid position"));
            }
            let result = receiver.seek(position_secs).await;
            if result.is_ok() {
                cast.state.lock().unwrap().position = position_secs;
            }
            result
        }
        Control::Stop => {
            let position = view(&cast).position_secs;
            cast.state.lock().unwrap().position = position;
            end(&state, &cast, Ended::Stopped).await;
            if let Err(err) = receiver.stop().await {
                tracing::debug!("closing the player on {}: {err:#}", cast.device.name);
            }
            Ok(())
        }
    };
    result.map_err(|err| device_error(&cast.device, err))?;
    Ok(Json(view(&cast)))
}

#[derive(Deserialize)]
pub struct SubtitleChange {
    /// A subtitle track id, or "none".
    subtitle: String,
}

/// Shows other subtitles. Text tracks loaded with the video switch on the
/// device; image subtitles (burned in) and tracks downloaded since need the
/// video loaded again.
pub async fn set_subtitle(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(device_id): Path<String>,
    Json(body): Json<SubtitleChange>,
) -> ApiResult<Json<CastView>> {
    let cast = current(&state, &device_id)?;
    let wanted = Some(body.subtitle.as_str()).filter(|s| !s.is_empty() && *s != "none");
    let (side_track, burned_in, session_id) = {
        let st = cast.state.lock().unwrap();
        if st.ended.is_some() {
            return Err(ApiError::Conflict("the cast has ended".into()));
        }
        let side_track = match wanted {
            Some(id) => st
                .tracks
                .iter()
                .find(|t| t.track_id == id)
                .map(|t| Some(t.cast_id)),
            None => Some(None),
        };
        let burned_in = st.subtitle.is_some()
            && !st
                .tracks
                .iter()
                .any(|t| Some(t.track_id.as_str()) == st.subtitle.as_deref());
        (side_track, burned_in, st.session_id.clone())
    };
    match side_track {
        Some(cast_id) if !burned_in => {
            let ids: Vec<i64> = cast_id.into_iter().collect();
            cast.receiver
                .set_tracks(&ids)
                .await
                .map_err(|err| device_error(&cast.device, err))?;
            if let Some(id) = wanted {
                prepare_subtitles(&state, &session_id, id);
            }
            let mut st = cast.state.lock().unwrap();
            st.subtitle = wanted.map(str::to_string);
            // So a client that picks the cast up later shows the same.
            if let Some(play) = st.play.as_object_mut() {
                play.insert("subtitle".into(), wanted.map_or(Value::Null, Value::from));
            }
        }
        _ => {
            let position = view(&cast).position_secs;
            let change = Reload {
                position,
                audio_stream: None,
                subtitle: Some(body.subtitle.clone()),
                force_transcode: false,
            };
            reload(&state, &cast, change).await?;
        }
    }
    Ok(Json(view(&cast)))
}

fn device_error(device: &Device, err: anyhow::Error) -> ApiError {
    tracing::warn!("casting to {} ({}): {err:#}", device.name, device.address);
    ApiError::Unavailable(format!("{}: {err:#}", device.name))
}
