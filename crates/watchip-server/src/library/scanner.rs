//! Walking library folders and keeping `items` and `media_files` in sync.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Context;
use futures::StreamExt;
use serde::Serialize;
use walkdir::WalkDir;

use super::parse::{self, guess_episode, guess_movie};
use crate::db::items::{self, FileInfo, ItemKind, KnownFile, NewItem};
use crate::db::libraries::{self, Library, LibraryKind};
use crate::media::probe;
use crate::state::AppState;
use crate::util::unix_secs;

#[derive(Debug, Default, Clone, Serialize)]
pub struct ScanReport {
    pub files_found: usize,
    pub files_added: usize,
    pub files_updated: usize,
    pub files_removed: usize,
    pub files_skipped: usize,
    pub items_removed: u64,
}

#[derive(Debug, Clone)]
struct FoundFile {
    path: PathBuf,
    root: PathBuf,
    size: i64,
    mtime: i64,
}

/// Scans one library: finds new, changed and removed files.
pub async fn scan_library(state: &AppState, library_id: i64) -> anyhow::Result<ScanReport> {
    let library = libraries::get(&state.db, library_id).await?;
    let known: HashMap<String, KnownFile> = items::known_files(&state.db, library_id)
        .await?
        .into_iter()
        .map(|f| (f.path.clone(), f))
        .collect();

    let mut found = Vec::new();
    let mut available_roots = Vec::new();
    for root in &library.paths {
        let root = PathBuf::from(root);
        let walked = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || walk(&root))
                .await
                .context("scanner task panicked")?
        };
        match walked {
            Some(files) => {
                let had_files = known.keys().any(|p| Path::new(p).starts_with(&root));
                if files.is_empty() && had_files {
                    // An empty folder that used to have files is more likely
                    // an unmounted drive than a deleted library.
                    tracing::warn!(
                        "{} is empty; keeping its items in case the drive is offline",
                        root.display()
                    );
                } else {
                    available_roots.push(root.clone());
                }
                found.extend(files);
            }
            None => tracing::warn!("library folder {} is not available", root.display()),
        }
    }

    let mut report = ScanReport {
        files_found: found.len(),
        ..Default::default()
    };

    // Work out which item each file belongs to, creating items as needed.
    let mut work = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for file in found {
        let path_str = file.path.to_string_lossy().into_owned();
        seen.insert(path_str.clone());
        let item_id = match assign_item(state, &library, &file).await? {
            Some(id) => id,
            None => {
                report.files_skipped += 1;
                continue;
            }
        };
        match known.get(&path_str) {
            Some(existing)
                if existing.size == file.size
                    && existing.mtime == file.mtime
                    && (existing.probed_at.is_some() || state.ffmpeg.is_none()) =>
            {
                if existing.item_id != item_id {
                    items::relink_file(&state.db, existing.id, item_id).await?;
                }
            }
            existing => work.push((file, path_str, item_id, existing.map(|e| e.id))),
        }
    }

    // Probe new and changed files a few at a time.
    let concurrency = state.config.scanner.probe_concurrency.max(1);
    let mut probes = futures::stream::iter(work)
        .map(|(file, path_str, item_id, existing_id)| async move {
            let info = probe_file(state, &file.path).await;
            (file, path_str, item_id, existing_id, info)
        })
        .buffer_unordered(concurrency);
    while let Some((file, path_str, item_id, existing_id, info)) = probes.next().await {
        match existing_id {
            Some(id) => {
                items::update_file(&state.db, id, item_id, file.size, file.mtime, &info).await?;
                report.files_updated += 1;
            }
            None => {
                items::insert_file(
                    &state.db, item_id, library_id, &path_str, file.size, file.mtime, &info,
                )
                .await?;
                report.files_added += 1;
            }
        }
    }
    drop(probes);

    // Files that disappeared from folders we could read.
    for (path, file) in &known {
        let under_available_root = available_roots
            .iter()
            .any(|root| Path::new(path).starts_with(root));
        let still_in_library = library
            .paths
            .iter()
            .any(|root| Path::new(path).starts_with(root));
        if !seen.contains(path) && (under_available_root || !still_in_library) {
            items::delete_file(&state.db, file.id).await?;
            report.files_removed += 1;
        }
    }

    report.items_removed = items::prune_empty(&state.db, library_id).await?;
    libraries::mark_scanned(&state.db, library_id).await?;
    tracing::info!("scanned library {:?}: {:?}", library.name, report);
    Ok(report)
}

/// Lists video files under a root. `None` when the root can't be read.
fn walk(root: &Path) -> Option<Vec<FoundFile>> {
    if !root.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || !parse::is_ignored_dir(&entry.file_name().to_string_lossy())
        });
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                tracing::debug!("skipping unreadable entry: {err}");
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !parse::is_video_file(path) || parse::is_ignored_file(path) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        files.push(FoundFile {
            path: path.to_path_buf(),
            root: root.to_path_buf(),
            size: metadata.len() as i64,
            mtime: metadata.modified().map(unix_secs).unwrap_or(0),
        });
    }
    Some(files)
}

/// Finds or creates the item a file belongs to. `None` when the file name
/// can't be understood (e.g. an episode without a number).
async fn assign_item(
    state: &AppState,
    library: &Library,
    file: &FoundFile,
) -> anyhow::Result<Option<i64>> {
    match library.kind {
        LibraryKind::Movies => {
            let guess = guess_movie(&file.path, &file.root);
            let key = guess.match_key();
            let id = items::upsert_item(
                &state.db,
                &NewItem {
                    library_id: library.id,
                    kind: ItemKind::Movie,
                    parent_id: None,
                    match_key: &key,
                    title: &guess.title,
                    year: guess.year,
                    season_number: None,
                    episode_number: None,
                    tmdb_id: guess.tmdb_id,
                },
            )
            .await?;
            Ok(Some(id))
        }
        LibraryKind::Shows => {
            let Some(guess) = guess_episode(&file.path, &file.root) else {
                tracing::debug!("couldn't find an episode number in {}", file.path.display());
                return Ok(None);
            };
            let show_id = items::upsert_item(
                &state.db,
                &NewItem {
                    library_id: library.id,
                    kind: ItemKind::Show,
                    parent_id: None,
                    match_key: &guess.show_key,
                    title: &guess.show_title,
                    year: guess.show_year,
                    season_number: None,
                    episode_number: None,
                    tmdb_id: guess.show_tmdb_id,
                },
            )
            .await?;
            let season_key = format!("{}|s{}", guess.show_key, guess.season);
            let season_title = if guess.season == 0 {
                "Specials".to_string()
            } else {
                format!("Season {}", guess.season)
            };
            let season_id = items::upsert_item(
                &state.db,
                &NewItem {
                    library_id: library.id,
                    kind: ItemKind::Season,
                    parent_id: Some(show_id),
                    match_key: &season_key,
                    title: &season_title,
                    year: None,
                    season_number: Some(guess.season),
                    episode_number: None,
                    tmdb_id: None,
                },
            )
            .await?;
            let episode_key = format!("{season_key}e{}", guess.episode);
            let episode_title = guess
                .title
                .clone()
                .unwrap_or_else(|| format!("Episode {}", guess.episode));
            let episode_id = items::upsert_item(
                &state.db,
                &NewItem {
                    library_id: library.id,
                    kind: ItemKind::Episode,
                    parent_id: Some(season_id),
                    match_key: &episode_key,
                    title: &episode_title,
                    year: None,
                    season_number: Some(guess.season),
                    episode_number: Some(guess.episode),
                    tmdb_id: None,
                },
            )
            .await?;
            Ok(Some(episode_id))
        }
    }
}

async fn probe_file(state: &AppState, path: &Path) -> FileInfo {
    let Some(ffmpeg) = &state.ffmpeg else {
        return FileInfo {
            container: probe::container_from_extension(path),
            ..Default::default()
        };
    };
    match probe::probe(&ffmpeg.ffprobe, path).await {
        Ok(info) => info,
        Err(err) => {
            tracing::warn!("couldn't probe {}: {err:#}", path.display());
            FileInfo {
                container: probe::container_from_extension(path),
                probe_error: Some(format!("{err:#}")),
                probed: true,
                ..Default::default()
            }
        }
    }
}
