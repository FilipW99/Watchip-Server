//! Downloading missing subtitles automatically.
//!
//! For every movie and episode, newest first, each chosen language that the
//! file has no subtitles in (embedded or as a file, forced ones not
//! counting) is searched for, and the best match downloaded. Files without
//! subtitles online are searched again later: daily while they're new,
//! weekly, then monthly. Runs stop when the daily allowances are used up.

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{Candidate, OnlineError, Sources, query_for, save};
use crate::db::items;
use crate::db::settings;
use crate::db::subtitles as store;
use crate::media::language;
use crate::media::probe::StreamInfo;
use crate::state::AppState;
use crate::subtitles::find_tracks;
use crate::util::now;

const DAY: i64 = 24 * 60 * 60;
/// Most downloads in one run, so one run can't take hours.
const MAX_DOWNLOADS_PER_RUN: usize = 40;
/// Pause between searches, well under the sites' rate limits.
const SEARCH_PAUSE: Duration = Duration::from_millis(400);

/// The languages to download automatically (empty: off).
pub async fn languages(state: &AppState) -> anyhow::Result<Vec<String>> {
    Ok(settings::get(&state.db, settings::AUTO_SUBTITLE_LANGUAGES)
        .await?
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|code| !code.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

/// Whether a file is due for another search in a language.
fn search_due(last_search: Option<i64>, added_at: i64, now: i64) -> bool {
    let Some(last) = last_search else {
        return true;
    };
    let age = now - added_at;
    let wait = if age < 14 * DAY {
        DAY
    } else if age < 90 * DAY {
        7 * DAY
    } else {
        30 * DAY
    };
    now - last >= wait
}

/// The candidate to download without asking: full subtitles, not machine
/// translated, the best ranked.
fn pick(candidates: &[Candidate]) -> Option<&Candidate> {
    candidates
        .iter()
        .find(|c| !c.forced && !c.machine_translated)
}

/// Starts a run in the background unless one is going.
pub fn start(state: &AppState, library_id: Option<i64>) {
    if state.online.auto_running.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = run(&state, library_id).await {
            tracing::warn!("automatic subtitle search failed: {err:#}");
        }
        state.online.auto_running.store(false, Ordering::SeqCst);
    });
}

/// Runs automatic downloads on an interval (if configured).
pub fn spawn_periodic(state: &AppState) {
    let hours = state.config.subtitles.search_interval_hours;
    if hours == 0 {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let period = Duration::from_secs(hours * 60 * 60);
        // Leave the start-up scan time to finish first.
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            start(&state, None);
        }
    });
}

/// One run over a library (or all of them). Returns how many subtitles were
/// downloaded.
pub async fn run(state: &AppState, library_id: Option<i64>) -> anyhow::Result<usize> {
    let wanted = languages(state).await?;
    if wanted.is_empty() {
        return Ok(0);
    }
    let sources = Sources::load(state).await?;
    if !sources.any() {
        return Ok(0);
    }
    let files = store::files_newest_first(&state.db, library_id).await?;
    let mut downloaded = 0;
    'files: for listed in files {
        let now = now();
        let mut due = Vec::new();
        for code in &wanted {
            let last = store::last_search(&state.db, listed.media_file_id, code).await?;
            if search_due(last, listed.added_at, now) {
                due.push(code.clone());
            }
        }
        if due.is_empty() {
            continue;
        }
        let Ok(file) = items::get_file(&state.db, listed.media_file_id).await else {
            continue;
        };
        let streams: Vec<StreamInfo> = file
            .streams
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let video = std::path::PathBuf::from(&file.path);
        let root = state.paths.downloaded_subtitles.clone();
        let tracks =
            tokio::task::spawn_blocking(move || find_tracks(&video, &streams, &root)).await?;
        let present: Vec<String> = tracks
            .iter()
            .filter(|t| !t.forced)
            .filter_map(|t| t.language.clone())
            .collect();
        for code in due {
            if present.contains(&code) {
                continue;
            }
            let query = query_for(state, &file, &code).await?;
            let (candidates, errors) = sources.search(state, &query).await;
            store::record_search(&state.db, file.id, &code).await?;
            tokio::time::sleep(SEARCH_PAUSE).await;
            if candidates.is_empty() && errors.len() >= sources.providers().len() {
                // The sites are down or the accounts wrong; try another time.
                tracing::info!("stopping automatic subtitle search: {}", errors.join("; "));
                break 'files;
            }
            let Some(best) = pick(&candidates) else {
                continue;
            };
            match sources.fetch(state, best, &query).await {
                Ok((data, extension)) => {
                    save(state, &file, best, &data, &extension, true).await?;
                    downloaded += 1;
                    if downloaded >= MAX_DOWNLOADS_PER_RUN {
                        break 'files;
                    }
                }
                Err(OnlineError::Quota { .. }) => {
                    let others: Vec<_> = sources
                        .providers()
                        .into_iter()
                        .filter(|p| !state.online.exhausted(*p))
                        .collect();
                    if others.is_empty() {
                        tracing::info!("daily subtitle downloads used up; continuing tomorrow");
                        break 'files;
                    }
                    // Try again with a source that has downloads left.
                    if let Some(next) = candidates.iter().find(|c| {
                        others.contains(&c.provider) && !c.forced && !c.machine_translated
                    }) {
                        match sources.fetch(state, next, &query).await {
                            Ok((data, extension)) => {
                                save(state, &file, next, &data, &extension, true).await?;
                                downloaded += 1;
                            }
                            Err(err) => tracing::warn!(
                                "downloading {} subtitles for {}: {err:#}",
                                language::english_name(&code).unwrap_or(&code),
                                file.path
                            ),
                        }
                    }
                }
                Err(err) => tracing::warn!(
                    "downloading {} subtitles for {}: {err:#}",
                    language::english_name(&code).unwrap_or(&code),
                    file.path
                ),
            }
        }
    }
    if downloaded > 0 {
        tracing::info!("downloaded {downloaded} subtitles automatically");
    }
    Ok(downloaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_new_files_more_often() {
        let now = 1_000 * DAY;
        assert!(search_due(None, now, now));
        // Added yesterday, searched 2 hours ago: not yet.
        assert!(!search_due(Some(now - 7200), now - DAY, now));
        assert!(search_due(Some(now - DAY), now - DAY, now));
        // A month old: weekly.
        assert!(!search_due(Some(now - 3 * DAY), now - 30 * DAY, now));
        assert!(search_due(Some(now - 8 * DAY), now - 30 * DAY, now));
        // A year old: monthly.
        assert!(!search_due(Some(now - 20 * DAY), now - 365 * DAY, now));
    }
}
