//! Shared application state handed to every request handler.

use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;

use crate::cast::CastManager;
use crate::config::{Config, Paths};
use crate::library::LibraryTasks;
use crate::library::watch::LibraryWatch;
use crate::media::ffmpeg::FfmpegInfo;
use crate::media::speech::SpeechCache;
use crate::playback::PlaybackManager;
use crate::playback::keyframes::KeyframeScans;
use crate::shutdown::Shutdown;
use crate::sign_in_codes::SignInCodes;
use crate::subtitles::convert::SubtitleCache;
use crate::subtitles::online::OnlineState;
use crate::update::Updater;

#[derive(Clone)]
pub struct AppState(Arc<AppInner>);

pub struct AppInner {
    pub config: Config,
    pub paths: Paths,
    pub db: SqlitePool,
    /// Identifies this server to apps across restarts and address changes.
    pub server_id: String,
    pub http: reqwest::Client,
    pub ffmpeg: Option<FfmpegInfo>,
    pub tasks: LibraryTasks,
    pub watch: LibraryWatch,
    pub playback: Arc<PlaybackManager>,
    pub keyframe_scans: KeyframeScans,
    pub subtitles: Arc<SubtitleCache>,
    pub speech: Arc<SpeechCache>,
    pub online: OnlineState,
    pub updater: Arc<Updater>,
    pub cast: Arc<CastManager>,
    /// Codes TVs show to be signed in from another device.
    pub sign_in_codes: SignInCodes,
    pub shutdown: Shutdown,
}

impl Deref for AppState {
    type Target = AppInner;

    fn deref(&self) -> &AppInner {
        &self.0
    }
}

impl AppState {
    pub fn new(
        config: Config,
        paths: Paths,
        db: SqlitePool,
        server_id: String,
        ffmpeg: Option<FfmpegInfo>,
    ) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Watchip/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        let playback = Arc::new(PlaybackManager::new(paths.transcodes.clone()));
        let subtitles = Arc::new(SubtitleCache::new(paths.subtitle_cache.clone()));
        let speech = Arc::new(SpeechCache::new(paths.speech_cache.clone()));
        let updater = Arc::new(Updater::detect(&config.updates, paths.web_dir.as_deref()));
        Ok(Self(Arc::new(AppInner {
            config,
            paths,
            db,
            server_id,
            http,
            ffmpeg,
            tasks: LibraryTasks::default(),
            watch: LibraryWatch::default(),
            playback,
            keyframe_scans: KeyframeScans::default(),
            subtitles,
            speech,
            online: OnlineState::default(),
            updater,
            cast: Arc::new(CastManager::default()),
            sign_in_codes: SignInCodes::default(),
            shutdown: Shutdown::default(),
        })))
    }

    /// Replaces the updater; for tests, right after `build_state`.
    pub fn with_updater(self, updater: Updater) -> Self {
        let mut inner =
            Arc::into_inner(self.0).expect("with_updater needs the only copy of the state");
        inner.updater = Arc::new(updater);
        Self(Arc::new(inner))
    }
}
