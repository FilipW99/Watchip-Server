//! Folder browser for picking library folders (admins only).

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};

use crate::auth::AdminUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct BrowseQuery {
    path: Option<String>,
}

#[derive(Serialize)]
pub struct Entry {
    name: String,
    path: String,
}

#[derive(Serialize)]
pub struct Listing {
    /// The folder listed, or None for the list of starting points.
    path: Option<String>,
    parent: Option<String>,
    entries: Vec<Entry>,
}

pub async fn browse(
    State(_state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<BrowseQuery>,
) -> ApiResult<Json<Listing>> {
    let Some(raw) = query.path.filter(|p| !p.trim().is_empty()) else {
        return Ok(Json(Listing {
            path: None,
            parent: None,
            entries: roots(),
        }));
    };
    let path = PathBuf::from(raw.trim());
    if !path.is_absolute() {
        return Err(ApiError::bad_request("path must be absolute"));
    }
    let listing = tokio::task::spawn_blocking(move || list_dir(&path))
        .await
        .map_err(|err| anyhow::anyhow!("listing folder: {err}"))??;
    Ok(Json(listing))
}

fn list_dir(path: &Path) -> ApiResult<Listing> {
    let read = std::fs::read_dir(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => ApiError::NotFound,
        std::io::ErrorKind::PermissionDenied => {
            ApiError::bad_request("the server can't read that folder")
        }
        _ => ApiError::Internal(err.into()),
    })?;
    let mut entries: Vec<Entry> = read
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.') && !name.starts_with('$')).then(|| Entry {
                path: e.path().to_string_lossy().into_owned(),
                name,
            })
        })
        .collect();
    entries.sort_by_key(|e| e.name.to_lowercase());
    Ok(Listing {
        path: Some(path.to_string_lossy().into_owned()),
        parent: path.parent().map(|p| p.to_string_lossy().into_owned()),
        entries,
    })
}

/// Useful starting points: the home folder, mounted volumes and drives.
fn roots() -> Vec<Entry> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = directories::UserDirs::new() {
        candidates.push(home.home_dir().to_path_buf());
        if let Some(videos) = home.video_dir() {
            candidates.push(videos.to_path_buf());
        }
    }
    if cfg!(windows) {
        for letter in b'A'..=b'Z' {
            candidates.push(PathBuf::from(format!("{}:\\", letter as char)));
        }
    } else {
        for dir in ["/Volumes", "/mnt", "/media", "/srv", "/data", "/"] {
            candidates.push(PathBuf::from(dir));
        }
    }
    candidates
        .into_iter()
        .filter(|p| p.is_dir())
        .map(|p| Entry {
            name: p.to_string_lossy().into_owned(),
            path: p.to_string_lossy().into_owned(),
        })
        .collect()
}
