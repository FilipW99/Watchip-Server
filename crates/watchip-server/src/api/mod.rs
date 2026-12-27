//! The JSON API under `/api`.

mod auth;
mod cast;
mod fs;
mod images;
mod items;
mod libraries;
pub(crate) mod playback;
mod settings;
mod subtitle_timing;
mod subtitles;
mod system;
mod update;
mod users;

use axum::Router;
use axum::routing::{delete, get, post, put};
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::state::AppState;

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/server", get(system::info))
        .route("/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/code", post(auth::create_code))
        .route("/auth/code/poll", post(auth::poll_code))
        .route("/auth/code/approve", post(auth::approve_code))
        .route("/auth/me", get(auth::me))
        .route(
            "/auth/me/preferences",
            get(auth::preferences).put(auth::set_preferences),
        )
        .route("/users", get(users::list).post(users::create))
        .route("/users/{id}", delete(users::delete))
        .route("/users/{id}/password", put(users::set_password))
        .route("/settings", get(settings::get).put(settings::update))
        .route("/system/status", get(system::status))
        .route(
            "/system/update",
            get(update::status).put(update::change_settings),
        )
        .route("/system/update/check", post(update::check))
        .route("/system/update/install", post(update::install))
        .route("/fs", get(fs::browse))
        .route("/libraries", get(libraries::list).post(libraries::create))
        .route(
            "/libraries/{id}",
            get(libraries::get)
                .patch(libraries::update)
                .delete(libraries::delete),
        )
        .route("/libraries/{id}/scan", post(libraries::scan))
        .route("/libraries/{id}/skipped", get(libraries::skipped))
        .route("/libraries/{id}/items", get(libraries::items))
        .route("/home", get(items::home))
        .route("/search", get(items::search))
        .route("/metadata/search", get(items::metadata_search))
        .route("/items/{id}", get(items::get))
        .route("/items/{id}/children", get(items::children))
        .route("/items/{id}/progress", post(items::progress))
        .route("/items/{id}/watched", put(items::set_watched))
        .route("/items/{id}/match", put(items::set_match))
        .route("/items/{id}/play", post(playback::start))
        .route(
            "/items/{id}/subtitles/online",
            get(subtitles::search).post(subtitles::download),
        )
        .route("/items/{id}/subtitles/sync", post(subtitle_timing::sync))
        .route(
            "/items/{id}/subtitles/timing",
            put(subtitle_timing::set_timing),
        )
        .route("/play/{session}", delete(playback::stop))
        .route("/play/{session}/stream", get(playback::stream))
        .route(
            "/play/{session}/hls/master.m3u8",
            get(playback::master_playlist),
        )
        .route(
            "/play/{session}/hls/main.m3u8",
            get(playback::media_playlist),
        )
        .route("/play/{session}/hls/{segment}", get(playback::segment))
        .route("/play/{session}/subtitles/{track}", get(playback::subtitle))
        .route("/cast/devices", get(cast::devices))
        .route("/cast/devices/{id}", get(cast::status))
        .route("/cast/devices/{id}/play", post(cast::play))
        .route("/cast/devices/{id}/control", post(cast::control))
        .route("/cast/devices/{id}/subtitle", put(cast::set_subtitle))
        .route("/images/{size}/{file}", get(images::get))
        .fallback(|| async { ApiError::NotFound })
        .with_state(state);

    // CORS lets the TV apps (loaded from the device, not from this server)
    // call the API. Auth uses bearer tokens, never cookies. Private network
    // access lets browsers that ask first reach a server on the home network
    // from a page that isn't.
    Router::new()
        .nest("/api", api)
        .layer(CorsLayer::permissive().allow_private_network(true))
        .layer(TraceLayer::new_for_http())
}
