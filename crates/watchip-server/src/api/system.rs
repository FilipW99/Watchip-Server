//! Server information and status.

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::auth::AdminUser;
use crate::db::users;
use crate::error::ApiResult;
use crate::library::TaskStatus;
use crate::media::ffmpeg::FfmpegInfo;
use crate::playback::SessionSummary;
use crate::state::AppState;

/// What apps check an address with; see `docs/connecting.md`.
#[derive(Serialize)]
pub struct ServerInfo {
    /// Always "watchip": how an app knows it reached a Watchip server.
    product: &'static str,
    /// Stays the same across restarts, updates and address changes.
    id: String,
    name: String,
    version: &'static str,
    /// Raised only for API changes that break existing apps.
    api_version: u32,
    /// True until the first account has been created.
    setup_required: bool,
}

/// Public: lets clients find out what they're talking to before signing in.
pub async fn info(State(state): State<AppState>) -> ApiResult<Json<ServerInfo>> {
    Ok(Json(ServerInfo {
        product: "watchip",
        id: state.server_id.clone(),
        name: state.config.server.name.clone(),
        version: crate::VERSION,
        api_version: crate::API_VERSION,
        setup_required: users::count(&state.db).await? == 0,
    }))
}

#[derive(Serialize)]
pub struct Status {
    version: &'static str,
    data_dir: String,
    ffmpeg: Option<FfmpegInfo>,
    tasks: Vec<TaskStatus>,
    sessions: Vec<SessionSummary>,
}

pub async fn status(State(state): State<AppState>, _admin: AdminUser) -> ApiResult<Json<Status>> {
    Ok(Json(Status {
        version: crate::VERSION,
        data_dir: state.paths.data_dir.to_string_lossy().into_owned(),
        ffmpeg: state.ffmpeg.clone(),
        tasks: state.tasks.all(),
        sessions: state.playback.list(),
    }))
}
