//! Library management and browsing.

use std::path::Path as FsPath;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use super::items::{ItemView, views};
use crate::auth::{AdminUser, AuthUser};
use crate::db::items::{self, SortOrder};
use crate::db::libraries::{self, Library, LibraryKind, SkippedFile};
use crate::error::{ApiError, ApiResult};
use crate::library::watch::FolderWatch;
use crate::library::{self, ScanOptions, TaskStatus};
use crate::state::AppState;

#[derive(Serialize)]
pub struct LibraryView {
    #[serde(flatten)]
    library: Library,
    /// The running scan, if any.
    task: Option<TaskStatus>,
    /// How each folder is watched for changes.
    watch: Vec<FolderWatch>,
    /// Video files the scans found but couldn't place; the list is at
    /// `/api/libraries/{id}/skipped`.
    skipped_files: i64,
}

fn view(state: &AppState, library: Library, skipped_files: i64) -> LibraryView {
    let task = state.tasks.status(library.id);
    let watch = state.watch.status(&library.paths);
    LibraryView {
        library,
        task,
        watch,
        skipped_files,
    }
}

async fn view_one(state: &AppState, library: Library) -> ApiResult<LibraryView> {
    let skipped = libraries::skipped_counts(&state.db).await?;
    let count = skipped.get(&library.id).copied().unwrap_or(0);
    Ok(view(state, library, count))
}

pub async fn list(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> ApiResult<Json<Vec<LibraryView>>> {
    let list = libraries::list(&state.db).await?;
    let skipped = libraries::skipped_counts(&state.db).await?;
    Ok(Json(
        list.into_iter()
            .map(|l| {
                let count = skipped.get(&l.id).copied().unwrap_or(0);
                view(&state, l, count)
            })
            .collect(),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    _auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<LibraryView>> {
    let library = libraries::get(&state.db, id).await?;
    Ok(Json(view_one(&state, library).await?))
}

/// The video files the scans found but couldn't place, and why.
pub async fn skipped(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<SkippedFile>>> {
    libraries::get(&state.db, id).await?;
    Ok(Json(libraries::skipped_files(&state.db, id).await?))
}

#[derive(Deserialize)]
pub struct NewLibrary {
    name: String,
    kind: LibraryKind,
    paths: Vec<String>,
}

fn clean_paths(paths: &[String]) -> ApiResult<Vec<String>> {
    let mut cleaned = Vec::new();
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = FsPath::new(trimmed);
        if !path.is_absolute() {
            return Err(ApiError::bad_request(format!(
                "{trimmed} is not an absolute path"
            )));
        }
        if !path.is_dir() {
            return Err(ApiError::bad_request(format!(
                "{trimmed} is not a folder the server can read"
            )));
        }
        // Store the canonical form so files are matched consistently. dunce
        // avoids Windows' \\?\ prefix, which ffmpeg doesn't understand.
        let canonical = dunce::canonicalize(path)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| trimmed.to_string());
        if !cleaned.contains(&canonical) {
            cleaned.push(canonical);
        }
    }
    if cleaned.is_empty() {
        return Err(ApiError::bad_request("add at least one folder"));
    }
    Ok(cleaned)
}

fn clean_name(name: &str) -> ApiResult<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::bad_request(
            "library name must be 1 to 100 characters",
        ));
    }
    Ok(name.to_string())
}

pub async fn create(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(body): Json<NewLibrary>,
) -> ApiResult<Json<LibraryView>> {
    let name = clean_name(&body.name)?;
    let paths = clean_paths(&body.paths)?;
    let library = libraries::create(&state.db, &name, body.kind, &paths).await?;
    library::start_scan(&state, library.id, ScanOptions::default());
    state.watch.libraries_changed();
    Ok(Json(view(&state, library, 0)))
}

#[derive(Deserialize)]
pub struct LibraryUpdate {
    name: Option<String>,
    paths: Option<Vec<String>>,
}

pub async fn update(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
    Json(body): Json<LibraryUpdate>,
) -> ApiResult<Json<LibraryView>> {
    libraries::get(&state.db, id).await?;
    let name = body.name.as_deref().map(clean_name).transpose()?;
    let paths = body.paths.as_deref().map(clean_paths).transpose()?;
    let library = libraries::update(&state.db, id, name.as_deref(), paths.as_deref()).await?;
    if paths.is_some() {
        library::start_scan(&state, id, ScanOptions::default());
        state.watch.libraries_changed();
    }
    Ok(Json(view_one(&state, library).await?))
}

pub async fn delete(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<serde_json::Value>> {
    if !libraries::delete(&state.db, id).await? {
        return Err(ApiError::NotFound);
    }
    state.watch.libraries_changed();
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
pub struct ScanRequest {
    #[serde(default)]
    refresh_metadata: bool,
}

pub async fn scan(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
    body: Option<Json<ScanRequest>>,
) -> ApiResult<Json<LibraryView>> {
    let library = libraries::get(&state.db, id).await?;
    let request = body.map(|Json(b)| b).unwrap_or_default();
    let started = library::start_scan(
        &state,
        id,
        ScanOptions {
            refresh_metadata: request.refresh_metadata,
            paths: None,
        },
    );
    if !started {
        return Err(ApiError::Conflict("a scan is already running".into()));
    }
    Ok(Json(view_one(&state, library).await?))
}

#[derive(Deserialize)]
pub struct ItemsQuery {
    #[serde(default)]
    sort: SortOrder,
    #[serde(default)]
    offset: i64,
    limit: Option<i64>,
}

#[derive(Serialize)]
pub struct ItemsPage {
    items: Vec<ItemView>,
    total: i64,
    offset: i64,
}

pub async fn items(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Query(query): Query<ItemsQuery>,
) -> ApiResult<Json<ItemsPage>> {
    libraries::get(&state.db, id).await?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let offset = query.offset.max(0);
    let (list, total) = items::list_top_level(&state.db, id, query.sort, offset, limit).await?;
    Ok(Json(ItemsPage {
        items: views(&state, &auth, list).await?,
        total,
        offset,
    }))
}
