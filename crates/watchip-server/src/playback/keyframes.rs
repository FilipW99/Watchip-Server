//! Finding the keyframes of video that is copied into a stream.
//!
//! MKV, WebM, MP4 and MOV files list their keyframes in their seek index,
//! which is read when playback starts. Other files (MPEG-TS recordings,
//! AVI, and the odd MKV without an index) have to be read through, which
//! takes as long as reading them from disk: that's done once, and the
//! keyframes are kept in the database. Watchip reads such files in the
//! background while nobody is watching, and also when one is played before
//! that: playback then waits a few seconds, and encodes the video when
//! reading takes longer, so that the next playback can copy it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::db;
use crate::db::items::MediaFile;
use crate::media::probe::StreamInfo;
use crate::media::{keyframes, probe};
use crate::playback::hls::{KeyframeSource, Keyframes};
use crate::state::AppState;
use crate::util::now;

/// How long starting playback waits for a file to be read through before
/// encoding its video instead.
const PLAY_WAIT: Duration = Duration::from_secs(4);
/// Reading a file through is given up after this long.
const SCAN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The background scans start this long after the server.
const BACKGROUND_DELAY: Duration = Duration::from_secs(2 * 60);
/// How often the background scans look for files to read, and for a time
/// when nobody is watching.
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(10 * 60);
const BUSY_RETRY: Duration = Duration::from_secs(60);
/// Files are read in the background only when no stream has been used for
/// this long, and no library is being scanned.
const IDLE_SECS: i64 = 5 * 60;
/// Files looked up at a time for background scans.
const BATCH: i64 = 20;

type Outcome = Result<Keyframes, String>;

/// Files being read through, so that each is read once at a time.
#[derive(Default)]
pub struct KeyframeScans {
    running: Mutex<HashMap<i64, watch::Receiver<Option<Outcome>>>>,
}

/// Whether ffmpeg makes up the video's presentation timestamps for files in
/// `container`: AVI stores none. Made-up timestamps follow the order frames
/// are stored in, so reading such a file through refuses video with
/// B-frames. Copying and scanning have to agree on it.
pub fn generate_pts(container: &str) -> bool {
    container == "avi"
}

/// The keyframes of `file`'s `video` stream, or why they aren't known (in
/// which case the video is encoded).
pub async fn find(state: &AppState, file: &MediaFile, video: &StreamInfo) -> Outcome {
    let container = file.container.clone().unwrap_or_default();
    if keyframes::has_index(&container) {
        let path = PathBuf::from(&file.path);
        let index_path = path.clone();
        let read = tokio::task::spawn_blocking(move || keyframes::read(&index_path, &container));
        let start = async {
            let ffmpeg = state.ffmpeg.as_ref()?;
            match probe::start_secs(&ffmpeg.ffprobe, &path).await {
                Ok(start) => Some(start),
                Err(err) => {
                    tracing::warn!("finding where {} starts: {err:#}", file.path);
                    None
                }
            }
        };
        let (read, start) = tokio::join!(read, start);
        match read {
            Ok(Ok(index)) => {
                return Ok(Keyframes {
                    times: index.times,
                    bytes: index.bytes,
                    // The playlist counts from the file's start time, like
                    // an encoded stream and the subtitles.
                    origin: start.unwrap_or(0.0),
                    source: KeyframeSource::Index,
                });
            }
            Ok(Err(err)) => {
                tracing::debug!("reading {} through for keyframes: {err:#}", file.path)
            }
            Err(err) => return Err(err.to_string()),
        }
    }
    state.keyframe_scans.get(state, file, video.index).await
}

impl KeyframeScans {
    /// The keyframes found earlier by reading `file` through, or else the
    /// outcome of reading it now, if that's done within `PLAY_WAIT`.
    async fn get(&self, state: &AppState, file: &MediaFile, stream_index: i64) -> Outcome {
        match db::keyframes::get(&state.db, file.id).await {
            Ok(Some(stored)) if stored.is_current(file) => {
                return stored.result().map(scanned);
            }
            Ok(_) => {}
            Err(err) => tracing::warn!("reading stored keyframes of {}: {err}", file.path),
        }
        let mut receiver = self.start(state, file, stream_index);
        match tokio::time::timeout(PLAY_WAIT, receiver.wait_for(Option::is_some)).await {
            Ok(Ok(outcome)) => outcome.clone().unwrap_or_else(|| Err("no outcome".into())),
            Ok(Err(_)) => Err("reading the file for keyframes stopped".into()),
            Err(_) => Err(format!(
                "reading the file for keyframes takes more than {} seconds; it goes on \
                 in the background for next time",
                PLAY_WAIT.as_secs()
            )),
        }
    }

    /// Starts reading `file` through, unless that's already happening, and
    /// returns where the outcome will appear. Reading goes on when nobody
    /// waits for it any more, and the outcome is stored.
    fn start(
        &self,
        state: &AppState,
        file: &MediaFile,
        stream_index: i64,
    ) -> watch::Receiver<Option<Outcome>> {
        let mut running = self.running.lock().unwrap();
        if let Some(receiver) = running.get(&file.id)
            && receiver.has_changed().is_ok()
        {
            return receiver.clone();
        }
        let (sender, receiver) = watch::channel(None);
        running.insert(file.id, receiver.clone());
        let state = state.clone();
        let file = file.clone();
        tokio::spawn(async move {
            let outcome = scan(&state, &file, stream_index).await;
            state
                .keyframe_scans
                .running
                .lock()
                .unwrap()
                .remove(&file.id);
            sender.send_replace(Some(outcome));
        });
        receiver
    }
}

fn scanned((start, times): (f64, Vec<f64>)) -> Keyframes {
    Keyframes {
        times,
        origin: start,
        source: KeyframeSource::Scan,
        bytes: None,
    }
}

/// Reads `file` through for keyframes and stores the outcome, unless the
/// file couldn't be reached at all (an unplugged drive).
async fn scan(state: &AppState, file: &MediaFile, stream_index: i64) -> Outcome {
    let Some(ffmpeg) = &state.ffmpeg else {
        return Err("ffprobe isn't installed".into());
    };
    let path = Path::new(&file.path);
    let generate = generate_pts(file.container.as_deref().unwrap_or_default());
    let started = Instant::now();
    let read = keyframes::scan(&ffmpeg.ffprobe, path, stream_index, generate);
    let outcome = match tokio::time::timeout(SCAN_TIMEOUT, read).await {
        Ok(Ok(scan)) => {
            tracing::info!(
                "found {} keyframes in {} in {:.1} seconds",
                scan.times.len(),
                file.path,
                started.elapsed().as_secs_f64()
            );
            Ok((scan.start, scan.times))
        }
        Ok(Err(err)) => {
            tracing::warn!("reading {} for keyframes: {err:#}", file.path);
            Err(format!("{err:#}"))
        }
        Err(_) => {
            tracing::warn!("reading {} for keyframes timed out", file.path);
            return Err("reading the file for keyframes timed out".into());
        }
    };
    let reachable = tokio::fs::metadata(path).await.is_ok();
    if reachable && let Err(err) = db::keyframes::put(&state.db, file, &outcome).await {
        tracing::warn!("storing keyframes of {}: {err}", file.path);
    }
    outcome.map(scanned)
}

/// Whether someone is watching, or a library scan is running.
pub(crate) fn busy(state: &AppState) -> bool {
    let recent = now() - IDLE_SECS;
    state.playback.list().iter().any(|s| s.last_access > recent) || !state.tasks.all().is_empty()
}

/// Reads files without a seek index through in the background, one at a
/// time, while nobody is watching.
pub fn spawn_background(state: &AppState) {
    let config = &state.config.transcode;
    if !config.remux || !config.scan_keyframes || state.ffmpeg.is_none() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(BACKGROUND_DELAY).await;
        loop {
            let pause = match scan_some(&state).await {
                Pending::Busy => BUSY_RETRY,
                Pending::More => Duration::ZERO,
                Pending::Done => BACKGROUND_INTERVAL,
            };
            tokio::time::sleep(pause).await;
        }
    });
}

enum Pending {
    /// Stopped because someone started watching.
    Busy,
    /// There may be more files to read.
    More,
    Done,
}

async fn scan_some(state: &AppState) -> Pending {
    if busy(state) {
        return Pending::Busy;
    }
    let files = match db::keyframes::unscanned(&state.db, BATCH).await {
        Ok(files) => files,
        Err(err) => {
            tracing::warn!("looking for files to read for keyframes: {err}");
            return Pending::Done;
        }
    };
    let mut stored = 0;
    for file in &files {
        if busy(state) {
            return Pending::Busy;
        }
        // A file on a drive that's gone is left for later.
        if tokio::fs::metadata(&file.path).await.is_err() {
            continue;
        }
        let streams: Vec<StreamInfo> = file
            .streams
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        stored += 1;
        let Some(video) = streams.iter().find(|s| s.kind == "video") else {
            let _ = db::keyframes::put(&state.db, file, &Err("no video stream".into())).await;
            continue;
        };
        let mut receiver = state.keyframe_scans.start(state, file, video.index);
        let _ = receiver.wait_for(Option::is_some).await;
    }
    match files.len() as i64 == BATCH && stored > 0 {
        true => Pending::More,
        false => Pending::Done,
    }
}
