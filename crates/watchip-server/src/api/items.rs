//! Browsing items, watch progress and fixing metadata matches.

use std::collections::{HashMap, HashSet};
use std::path::Path as FsPath;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use crate::auth::{AdminUser, AuthUser};
use crate::db::items::{self, Item, ItemKind, MediaFile};
use crate::db::libraries::{self, Library};
use crate::db::watch::{self, EpisodeCounts, WatchState};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// An item as clients see it, with the user's progress and, for seasons and
/// episodes, the show it belongs to.
#[derive(Debug, Clone, Serialize)]
pub struct ItemView {
    #[serde(flatten)]
    pub item: Item,
    pub watch: Option<WatchState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes: Option<EpisodeCounts>,
}

/// Adds watch state, show context and episode counts to a list of items.
pub async fn views(state: &AppState, auth: &AuthUser, list: Vec<Item>) -> ApiResult<Vec<ItemView>> {
    let user_id = auth.user.id;
    let ids: Vec<i64> = list.iter().map(|i| i.id).collect();
    let watch = watch::for_items(&state.db, user_id, &ids).await?;

    // Parents (seasons) and grandparents (shows) of seasons and episodes.
    let mut parent_ids: HashSet<i64> = list
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Season | ItemKind::Episode))
        .filter_map(|i| i.parent_id)
        .collect();
    let mut parents: HashMap<i64, Item> = HashMap::new();
    for _ in 0..2 {
        let wanted: Vec<i64> = parent_ids
            .iter()
            .copied()
            .filter(|id| !parents.contains_key(id))
            .collect();
        for parent in items::get_many(&state.db, &wanted).await? {
            if let Some(grandparent) = parent.parent_id {
                parent_ids.insert(grandparent);
            }
            parents.insert(parent.id, parent);
        }
    }

    let container_ids: Vec<i64> = list
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Show | ItemKind::Season))
        .map(|i| i.id)
        .collect();
    let counts = watch::episode_counts(&state.db, user_id, &container_ids).await?;

    Ok(list
        .into_iter()
        .map(|mut item| {
            let show = show_of(&item, &parents);
            if let Some(show) = show {
                if item.poster_path.is_none() {
                    item.poster_path =
                        parent_poster(&item, &parents).or_else(|| show.poster_path.clone());
                }
                if item.backdrop_path.is_none() {
                    item.backdrop_path = show.backdrop_path.clone();
                }
            }
            ItemView {
                watch: watch.get(&item.id).cloned(),
                show_id: show.map(|s| s.id),
                show_title: show.map(|s| s.title.clone()),
                episodes: counts.get(&item.id).copied(),
                item,
            }
        })
        .collect())
}

fn show_of<'a>(item: &Item, parents: &'a HashMap<i64, Item>) -> Option<&'a Item> {
    let parent = parents.get(&item.parent_id?)?;
    match parent.kind {
        ItemKind::Show => Some(parent),
        ItemKind::Season => parents.get(&parent.parent_id?),
        _ => None,
    }
}

/// An episode without artwork borrows its season's poster.
fn parent_poster(item: &Item, parents: &HashMap<i64, Item>) -> Option<String> {
    let parent = parents.get(&item.parent_id?)?;
    (parent.kind == ItemKind::Season)
        .then(|| parent.poster_path.clone())
        .flatten()
}

async fn view_one(state: &AppState, auth: &AuthUser, item: Item) -> ApiResult<ItemView> {
    views(state, auth, vec![item])
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

/// Media files as clients see them. Full paths are only shown to admins.
#[derive(Debug, Clone, Serialize)]
pub struct FileView {
    #[serde(flatten)]
    pub file: MediaFile,
    pub file_name: String,
}

pub fn file_view(mut file: MediaFile, is_admin: bool) -> FileView {
    let file_name = FsPath::new(&file.path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !is_admin {
        file.path = String::new();
    }
    FileView { file, file_name }
}

#[derive(Serialize)]
pub struct ItemDetail {
    #[serde(flatten)]
    item: ItemView,
    files: Vec<FileView>,
    /// Seasons of a show, or episodes of a season.
    children: Vec<ItemView>,
    /// For shows: the episode the Play button should start.
    #[serde(skip_serializing_if = "Option::is_none")]
    on_deck: Option<ItemView>,
    /// For episodes: the one to play after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_episode: Option<ItemView>,
}

pub async fn get(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<ItemDetail>> {
    let item = items::get(&state.db, id).await?;
    let files = match item.kind {
        ItemKind::Movie | ItemKind::Episode => items::files_for_item(&state.db, id)
            .await?
            .into_iter()
            .map(|f| file_view(f, auth.user.is_admin))
            .collect(),
        _ => Vec::new(),
    };
    let children = match item.kind {
        ItemKind::Show | ItemKind::Season => {
            let mut list = items::children(&state.db, id).await?;
            // Specials go last.
            list.sort_by_key(|c| c.season_number == Some(0));
            views(&state, &auth, list).await?
        }
        _ => Vec::new(),
    };
    let on_deck = match item.kind {
        ItemKind::Show => on_deck(&state, &auth, id).await?,
        ItemKind::Season => {
            pick_on_deck(&state, &auth, items::children(&state.db, id).await?).await?
        }
        _ => None,
    };
    let next_episode = match item.kind {
        ItemKind::Episode => match items::next_episode(&state.db, &item).await? {
            Some(next) => Some(view_one(&state, &auth, next).await?),
            None => None,
        },
        _ => None,
    };
    let item = view_one(&state, &auth, item).await?;
    Ok(Json(ItemDetail {
        item,
        files,
        children,
        on_deck,
        next_episode,
    }))
}

/// The episode to continue a show with: one in progress, else the first
/// unwatched one after the last watched, else the first episode.
async fn on_deck(state: &AppState, auth: &AuthUser, show_id: i64) -> ApiResult<Option<ItemView>> {
    let mut seasons = items::children(&state.db, show_id).await?;
    seasons.sort_by_key(|s| s.season_number == Some(0));
    let mut episodes = Vec::new();
    for season in seasons.iter().filter(|s| s.season_number != Some(0)) {
        episodes.extend(items::children(&state.db, season.id).await?);
    }
    if episodes.is_empty() {
        for season in &seasons {
            episodes.extend(items::children(&state.db, season.id).await?);
        }
    }
    pick_on_deck(state, auth, episodes).await
}

async fn pick_on_deck(
    state: &AppState,
    auth: &AuthUser,
    episodes: Vec<Item>,
) -> ApiResult<Option<ItemView>> {
    if episodes.is_empty() {
        return Ok(None);
    }
    let ids: Vec<i64> = episodes.iter().map(|e| e.id).collect();
    let watch = watch::for_items(&state.db, auth.user.id, &ids).await?;

    let in_progress = episodes
        .iter()
        .filter(|e| {
            watch
                .get(&e.id)
                .is_some_and(|w| !w.watched && w.position_secs > 0.0)
        })
        .max_by_key(|e| watch.get(&e.id).map(|w| w.last_watched_at));
    let chosen = match in_progress {
        Some(episode) => episode.clone(),
        None => {
            let last_watched = episodes
                .iter()
                .rposition(|e| watch.get(&e.id).is_some_and(|w| w.watched));
            let start = last_watched.map(|i| i + 1).unwrap_or(0);
            episodes
                .iter()
                .skip(start)
                .find(|e| !watch.get(&e.id).is_some_and(|w| w.watched))
                .unwrap_or(&episodes[0])
                .clone()
        }
    };
    Ok(Some(view_one(state, auth, chosen).await?))
}

pub async fn children(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<ItemView>>> {
    items::get(&state.db, id).await?;
    let list = items::children(&state.db, id).await?;
    Ok(Json(views(&state, &auth, list).await?))
}

#[derive(Serialize)]
pub struct LibraryRow {
    library: Library,
    recently_added: Vec<ItemView>,
}

#[derive(Serialize)]
pub struct Home {
    /// In-progress items and next episodes, most recent first.
    continue_watching: Vec<ItemView>,
    libraries: Vec<LibraryRow>,
}

pub async fn home(State(state): State<AppState>, auth: AuthUser) -> ApiResult<Json<Home>> {
    let mut ids = watch::continue_watching(&state.db, auth.user.id, 20).await?;
    for id in watch::next_up(&state.db, auth.user.id, 20).await? {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.truncate(24);
    let mut found = items::get_many(&state.db, &ids).await?;
    found.sort_by_key(|item| ids.iter().position(|id| *id == item.id));
    let continue_watching = views(&state, &auth, found).await?;

    let mut rows = Vec::new();
    for library in libraries::list(&state.db).await? {
        let recent = items::recently_added(&state.db, library.id, 24).await?;
        rows.push(LibraryRow {
            recently_added: views(&state, &auth, recent).await?,
            library,
        });
    }
    Ok(Json(Home {
        continue_watching,
        libraries: rows,
    }))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: String,
}

pub async fn search(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Vec<ItemView>>> {
    let q = query.q.trim();
    if q.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let found = items::search(&state.db, q, 60).await?;
    Ok(Json(views(&state, &auth, found).await?))
}

#[derive(Deserialize)]
pub struct ProgressReport {
    position_secs: f64,
    duration_secs: Option<f64>,
}

pub async fn progress(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<ProgressReport>,
) -> ApiResult<Json<WatchState>> {
    let item = items::get(&state.db, id).await?;
    if !matches!(item.kind, ItemKind::Movie | ItemKind::Episode) {
        return Err(ApiError::bad_request(
            "progress applies to movies and episodes",
        ));
    }
    if !body.position_secs.is_finite() || body.position_secs < 0.0 {
        return Err(ApiError::bad_request("invalid position"));
    }
    let duration = body.duration_secs.filter(|d| d.is_finite() && *d > 0.0);
    let watched_from = crate::markers::watched_from(&state, id).await?;
    let state_row = watch::report_progress(
        &state.db,
        auth.user.id,
        id,
        body.position_secs,
        duration,
        watched_from,
    )
    .await?;
    Ok(Json(state_row))
}

#[derive(Deserialize)]
pub struct WatchedUpdate {
    watched: bool,
}

pub async fn set_watched(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(body): Json<WatchedUpdate>,
) -> ApiResult<Json<ItemView>> {
    let item = items::get(&state.db, id).await?;
    watch::set_watched(&state.db, auth.user.id, id, body.watched).await?;
    Ok(Json(view_one(&state, &auth, item).await?))
}

#[derive(Deserialize)]
pub struct MatchUpdate {
    tmdb_id: i64,
}

/// Points a movie or show at a specific TMDB entry and refetches metadata.
pub async fn set_match(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
    Json(body): Json<MatchUpdate>,
) -> ApiResult<Json<serde_json::Value>> {
    let item = items::get(&state.db, id).await?;
    if !matches!(item.kind, ItemKind::Movie | ItemKind::Show) {
        return Err(ApiError::bad_request(
            "only movies and shows can be matched",
        ));
    }
    items::set_tmdb_id(&state.db, id, body.tmdb_id).await?;
    let library_id = item.library_id;
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = crate::metadata::refresh_library(&state, library_id).await {
            tracing::warn!("refreshing metadata after a manual match failed: {err:#}");
        }
    });
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct MetadataSearchQuery {
    kind: ItemKind,
    q: String,
    year: Option<i64>,
}

#[derive(Serialize)]
pub struct MetadataCandidate {
    tmdb_id: i64,
    title: String,
    year: Option<i64>,
    overview: Option<String>,
    poster_path: Option<String>,
}

/// Searches TMDB, for picking the right match by hand.
pub async fn metadata_search(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(query): Query<MetadataSearchQuery>,
) -> ApiResult<Json<Vec<MetadataCandidate>>> {
    use crate::metadata::tmdb::year_of;
    let Some(tmdb) = crate::metadata::client(&state).await? else {
        return Err(ApiError::bad_request("set a TMDB API key first"));
    };
    let map_err = |err: crate::metadata::tmdb::TmdbError| match err {
        crate::metadata::tmdb::TmdbError::InvalidKey => {
            ApiError::bad_request("TMDB rejected the API key")
        }
        crate::metadata::tmdb::TmdbError::Other(e) => ApiError::Internal(e),
    };
    let candidates = match query.kind {
        ItemKind::Movie => tmdb
            .search_movie(&query.q, query.year)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(|r| MetadataCandidate {
                tmdb_id: r.id,
                title: r.title.unwrap_or_default(),
                year: year_of(r.release_date.as_deref()),
                overview: r.overview,
                poster_path: r.poster_path,
            })
            .collect(),
        ItemKind::Show => tmdb
            .search_tv(&query.q, query.year)
            .await
            .map_err(map_err)?
            .into_iter()
            .map(|r| MetadataCandidate {
                tmdb_id: r.id,
                title: r.name.unwrap_or_default(),
                year: year_of(r.first_air_date.as_deref()),
                overview: r.overview,
                poster_path: r.poster_path,
            })
            .collect(),
        _ => return Err(ApiError::bad_request("kind must be movie or show")),
    };
    Ok(Json(candidates))
}
