//! Server configuration.
//!
//! Values are layered: built-in defaults, then an optional TOML file, then
//! environment variables and command-line flags (handled in `main.rs`).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    pub metadata: MetadataConfig,
    pub transcode: TranscodeConfig,
    pub scanner: ScannerConfig,
    pub subtitles: SubtitlesConfig,
    pub updates: UpdatesConfig,
    pub cast: CastConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Address and port to listen on.
    pub bind: SocketAddr,
    /// Where the database, caches and transcodes live. Defaults to the
    /// platform's application data directory.
    pub data_dir: Option<PathBuf>,
    /// Directory containing the built web client (`web/dist`). When unset,
    /// the server looks next to the executable and in the working directory.
    pub web_dir: Option<PathBuf>,
    /// Friendly name shown to clients.
    pub name: String,
    /// Announce the server on the local network (DNS-SD `_watchip._tcp`),
    /// so apps list it without typing an address.
    pub advertise: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 8460)),
            data_dir: None,
            web_dir: None,
            name: "Watchip".to_string(),
            advertise: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetadataConfig {
    /// TMDB API key (v3) or Read Access Token (v4). When set here it takes
    /// precedence over the key saved from the web client.
    pub tmdb_api_key: Option<String>,
    /// Language for titles and overviews, e.g. "en-US" or "sv-SE".
    pub language: String,
    /// Base URL of the TMDB API. Only changed for testing.
    pub tmdb_api_url: String,
    /// Base URL of the TMDB image CDN. Only changed for testing.
    pub tmdb_image_url: String,
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            tmdb_api_key: None,
            language: "en-US".to_string(),
            tmdb_api_url: "https://api.themoviedb.org/3".to_string(),
            tmdb_image_url: "https://image.tmdb.org/t/p".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TranscodeConfig {
    /// Path to ffmpeg. Found on PATH when unset.
    pub ffmpeg_path: Option<PathBuf>,
    /// Path to ffprobe. Found next to ffmpeg or on PATH when unset.
    pub ffprobe_path: Option<PathBuf>,
    /// H.264 encoder: "libx264" (software), "h264_videotoolbox" (macOS),
    /// "h264_nvenc" (NVIDIA), "h264_qsv" (Intel) or "auto".
    pub video_encoder: String,
    /// With h264_nvenc, also decode, scale and convert HDR on the card.
    pub hardware_decoding: HardwareDecoding,
    /// Copy video the client can play into the stream as it is, when only
    /// the container or the audio needs converting.
    pub remux: bool,
    /// Read files without a seek index (MPEG-TS, AVI) through in the
    /// background, while nobody is watching, to find their keyframes, so
    /// that their video can be copied from the first playback on.
    pub scan_keyframes: bool,
    /// x264 speed preset when using libx264.
    pub x264_preset: String,
    /// x264 constant rate factor when using libx264 (lower is better quality).
    pub x264_crf: u8,
    /// Videos wider than this are scaled down when transcoding.
    pub max_width: u32,
    /// Cap on the transcoded video bitrate.
    pub max_video_bitrate_kbps: u32,
    /// AAC bitrate for transcoded audio.
    pub audio_bitrate_kbps: u32,
    /// Length of each HLS segment.
    pub segment_seconds: u32,
    /// Stop an ffmpeg process when its segments haven't been requested for
    /// this long.
    pub idle_timeout_secs: u64,
    /// Where transcoded segments are written. Defaults to
    /// `<data_dir>/transcodes`.
    pub temp_dir: Option<PathBuf>,
}

impl Default for TranscodeConfig {
    fn default() -> Self {
        Self {
            ffmpeg_path: None,
            ffprobe_path: None,
            video_encoder: "auto".to_string(),
            hardware_decoding: HardwareDecoding::Auto,
            remux: true,
            scan_keyframes: true,
            x264_preset: "veryfast".to_string(),
            x264_crf: 21,
            max_width: 1920,
            max_video_bitrate_kbps: 10_000,
            audio_bitrate_kbps: 192,
            segment_seconds: 6,
            idle_timeout_secs: 60,
            temp_dir: None,
        }
    }
}

/// Whether video is decoded on the graphics card while transcoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HardwareDecoding {
    /// When the encoder, ffmpeg and the video's format allow it.
    #[default]
    Auto,
    Off,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScannerConfig {
    /// Have the operating system report changes in library folders, and
    /// scan just what changed.
    pub watch: bool,
    /// Look for changes in folders on network shares (and others whose
    /// changes aren't reported) this often, in seconds. 0 turns it off.
    pub poll_seconds: u64,
    /// Look for changes that way in every library folder, not only on
    /// network shares.
    pub poll_all: bool,
    /// A changed file is scanned once it has been left alone this long
    /// (seconds), so files being copied aren't read half-written.
    pub settle_seconds: u64,
    /// Rescan all libraries completely this often. 0 disables periodic
    /// scans (libraries are still scanned at start-up while watching).
    pub interval_minutes: u64,
    /// How many files are probed with ffprobe at the same time.
    pub probe_concurrency: usize,
    /// Find the intros and end credits of episodes in the background, while
    /// nobody is watching: by chapter names, by the music a show's episodes
    /// share, and by the picture. Players then offer to skip the intro and
    /// show the next episode when the credits start.
    pub detect_intros_and_credits: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SubtitlesConfig {
    /// OpenSubtitles.com API key. Release builds include Watchip's own key;
    /// set this only when building from source.
    pub opensubtitles_api_key: Option<String>,
    /// SubDL API key. Release builds include one; a key entered under
    /// Settings takes precedence.
    pub subdl_api_key: Option<String>,
    /// Look for missing subtitles this often (hours), besides after every
    /// library scan. 0 only searches after scans.
    pub search_interval_hours: u64,
    /// Sync subtitle files (downloaded ones and those next to the video) to
    /// the speech in the video the first time they're shown.
    pub sync_automatically: bool,
    /// Base URL of the OpenSubtitles.com API. Only changed for testing.
    pub opensubtitles_api_url: String,
    /// Base URL of the SubDL API. Only changed for testing.
    pub subdl_api_url: String,
    /// Where SubDL files are downloaded from. Only changed for testing.
    pub subdl_download_url: String,
}

impl Default for SubtitlesConfig {
    fn default() -> Self {
        Self {
            opensubtitles_api_key: None,
            subdl_api_key: None,
            search_interval_hours: 6,
            sync_automatically: true,
            opensubtitles_api_url: "https://api.opensubtitles.com/api/v1".to_string(),
            subdl_api_url: "https://api.subdl.com/api/v1".to_string(),
            subdl_download_url: "https://dl.subdl.com".to_string(),
        }
    }
}

impl SubtitlesConfig {
    /// The OpenSubtitles API key: the configured one, or the one built in
    /// (from WATCHIP_OPENSUBTITLES_API_KEY, or OPENSUBTITLE_API_KEY, at
    /// build time).
    pub fn opensubtitles_key(&self) -> Option<String> {
        non_empty(self.opensubtitles_api_key.as_deref())
            .or_else(|| non_empty(option_env!("WATCHIP_OPENSUBTITLES_API_KEY")))
            .or_else(|| non_empty(option_env!("OPENSUBTITLE_API_KEY")))
    }

    /// The SubDL API key from the configuration, or the one built in
    /// (from WATCHIP_SUBDL_API_KEY, or SUBDL_KEY, at build time).
    pub fn subdl_key(&self) -> Option<String> {
        non_empty(self.subdl_api_key.as_deref())
            .or_else(|| non_empty(option_env!("WATCHIP_SUBDL_API_KEY")))
            .or_else(|| non_empty(option_env!("SUBDL_KEY")))
    }
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatesConfig {
    /// Ask GitHub for new releases. When false, Watchip never checks, and
    /// checking can't be turned on from the web client.
    pub check: bool,
    /// Base URL of the GitHub API. Only changed for testing.
    pub github_api_url: String,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check: true,
            github_api_url: "https://api.github.com".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CastConfig {
    /// Casting to Chromecasts. When false, Watchip doesn't look for them
    /// on the network and the cast button only offers AirPlay.
    pub enabled: bool,
    /// The address Chromecasts fetch videos from, e.g.
    /// "http://192.168.1.20:8460". By default the address the browser uses,
    /// unless that's localhost; then Watchip's own address on the network.
    pub server_url: Option<String>,
}

impl Default for CastConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            server_url: None,
        }
    }
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            watch: true,
            poll_seconds: 60,
            poll_all: false,
            settle_seconds: 5,
            interval_minutes: 12 * 60,
            probe_concurrency: 4,
            detect_intros_and_credits: true,
        }
    }
}

impl Config {
    /// Reads a TOML configuration file.
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config file {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config file {}", path.display()))
    }
}

/// Resolved filesystem locations used by the server.
#[derive(Debug, Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub database: PathBuf,
    pub image_cache: PathBuf,
    pub subtitle_cache: PathBuf,
    /// Where speech was found in videos, for syncing subtitles.
    pub speech_cache: PathBuf,
    /// Audio fingerprints and picture checks of episodes, for finding their
    /// intros and end credits.
    pub markers_cache: PathBuf,
    /// The NVIDIA driver's compiler cache for CUDA filters.
    pub cuda_cache: PathBuf,
    /// Downloaded subtitles for videos in read-only folders.
    pub downloaded_subtitles: PathBuf,
    pub transcodes: PathBuf,
    /// Database copies made before updates.
    pub backups: PathBuf,
    pub web_dir: Option<PathBuf>,
}

impl Paths {
    pub fn resolve(config: &Config) -> anyhow::Result<Self> {
        let data_dir = match &config.server.data_dir {
            Some(dir) => dir.clone(),
            None => default_data_dir()?,
        };
        let transcodes = config
            .transcode
            .temp_dir
            .clone()
            .unwrap_or_else(|| data_dir.join("transcodes"));
        Ok(Self {
            database: data_dir.join("watchip.db"),
            image_cache: data_dir.join("cache").join("images"),
            subtitle_cache: data_dir.join("cache").join("subtitles"),
            speech_cache: data_dir.join("cache").join("speech"),
            markers_cache: data_dir.join("cache").join("markers"),
            cuda_cache: data_dir.join("cache").join("cuda"),
            downloaded_subtitles: data_dir.join("subtitles"),
            transcodes,
            backups: data_dir.join("backups"),
            web_dir: config.server.web_dir.clone().or_else(find_web_dir),
            data_dir,
        })
    }

    pub fn create_dirs(&self) -> anyhow::Result<()> {
        for dir in [
            &self.data_dir,
            &self.image_cache,
            &self.subtitle_cache,
            &self.downloaded_subtitles,
            &self.transcodes,
        ] {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating directory {}", dir.display()))?;
        }
        Ok(())
    }
}

pub fn default_data_dir() -> anyhow::Result<PathBuf> {
    directories::ProjectDirs::from("", "", "Watchip")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .context("could not determine a data directory; pass --data-dir")
}

/// Looks for a built web client in the usual places.
fn find_web_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("web"));
        // Running from target/{debug,release} inside the repository.
        candidates.push(dir.join("../../web/dist"));
    }
    candidates.push(PathBuf::from("web/dist"));
    candidates
        .into_iter()
        .find(|dir| dir.join("index.html").is_file())
        .and_then(|dir| dunce::canonicalize(dir).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partial_config() {
        let config: Config = toml::from_str(
            r#"
            [server]
            bind = "127.0.0.1:9000"

            [transcode]
            video_encoder = "libx264"
            hardware_decoding = "off"
            "#,
        )
        .unwrap();
        assert_eq!(config.server.bind.port(), 9000);
        assert_eq!(config.transcode.video_encoder, "libx264");
        assert_eq!(config.transcode.hardware_decoding, HardwareDecoding::Off);
        assert_eq!(config.transcode.segment_seconds, 6);
        assert!(config.transcode.remux);
        assert_eq!(config.metadata.language, "en-US");
        assert!(config.updates.check);
        assert!(config.scanner.watch);
        assert_eq!(config.scanner.interval_minutes, 720);
    }

    #[test]
    fn example_config_parses() {
        let example = include_str!("../../../watchip.example.toml");
        let config: Config = toml::from_str(example).unwrap();
        assert_eq!(config.server.bind.port(), 8460);
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<Config>("[server]\nport = 1").is_err());
    }
}
