//! Watchip: a self-hosted media server.

pub mod announce;
pub mod api;
pub mod auth;
pub mod cast;
pub mod config;
pub mod db;
pub mod error;
pub mod library;
pub mod markers;
pub mod media;
pub mod metadata;
pub mod playback;
pub mod shutdown;
pub mod sign_in_codes;
pub mod state;
pub mod subtitles;
pub mod update;
pub mod util;
pub mod web;

use std::future::IntoFuture;

use anyhow::Context;
use axum::Router;

use config::{Config, Paths};
use shutdown::Outcome;
use state::AppState;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Raised only when an API change would break existing apps; new fields and
/// endpoints don't raise it. Apps read it from `GET /api/server`.
pub const API_VERSION: u32 = 1;

/// Opens the database, finds ffmpeg and builds the shared state.
pub async fn build_state(config: Config) -> anyhow::Result<AppState> {
    let paths = Paths::resolve(&config)?;
    paths.create_dirs()?;
    playback::clean_transcode_root(&paths.transcodes);

    let db = db::connect(&paths.database).await?;
    let server_id = db::settings::server_id(&db).await?;
    let ffmpeg = media::ffmpeg::detect(&config.transcode, &paths.cuda_cache).await;
    match &ffmpeg {
        Some(info) => tracing::info!(
            "using {} (video encoder {})",
            info.version,
            info.video_encoder
        ),
        None => tracing::warn!(
            "ffmpeg/ffprobe not found: media info and transcoding are disabled. \
             Install ffmpeg or set transcode.ffmpeg_path."
        ),
    }
    AppState::new(config, paths, db, server_id, ffmpeg)
}

/// The complete HTTP application: API plus web client.
pub fn app(state: AppState) -> Router {
    let web_dir = state.paths.web_dir.clone();
    api::router(state).merge(web::router(web_dir))
}

/// Runs the server until Ctrl-C, or until an update asks for a restart.
pub async fn serve(config: Config) -> anyhow::Result<Outcome> {
    let bind = config.server.bind;
    let state = build_state(config).await?;
    tracing::info!("data directory: {}", state.paths.data_dir.display());
    match &state.paths.web_dir {
        Some(dir) => tracing::info!("serving web client from {}", dir.display()),
        None => tracing::warn!("web client not found; build it with `npm run build` in web/"),
    }

    playback::spawn_maintenance(
        state.playback.clone(),
        state.config.transcode.idle_timeout_secs,
    );
    media::cuda::spawn_warm_up(state.ffmpeg.as_ref(), &state.paths.transcodes);
    playback::keyframes::spawn_background(&state);
    markers::spawn_background(&state);
    library::watch::spawn(&state);
    library::spawn_periodic_scans(&state);
    subtitles::convert::spawn_cleanup(state.subtitles.clone());
    media::speech::spawn_cleanup(state.speech.clone());
    subtitles::online::auto::spawn_periodic(&state);
    update::spawn_periodic(&state);
    if state.config.cast.enabled {
        state.cast.discovery.start();
    }
    let announcer = if state.config.server.advertise {
        announce::Announcer::start(&state.server_id, &state.config.server.name, bind)
    } else {
        None
    };

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!("Watchip {VERSION} listening on http://{bind}");

    let playback = state.playback.clone();
    let cast = state.cast.clone();
    let db = state.db.clone();
    let shutdown = state.shutdown.clone();
    tokio::spawn({
        let shutdown = shutdown.clone();
        async move {
            shutdown_signal().await;
            tracing::info!("shutting down");
            shutdown.request(Outcome::Stop);
        }
    });
    let server = axum::serve(listener, app(state)).with_graceful_shutdown({
        let shutdown = shutdown.clone();
        async move {
            shutdown.wait().await;
        }
    });
    // Open connections (a video being streamed, say) get a few seconds to
    // finish once a stop is requested.
    tokio::select! {
        result = server.into_future() => result?,
        _ = async {
            shutdown.wait().await;
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        } => tracing::info!("closing connections that were still open"),
    }
    playback.stop_all().await;
    cast.shutdown();
    if let Some(announcer) = announcer {
        announcer.stop();
    }
    // Closing the last connection lets SQLite checkpoint and remove the
    // write-ahead log.
    if tokio::time::timeout(std::time::Duration::from_secs(5), db.close())
        .await
        .is_err()
    {
        tracing::warn!("the database was still busy at shutdown");
    }
    Ok(shutdown.wait().await)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
