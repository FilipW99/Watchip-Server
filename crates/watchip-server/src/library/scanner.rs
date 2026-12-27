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

impl ScanReport {
    /// Whether the scan added, changed or removed anything.
    pub fn changed(&self) -> bool {
        self.files_added + self.files_updated + self.files_removed > 0 || self.items_removed > 0
    }
}

/// Scans one library: finds new, changed and removed files. With `paths`,
/// only those files and folders (and everything in them) are looked at, and
/// the rest of the library is left as it is.
pub async fn scan_library(
    state: &AppState,
    library_id: i64,
    paths: Option<&[PathBuf]>,
) -> anyhow::Result<ScanReport> {
    let library = libraries::get(&state.db, library_id).await?;
    let known: HashMap<String, KnownFile> = items::known_files(&state.db, library_id)
        .await?
        .into_iter()
        .map(|f| (f.path.clone(), f))
        .collect();
    let paths = paths.map(outermost);

    let mut found = Vec::new();
    // Folders (and files) whose contents were all listed: a known file in
    // one of them that wasn't found has gone.
    let mut listed = Vec::new();
    for root in &library.paths {
        let root = PathBuf::from(root);
        let targets = match &paths {
            None => vec![root.clone()],
            Some(paths) => paths
                .iter()
                .filter(|path| path.starts_with(&root))
                .cloned()
                .collect(),
        };
        if targets.is_empty() {
            continue;
        }
        let whole_root = targets == [root.clone()];
        let walked = {
            let root = root.clone();
            tokio::task::spawn_blocking(move || walk_targets(&root, &targets))
                .await
                .context("scanner task panicked")?
        };
        let Some(walked) = walked else {
            tracing::warn!("library folder {} is not available", root.display());
            continue;
        };
        let had_files = known.keys().any(|p| Path::new(p).starts_with(&root));
        if had_files && (walked.root_empty || (whole_root && walked.files.is_empty())) {
            // An empty folder that used to have files is more likely an
            // unmounted drive than a deleted library.
            tracing::warn!(
                "{} is empty; keeping its items in case the drive is offline",
                root.display()
            );
            continue;
        }
        found.extend(walked.files);
        listed.extend(walked.listed);
    }

    let mut report = ScanReport {
        files_found: found.len(),
        ..Default::default()
    };

    // Work out which item each file belongs to, creating items as needed.
    let mut work = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut skipped = Vec::new();
    for file in found {
        let path_str = file.path.to_string_lossy().into_owned();
        if !seen.insert(path_str.clone()) {
            continue;
        }
        let item_id = match assign_item(state, &library, &file).await? {
            Some(id) => id,
            None => {
                report.files_skipped += 1;
                let reason = parse::episode_skip_reason(&file.path, &file.root);
                skipped.push((path_str, reason));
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

    // Files that disappeared from folders we could read, and (in a full
    // scan) files in folders that were taken out of the library.
    for (path, file) in &known {
        if seen.contains(path) {
            continue;
        }
        let path = Path::new(path);
        let in_listed = listed.iter().any(|dir| path.starts_with(dir));
        let still_in_library = library.paths.iter().any(|root| path.starts_with(root));
        if in_listed || (paths.is_none() && !still_in_library) {
            items::delete_file(&state.db, file.id).await?;
            report.files_removed += 1;
        }
    }

    record_skipped(state, &library, &listed, paths.is_some(), &skipped).await?;

    report.items_removed = items::prune_empty(&state.db, library_id).await?;
    libraries::mark_scanned(&state.db, library_id).await?;
    match &paths {
        None => tracing::info!("scanned library {:?}: {:?}", library.name, report),
        Some(paths) if report.changed() => tracing::info!(
            "scanned {} changed path(s) in library {:?}: {:?}",
            paths.len(),
            library.name,
            report
        ),
        Some(paths) => tracing::debug!(
            "scanned {} changed path(s) in library {:?}; nothing new",
            paths.len(),
            library.name
        ),
    }
    Ok(report)
}

/// Keeps the library's list of skipped files up to date for the admin, the
/// way files are kept: entries in folders that were listed are replaced by
/// what this scan skipped there. Newly skipped files are logged.
async fn record_skipped(
    state: &AppState,
    library: &Library,
    listed: &[PathBuf],
    partial: bool,
    skipped: &[(String, String)],
) -> anyhow::Result<()> {
    let before = libraries::skipped_files(&state.db, library.id).await?;
    let still_skipped: HashSet<&str> = skipped.iter().map(|(path, _)| path.as_str()).collect();
    let remove: Vec<String> = before
        .iter()
        .filter(|old| !still_skipped.contains(old.path.as_str()))
        .filter(|old| {
            let path = Path::new(&old.path);
            listed.iter().any(|dir| path.starts_with(dir))
                || (!partial && !library.paths.iter().any(|root| path.starts_with(root)))
        })
        .map(|old| old.path.clone())
        .collect();
    let known: HashSet<&str> = before.iter().map(|old| old.path.as_str()).collect();
    let new: Vec<&(String, String)> = skipped
        .iter()
        .filter(|(path, _)| !known.contains(path.as_str()))
        .collect();
    const LOGGED: usize = 20;
    for (path, reason) in new.iter().take(LOGGED) {
        tracing::info!("skipped {path}: {reason}");
    }
    if new.len() > LOGGED {
        tracing::info!(
            "skipped {} more files in library {:?}; Settings lists them all",
            new.len() - LOGGED,
            library.name
        );
    }
    libraries::update_skipped(&state.db, library.id, &remove, skipped).await?;
    Ok(())
}

/// The paths that aren't inside another one of them.
pub fn outermost(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut sorted = paths.to_vec();
    // Paths sort component by component, so a folder comes right before
    // everything in it.
    sorted.sort();
    sorted.dedup();
    let mut result: Vec<PathBuf> = Vec::new();
    for path in sorted {
        if !result.last().is_some_and(|last| path.starts_with(last)) {
            result.push(path);
        }
    }
    result
}

/// Whether `path` is in a folder the scanner skips (extras, hidden
/// folders), between `root` and the path itself.
pub fn in_ignored_dir(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        // The last component is the path itself: a file, or a folder whose
        // contents the walk filters.
        if components.peek().is_none() {
            break;
        }
        if parse::is_ignored_dir(&component.as_os_str().to_string_lossy()) {
            return true;
        }
    }
    false
}

struct Walked {
    files: Vec<FoundFile>,
    /// The targets whose files were all listed.
    listed: Vec<PathBuf>,
    /// The library folder has nothing in it.
    root_empty: bool,
}

/// Lists the video files in some folders and files of one library folder.
/// `None` when the library folder can't be read.
fn walk_targets(root: &Path, targets: &[PathBuf]) -> Option<Walked> {
    if !root.is_dir() {
        return None;
    }
    let root_empty = std::fs::read_dir(root)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true);
    let mut walked = Walked {
        files: Vec::new(),
        listed: Vec::new(),
        root_empty,
    };
    for target in targets {
        if in_ignored_dir(root, target) {
            continue;
        }
        match std::fs::metadata(target) {
            Ok(metadata) if metadata.is_dir() => {
                if target != root
                    && parse::is_ignored_dir(
                        &target.file_name().unwrap_or_default().to_string_lossy(),
                    )
                {
                    continue;
                }
                walked.files.extend(walk(root, target));
                walked.listed.push(target.clone());
            }
            Ok(metadata) => {
                if metadata.is_file() && is_wanted_file(target) {
                    walked.files.push(found_file(
                        root,
                        target,
                        metadata.len(),
                        metadata.modified(),
                    ));
                }
                walked.listed.push(target.clone());
            }
            // Deleted or moved away.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                walked.listed.push(target.clone());
            }
            // Can't tell (permissions, a network error): leave it alone.
            Err(err) => tracing::debug!("can't read {}: {err}", target.display()),
        }
    }
    Some(walked)
}

fn is_wanted_file(path: &Path) -> bool {
    parse::is_video_file(path) && !parse::is_ignored_file(path)
}

fn found_file(
    root: &Path,
    path: &Path,
    len: u64,
    modified: std::io::Result<std::time::SystemTime>,
) -> FoundFile {
    FoundFile {
        path: path.to_path_buf(),
        root: root.to_path_buf(),
        size: len as i64,
        mtime: modified.map(unix_secs).unwrap_or(0),
    }
}

/// Lists video files in a folder of a library folder (`root`).
fn walk(root: &Path, dir: &Path) -> Vec<FoundFile> {
    let mut files = Vec::new();
    let walker = WalkDir::new(dir)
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
        if !is_wanted_file(path) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        files.push(found_file(root, path, metadata.len(), metadata.modified()));
    }
    files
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
