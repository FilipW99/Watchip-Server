//! Casting to Chromecasts (and TVs with Chromecast built in).
//!
//! The server does the casting, not the browser: it finds devices with
//! multicast DNS (or at addresses added under Settings), talks to them with
//! the Cast protocol, and has Google's Default Media Receiver play a
//! Watchip stream. The device fetches the stream from Watchip itself
//! through the same capability URLs a browser uses, so this works from any
//! client, over plain http, and keeps going when the phone that started it
//! locks or leaves the player.

pub mod channel;
pub mod discovery;
pub mod protocol;
pub mod receiver;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use crate::auth::AuthUser;
use crate::playback::decision::ClientCapabilities;
use discovery::Discovery;
use receiver::Receiver;

/// The port Cast devices listen on.
pub const CAST_PORT: u16 = 8009;

/// A device to cast to.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Device {
    /// Stable id: the device's own id when found on the network.
    pub id: String,
    pub name: String,
    /// e.g. "Chromecast", "Google TV Streamer", or a TV's model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// host:port
    pub address: String,
    /// Added by address under Settings rather than found on the network.
    pub manual: bool,
}

/// A device added by address under Settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManualDevice {
    /// host or host:port, as entered (checked with `parse_address`).
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl ManualDevice {
    pub fn device(&self) -> Device {
        let address = parse_address(&self.address).unwrap_or_else(|_| self.address.clone());
        Device {
            id: address_id(&address),
            name: self
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| format!("Chromecast at {}", self.address)),
            model: None,
            address,
            manual: true,
        }
    }
}

/// An id for a device known only by its address.
pub fn address_id(address: &str) -> String {
    let hash = Sha256::digest(address.as_bytes());
    format!("addr{}", &hex::encode(hash)[..16])
}

/// Checks an address typed under Settings and gives it as host:port, with
/// the Cast port when none was given.
pub fn parse_address(input: &str) -> Result<String, String> {
    let input = input.trim();
    let invalid = || format!("{input:?} isn't an address like 192.168.1.20 or tv.local");
    if input.is_empty() || input.len() > 253 || input.contains('/') || input.contains('@') {
        return Err(invalid());
    }
    if let Ok(ip) = input.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, CAST_PORT).to_string());
    }
    if let Ok(addr) = input.parse::<SocketAddr>() {
        return Ok(addr.to_string());
    }
    let (host, port) = match input.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().map_err(|_| invalid())?),
        None => (input, CAST_PORT),
    };
    let valid_host = !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    if !valid_host || port == 0 {
        return Err(invalid());
    }
    Ok(format!("{}:{port}", host.to_ascii_lowercase()))
}

/// What the Default Media Receiver plays on every Chromecast, including
/// the first ones: H.264 (or VP8) up to 1080p in MP4 or WebM, or H.264 and
/// AAC in an HLS stream of MPEG-TS segments (Cast doesn't take HEVC in
/// MPEG-TS). Newer devices play more, but don't say which they are.
pub fn capabilities() -> ClientCapabilities {
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    ClientCapabilities {
        containers: list(&["mp4", "webm"]),
        video_codecs: list(&["h264", "vp8"]),
        audio_codecs: list(&["aac", "mp3", "opus", "vorbis", "flac"]),
        h264_10bit: false,
        max_width: Some(1920),
        max_height: Some(1080),
        hls_video_codecs: Some(list(&["h264"])),
        hls_audio_codecs: Some(list(&["aac"])),
    }
}

/// The address the device should fetch streams from: `configured`
/// (`[cast] server_url`), else the address the browser used if another
/// device can reach it (not localhost), else Watchip's own address on the
/// connection to the device.
pub fn server_url(
    configured: Option<&str>,
    browser_origin: Option<&str>,
    local: SocketAddr,
    port: u16,
) -> String {
    if let Some(url) = configured
        .map(|u| u.trim().trim_end_matches('/'))
        .filter(|u| !u.is_empty())
    {
        return url.to_string();
    }
    if let Some(origin) = browser_origin.and_then(reachable_origin) {
        return origin;
    }
    format!("http://{}", SocketAddr::new(local.ip(), port))
}

/// `origin` as scheme://host[:port] when it's an http(s) origin that isn't
/// this computer only.
fn reachable_origin(origin: &str) -> Option<String> {
    let url = reqwest::Url::parse(origin.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let local_only = match host.parse::<IpAddr>() {
        Ok(ip) => ip.is_loopback() || ip.is_unspecified(),
        Err(_) => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
    };
    if local_only {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

/// One subtitle side track for the device.
#[derive(Debug, Clone)]
pub struct TextTrack {
    pub cast_id: i64,
    /// Watchip's id for the track.
    pub track_id: String,
    pub url: String,
    /// BCP 47 language, where known.
    pub language: Option<String>,
    pub name: String,
    pub hearing_impaired: bool,
}

/// The parts of a Cast `MediaInformation` Watchip fills in.
#[derive(Debug, Clone)]
pub struct Media {
    pub url: String,
    pub hls: bool,
    /// For direct play: the file's container.
    pub container: Option<String>,
    pub duration: Option<f64>,
    pub metadata: Metadata,
    pub tracks: Vec<TextTrack>,
}

#[derive(Debug, Clone, Default)]
pub struct Metadata {
    pub title: String,
    /// For episodes.
    pub series_title: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
    pub year: Option<i64>,
    pub release_date: Option<String>,
    pub images: Vec<String>,
}

impl Media {
    pub fn information(&self) -> Value {
        let content_type = if self.hls {
            "application/x-mpegURL"
        } else {
            match self.container.as_deref() {
                Some("webm") => "video/webm",
                _ => "video/mp4",
            }
        };
        let meta = &self.metadata;
        let images: Vec<Value> = meta
            .images
            .iter()
            .map(|url| json!({ "url": url }))
            .collect();
        let metadata = match &meta.series_title {
            Some(series) => json!({
                "metadataType": 2, // TV_SHOW
                "seriesTitle": series,
                "title": meta.title,
                "season": meta.season,
                "episode": meta.episode,
                "originalAirDate": meta.release_date,
                "images": images,
            }),
            None => json!({
                "metadataType": 1, // MOVIE
                "title": meta.title,
                "subtitle": meta.year.map(|y| y.to_string()),
                "releaseDate": meta.release_date,
                "images": images,
            }),
        };
        let mut info = json!({
            "contentId": self.url,
            "contentUrl": self.url,
            "contentType": content_type,
            "streamType": "BUFFERED",
            "metadata": strip_nulls(metadata),
        });
        if let Some(duration) = self.duration.filter(|d| *d > 0.0) {
            info["duration"] = json!(duration);
        }
        if self.hls {
            // Watchip's segments are MPEG-TS with H.264.
            info["hlsSegmentFormat"] = json!("ts");
            info["hlsVideoSegmentFormat"] = json!("mpeg2_ts");
        }
        if !self.tracks.is_empty() {
            info["tracks"] = Value::Array(
                self.tracks
                    .iter()
                    .map(|t| {
                        strip_nulls(json!({
                            "trackId": t.cast_id,
                            "type": "TEXT",
                            "subtype": if t.hearing_impaired { "CAPTIONS" } else { "SUBTITLES" },
                            "trackContentId": t.url,
                            "trackContentType": "text/vtt",
                            "name": t.name,
                            "language": t.language,
                        }))
                    })
                    .collect(),
            );
            // Like the web client draws them: white with a shadow.
            info["textTrackStyle"] = json!({
                "backgroundColor": "#00000000",
                "foregroundColor": "#FFFFFFFF",
                "edgeType": "DROP_SHADOW",
                "edgeColor": "#000000CC",
                "fontScale": 1.0,
            });
        }
        info
    }
}

fn strip_nulls(mut value: Value) -> Value {
    if let Value::Object(map) = &mut value {
        map.retain(|_, v| !v.is_null());
    }
    value
}

/// How a cast ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The video played to the end.
    Finished,
    /// Stopped from Watchip.
    Stopped,
    /// Stopped or taken over on the device or from another app; the
    /// message says what happened.
    Interrupted(String),
    Failed(String),
}

/// Something playing (or played) on a device.
pub struct ActiveCast {
    pub device: Device,
    pub receiver: Arc<Receiver>,
    /// Who cast it: their watch progress is saved.
    pub user: AuthUser,
    pub item_id: i64,
    pub state: Mutex<CastState>,
}

/// What's loaded on the device; replaced when the cast is reloaded (another
/// audio track, burned-in subtitles, or encoding after the device failed
/// on the original).
pub struct CastState {
    /// The playback session's description, as the play API returns it.
    pub play: Value,
    /// The playback session the device streams from.
    pub session_id: String,
    pub file_id: i64,
    pub audio_stream: Option<i64>,
    pub subtitle: Option<String>,
    /// Subtitle tracks loaded with the media, by Watchip track id.
    pub tracks: Vec<TextTrack>,
    /// The stream is fully encoded (nothing copied), so there's nothing
    /// simpler to fall back to.
    pub encoded: bool,
    /// Encoding was asked for after the device failed on something simpler.
    pub forced: bool,
    pub server_url: String,
    /// The device's id for the loaded media; status for another one means
    /// something else was loaded.
    pub media_session_id: Option<i64>,
    pub loaded_at: Instant,
    /// Set while a reload is under way, when the device's status says
    /// nothing about how the cast is doing.
    pub reloading: bool,
    pub ended: Option<Ended>,
    /// Last known position and when progress was last saved.
    pub position: f64,
    pub duration: Option<f64>,
    pub saved_at: Instant,
}

/// Open connections to devices, reused between casts, and what's being cast.
#[derive(Default)]
pub struct CastManager {
    pub discovery: Arc<Discovery>,
    receivers: tokio::sync::Mutex<HashMap<String, Arc<Receiver>>>,
    /// By device id. Kept a while after a cast ends, so clients see how.
    casts: Mutex<HashMap<String, Arc<ActiveCast>>>,
    /// One cast starts or reloads at a time.
    pub start_lock: tokio::sync::Mutex<()>,
}

impl CastManager {
    /// A connection to `device`, opened if there's none.
    pub async fn receiver(&self, device: &Device) -> anyhow::Result<Arc<Receiver>> {
        let mut receivers = self.receivers.lock().await;
        if let Some(receiver) = receivers.get(&device.id)
            && receiver.is_connected()
        {
            return Ok(receiver.clone());
        }
        let addr = tokio::net::lookup_host(&device.address)
            .await
            .with_context(|| format!("looking up {}", device.address))?
            .next()
            .ok_or_else(|| anyhow!("{} has no address", device.address))?;
        let receiver = Receiver::connect(addr)
            .await
            .with_context(|| format!("couldn't connect to {} ({})", device.name, device.address))?;
        receivers.insert(device.id.clone(), receiver.clone());
        Ok(receiver)
    }

    /// Closes the connection to a device.
    pub async fn disconnect(&self, device_id: &str) {
        if let Some(receiver) = self.receivers.lock().await.remove(device_id) {
            receiver.close();
        }
    }

    pub fn cast(&self, device_id: &str) -> Option<Arc<ActiveCast>> {
        self.casts.lock().unwrap().get(device_id).cloned()
    }

    pub fn casts(&self) -> Vec<Arc<ActiveCast>> {
        self.casts.lock().unwrap().values().cloned().collect()
    }

    /// Makes `cast` the one on its device; returns the one it replaces.
    pub fn set_cast(&self, cast: Arc<ActiveCast>) -> Option<Arc<ActiveCast>> {
        self.casts
            .lock()
            .unwrap()
            .insert(cast.device.id.clone(), cast)
    }

    /// Whether `cast` is still the one on its device.
    pub fn is_current(&self, cast: &Arc<ActiveCast>) -> bool {
        self.casts
            .lock()
            .unwrap()
            .get(&cast.device.id)
            .is_some_and(|current| Arc::ptr_eq(current, cast))
    }

    /// Forgets `cast` if it's still the one on its device.
    pub fn remove_cast(&self, cast: &Arc<ActiveCast>) {
        let mut casts = self.casts.lock().unwrap();
        if casts
            .get(&cast.device.id)
            .is_some_and(|current| Arc::ptr_eq(current, cast))
        {
            casts.remove(&cast.device.id);
        }
    }

    pub fn shutdown(&self) {
        self.discovery.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses() {
        assert_eq!(parse_address("192.168.1.20").unwrap(), "192.168.1.20:8009");
        assert_eq!(parse_address(" 10.0.0.5:8010 ").unwrap(), "10.0.0.5:8010");
        assert_eq!(
            parse_address("Living-Room.local").unwrap(),
            "living-room.local:8009"
        );
        assert_eq!(parse_address("fe80::1").unwrap(), "[fe80::1]:8009");
        assert_eq!(parse_address("[fe80::1]:9000").unwrap(), "[fe80::1]:9000");
        for bad in ["", "http://tv", "tv:port", "a..b", "tv:0", "user@tv"] {
            assert!(parse_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn picks_a_reachable_server_url() {
        let local: SocketAddr = "192.168.1.9:51234".parse().unwrap();
        assert_eq!(
            server_url(
                Some("http://nas:8460/"),
                Some("http://tv.lan:8460"),
                local,
                8460
            ),
            "http://nas:8460"
        );
        assert_eq!(
            server_url(None, Some("http://192.168.1.9:8460"), local, 8460),
            "http://192.168.1.9:8460"
        );
        assert_eq!(
            server_url(None, Some("https://watch.example.com"), local, 8460),
            "https://watch.example.com"
        );
        for origin in [
            Some("http://localhost:8460"),
            Some("http://127.0.0.1:8460"),
            Some("http://[::1]:8460"),
            Some("file://"),
            Some("nonsense"),
            None,
        ] {
            assert_eq!(
                server_url(None, origin, local, 8460),
                "http://192.168.1.9:8460"
            );
        }
    }

    #[test]
    fn describes_media() {
        let media = Media {
            url: "http://s/api/play/abc/hls/master.m3u8".into(),
            hls: true,
            container: None,
            duration: Some(3600.0),
            metadata: Metadata {
                title: "Good News About Hell".into(),
                series_title: Some("Severance".into()),
                season: Some(1),
                episode: Some(1),
                images: vec!["http://s/api/images/w780/still.jpg".into()],
                ..Default::default()
            },
            tracks: vec![TextTrack {
                cast_id: 1,
                track_id: "3".into(),
                url: "http://s/api/play/abc/subtitles/3.vtt".into(),
                language: Some("en".into()),
                name: "English".into(),
                hearing_impaired: false,
            }],
        };
        let info = media.information();
        assert_eq!(info["contentType"], "application/x-mpegURL");
        assert_eq!(info["hlsSegmentFormat"], "ts");
        assert_eq!(info["metadata"]["metadataType"], 2);
        assert_eq!(info["metadata"]["seriesTitle"], "Severance");
        assert!(info["metadata"].get("originalAirDate").is_none());
        assert_eq!(info["tracks"][0]["trackContentType"], "text/vtt");
        assert_eq!(info["tracks"][0]["subtype"], "SUBTITLES");

        let movie = Media {
            hls: false,
            container: Some("webm".into()),
            tracks: vec![],
            metadata: Metadata {
                title: "Heat".into(),
                year: Some(1995),
                ..Default::default()
            },
            ..media
        };
        let info = movie.information();
        assert_eq!(info["contentType"], "video/webm");
        assert_eq!(info["metadata"]["metadataType"], 1);
        assert_eq!(info["metadata"]["subtitle"], "1995");
        assert!(info.get("tracks").is_none());
        assert!(info.get("hlsSegmentFormat").is_none());
    }
}
