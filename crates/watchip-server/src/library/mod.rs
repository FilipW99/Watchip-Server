//! Libraries: scanning folders, watching them for changes, and keeping
//! track of running scans.

pub mod mounts;
pub mod parse;
pub mod scanner;
pub mod watch;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

use crate::db::{items, libraries};
use crate::state::AppState;
use crate::util::now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskPhase {
    Scanning,
    Metadata,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskStatus {
    pub library_id: i64,
    pub phase: TaskPhase,
    pub started_at: i64,
}

/// Which libraries are being scanned right now.
#[derive(Default)]
pub struct LibraryTasks {
    running: Mutex<HashMap<i64, TaskStatus>>,
}

impl LibraryTasks {
    pub fn status(&self, library_id: i64) -> Option<TaskStatus> {
        self.running.lock().unwrap().get(&library_id).cloned()
    }

    pub fn all(&self) -> Vec<TaskStatus> {
        self.running.lock().unwrap().values().cloned().collect()
    }

    fn try_start(&self, library_id: i64) -> bool {
        let mut running = self.running.lock().unwrap();
        if running.contains_key(&library_id) {
            return false;
        }
        running.insert(
            library_id,
            TaskStatus {
                library_id,
                phase: TaskPhase::Scanning,
                started_at: now(),
            },
        );
        true
    }

    fn set_phase(&self, library_id: i64, phase: TaskPhase) {
        if let Some(status) = self.running.lock().unwrap().get_mut(&library_id) {
            status.phase = phase;
        }
    }

    fn finish(&self, library_id: i64) {
        self.running.lock().unwrap().remove(&library_id);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// Look up metadata again for everything that isn't locked.
    pub refresh_metadata: bool,
    /// Only scan these files and folders (and what's in them), which
    /// changed. `None` scans the whole library.
    pub paths: Option<Vec<PathBuf>>,
}

/// Starts a background scan followed by a metadata pass. Returns false if
/// the library is already being scanned.
pub fn start_scan(state: &AppState, library_id: i64, options: ScanOptions) -> bool {
    if !state.tasks.try_start(library_id) {
        return false;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = run_scan(&state, library_id, options).await {
            tracing::error!("scan of library {library_id} failed: {err:#}");
        }
        state.tasks.finish(library_id);
        // A scan writes a lot; keep the write-ahead log from staying large.
        if let Err(err) = crate::db::checkpoint(&state.db).await {
            tracing::debug!("checkpointing the database after a scan: {err}");
        }
    });
    true
}

async fn run_scan(state: &AppState, library_id: i64, options: ScanOptions) -> anyhow::Result<()> {
    let report = scanner::scan_library(state, library_id, options.paths.as_deref()).await?;
    if options.paths.is_some() && !report.changed() {
        return Ok(());
    }
    if options.refresh_metadata {
        items::reset_metadata(&state.db, library_id).await?;
    }
    state.tasks.set_phase(library_id, TaskPhase::Metadata);
    crate::metadata::refresh_library(state, library_id).await?;
    // With titles matched, look for missing subtitles (in the background).
    crate::subtitles::online::auto::start(state, Some(library_id));
    Ok(())
}

/// Starts a full scan of every library.
pub async fn scan_all(state: &AppState) {
    match libraries::list(&state.db).await {
        Ok(list) => {
            for library in list {
                start_scan(state, library.id, ScanOptions::default());
            }
        }
        Err(err) => tracing::error!("listing libraries to scan: {err:#}"),
    }
}

/// Scans every library on an interval, if configured. Without watching, the
/// first scan is at start-up; while watching, the watcher does that one
/// once it's watching, so nothing added in between is missed.
pub fn spawn_periodic_scans(state: &AppState) {
    let config = &state.config.scanner;
    let minutes = config.interval_minutes;
    if minutes == 0 {
        return;
    }
    let watching = config.watch || config.poll_seconds > 0;
    let period = Duration::from_secs(minutes * 60);
    let first = tokio::time::Instant::now() + if watching { period } else { Duration::ZERO };
    let state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(first, period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            scan_all(&state).await;
        }
    });
}
