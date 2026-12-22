//! Playing media on a Cast device with Google's Default Media Receiver, the
//! player app every Cast device has built in. It plays MP4, WebM and HLS
//! from a URL, and shows WebVTT subtitles given as side tracks.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use super::channel::{Channel, Incoming, NS_CONNECTION, NS_MEDIA, NS_RECEIVER, PLATFORM_ID};

/// Google's Default Media Receiver.
pub const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerState {
    /// Nothing is playing; see `idle_reason`.
    #[default]
    Idle,
    Buffering,
    Playing,
    Paused,
}

/// What the device last said about its playback.
#[derive(Debug, Clone)]
pub struct MediaStatus {
    pub media_session_id: Option<i64>,
    pub player_state: PlayerState,
    /// Why it's idle: FINISHED, CANCELLED (stopped from elsewhere),
    /// INTERRUPTED (something else was loaded) or ERROR.
    pub idle_reason: Option<String>,
    pub current_time: f64,
    /// When `current_time` was reported.
    pub reported_at: Instant,
    pub duration: Option<f64>,
    pub content_id: Option<String>,
    pub active_track_ids: Vec<i64>,
    /// Watchip's receiver app is running on the device.
    pub app_running: bool,
    /// The connection to the device is open.
    pub connected: bool,
}

impl Default for MediaStatus {
    fn default() -> Self {
        Self {
            media_session_id: None,
            player_state: PlayerState::Idle,
            idle_reason: None,
            current_time: 0.0,
            reported_at: Instant::now(),
            duration: None,
            content_id: None,
            active_track_ids: Vec::new(),
            app_running: false,
            connected: true,
        }
    }
}

impl MediaStatus {
    /// The playback position now, counting time played since the report.
    pub fn position(&self) -> f64 {
        let position = match self.player_state {
            PlayerState::Playing => self.current_time + self.reported_at.elapsed().as_secs_f64(),
            _ => self.current_time,
        };
        match self.duration {
            Some(duration) if duration > 0.0 => position.min(duration),
            _ => position,
        }
    }
}

#[derive(Debug, Clone)]
struct App {
    session_id: String,
    transport_id: String,
}

/// A connection to one device, with the Default Media Receiver once it's
/// been launched.
pub struct Receiver {
    channel: Arc<Channel>,
    app: Mutex<Option<App>>,
    status: watch::Sender<MediaStatus>,
}

impl Receiver {
    pub async fn connect(addr: SocketAddr) -> anyhow::Result<Arc<Self>> {
        let channel = Channel::connect(addr).await?;
        channel.open(PLATFORM_ID)?;
        let (status, _) = watch::channel(MediaStatus::default());
        let receiver = Arc::new(Self {
            channel,
            app: Mutex::new(None),
            status,
        });
        tokio::spawn(follow(
            Arc::downgrade(&receiver),
            receiver.channel.subscribe(),
        ));
        Ok(receiver)
    }

    pub fn is_connected(&self) -> bool {
        !self.channel.is_closed()
    }

    /// Watchip's own address as the device sees it.
    pub fn local_addr(&self) -> SocketAddr {
        self.channel.local_addr
    }

    pub fn status(&self) -> MediaStatus {
        self.status.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<MediaStatus> {
        self.status.subscribe()
    }

    /// Starts the Default Media Receiver, or joins it if it's running.
    pub async fn launch(&self) -> anyhow::Result<()> {
        let reply = self
            .channel
            .request(PLATFORM_ID, NS_RECEIVER, json!({ "type": "GET_STATUS" }))
            .await?;
        let app = match running_app(&reply.payload) {
            Some(app) => app,
            None => self.start_app().await?,
        };
        self.channel.open(&app.transport_id)?;
        *self.app.lock().unwrap() = Some(app);
        self.status.send_modify(|s| s.app_running = true);
        Ok(())
    }

    async fn start_app(&self) -> anyhow::Result<App> {
        let mut updates = self.channel.subscribe();
        let reply = self
            .channel
            .request(
                PLATFORM_ID,
                NS_RECEIVER,
                json!({ "type": "LAUNCH", "appId": DEFAULT_MEDIA_RECEIVER }),
            )
            .await?;
        if reply.kind() == "LAUNCH_ERROR" {
            let reason = reply.payload["reason"].as_str().unwrap_or("unknown reason");
            bail!("the device couldn't start its media player ({reason})");
        }
        if let Some(app) = running_app(&reply.payload) {
            return Ok(app);
        }
        // Some devices answer before the app is up; it follows in a later
        // status.
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        loop {
            let message = tokio::time::timeout_at(deadline, updates.recv())
                .await
                .map_err(|_| anyhow!("the device's media player didn't start"))?
                .map_err(|_| anyhow!("the connection to the device was lost"))?;
            if message.namespace == NS_RECEIVER
                && let Some(app) = running_app(&message.payload)
            {
                return Ok(app);
            }
        }
    }

    fn app(&self) -> anyhow::Result<App> {
        self.app
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("nothing is playing on the device"))
    }

    /// Loads `media` (a Cast `MediaInformation`) and starts playing it at
    /// `start_secs`. Returns the device's id for the loaded media.
    pub async fn load(
        &self,
        media: Value,
        start_secs: f64,
        active_track_ids: &[i64],
    ) -> anyhow::Result<Option<i64>> {
        let app = self.app()?;
        let mut request = json!({
            "type": "LOAD",
            "sessionId": app.session_id,
            "media": media,
            "autoplay": true,
            "currentTime": start_secs.max(0.0),
        });
        if !active_track_ids.is_empty() {
            request["activeTrackIds"] = json!(active_track_ids);
        }
        let reply = self
            .channel
            .request(&app.transport_id, NS_MEDIA, request)
            .await?;
        match reply.kind() {
            "MEDIA_STATUS" => {
                let id = reply.payload["status"][0]["mediaSessionId"].as_i64();
                // The reply is the first status of the new media.
                self.status
                    .send_modify(|status| apply_media_status(status, &reply.payload));
                Ok(id)
            }
            "LOAD_FAILED" => bail!("the device couldn't load the video"),
            "LOAD_CANCELLED" => bail!("loading was cancelled on the device"),
            other => bail!("the device refused the video ({})", describe(other, &reply)),
        }
    }

    async fn media_command(&self, mut command: Value) -> anyhow::Result<()> {
        let app = self.app()?;
        let media_session = self
            .status()
            .media_session_id
            .ok_or_else(|| anyhow!("nothing is playing on the device"))?;
        command["mediaSessionId"] = json!(media_session);
        let reply = self
            .channel
            .request(&app.transport_id, NS_MEDIA, command)
            .await?;
        match reply.kind() {
            "MEDIA_STATUS" => {
                self.status
                    .send_modify(|status| apply_media_status(status, &reply.payload));
                Ok(())
            }
            other => bail!("the device refused ({})", describe(other, &reply)),
        }
    }

    pub async fn play(&self) -> anyhow::Result<()> {
        self.media_command(json!({ "type": "PLAY" })).await
    }

    pub async fn pause(&self) -> anyhow::Result<()> {
        self.media_command(json!({ "type": "PAUSE" })).await
    }

    pub async fn seek(&self, secs: f64) -> anyhow::Result<()> {
        self.media_command(json!({ "type": "SEEK", "currentTime": secs.max(0.0) }))
            .await
    }

    /// Shows the subtitle side tracks with these ids (none: no subtitles).
    pub async fn set_tracks(&self, ids: &[i64]) -> anyhow::Result<()> {
        self.media_command(json!({ "type": "EDIT_TRACKS_INFO", "activeTrackIds": ids }))
            .await
    }

    /// Asks for a fresh status, e.g. to correct the playing position.
    pub fn refresh(&self) {
        if let Ok(app) = self.app() {
            let _ = self.channel.send(
                &app.transport_id,
                NS_MEDIA,
                &json!({ "type": "GET_STATUS", "requestId": 0 }),
            );
        }
    }

    /// Stops playback and closes the receiver app, so the device goes back
    /// to its home screen.
    pub async fn stop(&self) -> anyhow::Result<()> {
        let app = self.app.lock().unwrap().take();
        if let Some(app) = app {
            self.channel
                .request(
                    PLATFORM_ID,
                    NS_RECEIVER,
                    json!({ "type": "STOP", "sessionId": app.session_id }),
                )
                .await?;
        }
        self.status.send_modify(|s| {
            s.app_running = false;
            s.player_state = PlayerState::Idle;
        });
        Ok(())
    }

    pub fn close(&self) {
        self.channel.close();
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.channel.close();
    }
}

/// The Default Media Receiver in a RECEIVER_STATUS, if it's running.
fn running_app(payload: &Value) -> Option<App> {
    payload["status"]["applications"]
        .as_array()?
        .iter()
        .find(|app| app["appId"].as_str() == Some(DEFAULT_MEDIA_RECEIVER))
        .and_then(|app| {
            Some(App {
                session_id: app["sessionId"].as_str()?.to_string(),
                transport_id: app["transportId"].as_str()?.to_string(),
            })
        })
}

fn describe(kind: &str, reply: &Incoming) -> String {
    match reply.payload["reason"].as_str() {
        Some(reason) => format!("{kind}: {reason}"),
        None => kind.to_string(),
    }
}

/// Keeps `status` up to date from the device's messages.
async fn follow(
    receiver: std::sync::Weak<Receiver>,
    mut messages: tokio::sync::broadcast::Receiver<Incoming>,
) {
    loop {
        let message = match messages.recv().await {
            Ok(message) => message,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
        };
        let Some(receiver) = receiver.upgrade() else {
            break;
        };
        let app = receiver.app.lock().unwrap().clone();
        match (message.namespace.as_str(), message.kind()) {
            (NS_MEDIA, "MEDIA_STATUS") => {
                receiver
                    .status
                    .send_modify(|status| apply_media_status(status, &message.payload));
            }
            // Replies to this sender's own requests (launching, stopping)
            // are for the request: an old one, such as the status asked
            // for just before launching, would undo the launch here.
            // Changes on the device come with request id 0.
            (NS_RECEIVER, "RECEIVER_STATUS")
                if message
                    .payload
                    .get("requestId")
                    .and_then(Value::as_i64)
                    .is_some_and(|id| id != 0) => {}
            (NS_RECEIVER, "RECEIVER_STATUS") => {
                let ours = app.as_ref().is_some_and(|app| {
                    running_app(&message.payload).is_some_and(|r| r.session_id == app.session_id)
                });
                if app.is_some() && !ours {
                    // Another app took over the device, or someone stopped ours.
                    *receiver.app.lock().unwrap() = None;
                    receiver.status.send_modify(|s| {
                        s.app_running = false;
                        s.player_state = PlayerState::Idle;
                    });
                }
            }
            (NS_CONNECTION, "CLOSE") => {
                let from_app = app
                    .as_ref()
                    .is_some_and(|a| a.transport_id == message.source);
                if message.source == PLATFORM_ID {
                    receiver.status.send_modify(|s| {
                        s.connected = false;
                        s.app_running = false;
                        s.player_state = PlayerState::Idle;
                    });
                    break;
                } else if from_app {
                    *receiver.app.lock().unwrap() = None;
                    receiver.status.send_modify(|s| {
                        s.app_running = false;
                        s.player_state = PlayerState::Idle;
                    });
                }
            }
            _ => {}
        }
    }
}

fn apply_media_status(status: &mut MediaStatus, payload: &Value) {
    let Some(entries) = payload["status"].as_array() else {
        return;
    };
    let Some(entry) = entries.first() else {
        // No media session any more: playback ended or was stopped.
        status.player_state = PlayerState::Idle;
        status.media_session_id = None;
        return;
    };
    status.media_session_id = entry["mediaSessionId"].as_i64().or(status.media_session_id);
    status.player_state = match entry["playerState"].as_str() {
        Some("PLAYING") => PlayerState::Playing,
        Some("PAUSED") => PlayerState::Paused,
        Some("BUFFERING") | Some("LOADING") => PlayerState::Buffering,
        Some("IDLE") => PlayerState::Idle,
        _ => status.player_state,
    };
    status.idle_reason = match status.player_state {
        PlayerState::Idle => entry["idleReason"].as_str().map(str::to_string),
        _ => None,
    };
    if let Some(time) = entry["currentTime"].as_f64() {
        status.current_time = time;
        status.reported_at = Instant::now();
    }
    let media = &entry["media"];
    if let Some(duration) = media["duration"].as_f64().filter(|d| *d > 0.0) {
        status.duration = Some(duration);
    }
    if let Some(id) = media["contentId"].as_str() {
        status.content_id = Some(id.to_string());
    }
    if let Some(ids) = entry["activeTrackIds"].as_array() {
        status.active_track_ids = ids.iter().filter_map(Value::as_i64).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_media_status() {
        let mut status = MediaStatus::default();
        apply_media_status(
            &mut status,
            &json!({"type": "MEDIA_STATUS", "status": [{
                "mediaSessionId": 3, "playerState": "PLAYING", "currentTime": 12.5,
                "media": {"contentId": "http://x/a", "duration": 100.0},
                "activeTrackIds": [2]
            }]}),
        );
        assert_eq!(status.media_session_id, Some(3));
        assert_eq!(status.player_state, PlayerState::Playing);
        assert_eq!(status.duration, Some(100.0));
        assert_eq!(status.active_track_ids, vec![2]);
        assert!(status.position() >= 12.5);

        // Updates leave out the media; what's known stays.
        apply_media_status(
            &mut status,
            &json!({"status": [{"mediaSessionId": 3, "playerState": "IDLE", "idleReason": "FINISHED", "currentTime": 99.0}]}),
        );
        assert_eq!(status.player_state, PlayerState::Idle);
        assert_eq!(status.idle_reason.as_deref(), Some("FINISHED"));
        assert_eq!(status.duration, Some(100.0));
        assert_eq!(status.position(), 99.0);

        apply_media_status(&mut status, &json!({"status": []}));
        assert_eq!(status.media_session_id, None);
        assert_eq!(status.idle_reason.as_deref(), Some("FINISHED"));
    }

    #[test]
    fn finds_the_media_receiver() {
        let payload = json!({"status": {"applications": [
            {"appId": "E8C28D3C", "sessionId": "a", "transportId": "t-a"},
            {"appId": "CC1AD845", "sessionId": "b", "transportId": "t-b"}
        ]}});
        let app = running_app(&payload).unwrap();
        assert_eq!(
            (app.session_id.as_str(), app.transport_id.as_str()),
            ("b", "t-b")
        );
        assert!(running_app(&json!({"status": {}})).is_none());
    }
}
