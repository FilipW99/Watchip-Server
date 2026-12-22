//! Where people speak in a video, for lining subtitles up with it.
//!
//! ffmpeg decodes the audio to 16 kHz mono (only the centre channel of a
//! surround track, which is where films put dialogue) and Earshot, a small
//! neural voice detector, scores every 16 ms. Long files are sampled: some
//! twenty minutes spread over the file line subtitles up as well as the
//! whole would, and reading all of the audio means reading all of the file,
//! which takes minutes for a large movie on a disk other programs share.
//! Results are kept on disk, so other subtitles for the same video are
//! synced without reading it again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, BufReader};

use super::{background_command, ffmpeg_file_arg};

/// Samples a second the detector works at.
const SAMPLE_RATE: u32 = earshot::SAMPLE_RATE as u32;
/// Length of a detector frame in seconds (256 samples).
pub const FRAME_SECS: f64 = earshot::FRAME_SIZE as f64 / earshot::SAMPLE_RATE as f64;

/// Files up to this long are read whole.
const READ_WHOLE_SECS: f64 = 25.0 * 60.0;
/// Longer files are read in this many stretches, spread over the file...
const WINDOWS: usize = 10;
/// ... of this many seconds each.
const WINDOW_SECS: f64 = 120.0;
/// Longest one ffmpeg run may take; a slow network share can take a while.
const READ_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Cached results unused for this long are deleted.
const KEEP_UNUSED: Duration = Duration::from_secs(60 * 24 * 60 * 60);
/// Stored per frame for a stretch of the file that wasn't read.
const NOT_READ: u8 = u8::MAX;
/// Stored per frame for a score of 1 (scores are kept to 1/200).
const SCORE_SCALE: f32 = 200.0;

/// How likely speech is in every 16 ms frame of a file, from its start.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech {
    /// 0 to 1, or NaN where the audio wasn't read.
    frames: Vec<f32>,
}

impl Speech {
    /// Speech scores per frame (`FRAME_SECS` each), NaN where not read.
    pub fn from_frames(frames: Vec<f32>) -> Self {
        Self { frames }
    }

    pub fn frames(&self) -> &[f32] {
        &self.frames
    }

    /// How much of the audio was read, in seconds.
    pub fn read_secs(&self) -> f64 {
        self.frames.iter().filter(|s| !s.is_nan()).count() as f64 * FRAME_SECS
    }

    fn to_bytes(&self) -> Vec<u8> {
        self.frames
            .iter()
            .map(|&score| match score.is_nan() {
                true => NOT_READ,
                false => (score.clamp(0.0, 1.0) * SCORE_SCALE).round() as u8,
            })
            .collect()
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        let frames = bytes
            .iter()
            .map(|&b| match b {
                NOT_READ => f32::NAN,
                b => b as f32 / SCORE_SCALE,
            })
            .collect();
        Self { frames }
    }
}

/// The stretches of a file of `duration` seconds that are read, as (start,
/// length) in seconds.
pub fn windows(duration: f64) -> Vec<(f64, f64)> {
    if duration.is_nan() || duration <= 0.0 {
        return Vec::new();
    }
    if duration <= READ_WHOLE_SECS {
        return vec![(0.0, duration)];
    }
    let step = (duration - WINDOW_SECS) / (WINDOWS - 1) as f64;
    (0..WINDOWS)
        .map(|i| (i as f64 * step, WINDOW_SECS))
        .collect()
}

/// The audio track to listen to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    /// ffprobe stream index.
    pub index: i64,
    pub channels: Option<i64>,
}

/// Finds speech in `audio` of the `video` file, reading the stretches
/// `windows` picks. Results are cached in `dir`, keyed on the file's path,
/// size and modification time and the track.
pub struct SpeechCache {
    dir: PathBuf,
    /// One lock per file and track, so a file is only read once at a time.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Files are read one at a time, to go easy on the disk.
    reading: tokio::sync::Semaphore,
}

impl SpeechCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            locks: Mutex::new(HashMap::new()),
            reading: tokio::sync::Semaphore::new(1),
        }
    }

    pub async fn speech(
        self: &Arc<Self>,
        ffmpeg: &Path,
        video: &Path,
        audio: &AudioTrack,
        duration: f64,
    ) -> anyhow::Result<Speech> {
        let key = format!("{}-{}", file_key(video).await?, audio.index);
        let target = self.dir.join(format!("{key}.speech"));
        if let Ok(bytes) = tokio::fs::read(&target).await {
            touch(&target);
            return Ok(Speech::from_bytes(&bytes));
        }
        let lock = self
            .locks
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let result = async {
            let _guard = lock.lock().await;
            if let Ok(bytes) = tokio::fs::read(&target).await {
                return Ok(Speech::from_bytes(&bytes));
            }
            let _reading = self.reading.acquire().await?;
            let started = std::time::Instant::now();
            let speech = detect(ffmpeg, video, audio, duration).await?;
            tracing::info!(
                "listened to {:.0} minutes of {} in {:.1?}",
                speech.read_secs() / 60.0,
                video.display(),
                started.elapsed()
            );
            tokio::fs::create_dir_all(&self.dir).await?;
            let partial = target.with_extension("part");
            tokio::fs::write(&partial, speech.to_bytes()).await?;
            tokio::fs::rename(&partial, &target).await?;
            Ok(speech)
        }
        .await;
        let mut locks = self.locks.lock().unwrap();
        // The map's reference and ours: nobody else is waiting.
        if Arc::strong_count(&lock) <= 2 {
            locks.remove(&key);
        }
        result
    }

    /// Deletes results nobody has used for a long time.
    pub async fn clean(&self) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await else {
            return;
        };
        let now = SystemTime::now();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let age = entry
                .metadata()
                .await
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok());
            if age.is_some_and(|age| age > KEEP_UNUSED) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
}

/// Cleans the cache now and then once a day.
pub fn spawn_cleanup(cache: Arc<SpeechCache>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        loop {
            interval.tick().await;
            cache.clean().await;
        }
    });
}

/// Listens to the stretches of `video` that `windows` picks.
pub async fn detect(
    ffmpeg: &Path,
    video: &Path,
    audio: &AudioTrack,
    duration: f64,
) -> anyhow::Result<Speech> {
    let total = (duration / FRAME_SECS).ceil() as usize;
    let mut frames = vec![f32::NAN; total];
    let mut centre_only = audio.channels.is_some_and(|c| c > 2);
    for (start, length) in windows(duration) {
        let scores = match read_window(ffmpeg, video, audio.index, start, length, centre_only).await
        {
            Ok(scores) => scores,
            // A track without a centre channel: mix all channels instead.
            Err(err) if centre_only => {
                tracing::debug!("listening to the centre channel failed ({err:#}); mixing");
                centre_only = false;
                read_window(ffmpeg, video, audio.index, start, length, false).await?
            }
            Err(err) => return Err(err),
        };
        let first = (start / FRAME_SECS).round() as usize;
        for (i, score) in scores.into_iter().enumerate() {
            if let Some(frame) = frames.get_mut(first + i) {
                *frame = score;
            }
        }
    }
    Ok(Speech { frames })
}

/// The ffmpeg arguments that decode `length` seconds of a track from
/// `start` to raw 16 kHz mono samples on stdout.
fn window_args(
    video: &Path,
    index: i64,
    start: f64,
    length: f64,
    centre_only: bool,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["-hide_banner", "-nostdin", "-loglevel", "error"]
        .map(Into::into)
        .to_vec();
    if start > 0.0 {
        args.extend(["-ss".into(), format!("{start:.3}").into()]);
    }
    args.push("-i".into());
    args.push(ffmpeg_file_arg(video));
    args.extend(["-t".into(), format!("{length:.3}").into()]);
    args.extend(["-map".into(), format!("0:{index}").into()]);
    if centre_only {
        args.extend(["-af".into(), "pan=mono|c0=FC".into()]);
    }
    for arg in [
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "1",
        "-ar",
        &SAMPLE_RATE.to_string(),
        "-f",
        "s16le",
        "-",
    ] {
        args.push(arg.into());
    }
    args
}

async fn read_window(
    ffmpeg: &Path,
    video: &Path,
    index: i64,
    start: f64,
    length: f64,
    centre_only: bool,
) -> anyhow::Result<Vec<f32>> {
    let mut command = background_command(ffmpeg);
    command
        .args(window_args(video, index, start, length, centre_only))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("running ffmpeg")?;
    let stdout = child.stdout.take().context("no ffmpeg output")?;
    let mut stderr = child.stderr.take().context("no ffmpeg errors")?;
    let errors = tokio::spawn(async move {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    });

    let listen = async {
        let mut reader = BufReader::with_capacity(64 * 1024, stdout);
        let mut detector = earshot::Detector::default_boxed();
        let mut bytes = [0u8; earshot::FRAME_SIZE * 2];
        let mut samples = [0i16; earshot::FRAME_SIZE];
        let mut scores = Vec::new();
        loop {
            match reader.read_exact(&mut bytes).await {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(err) => return Err(err).context("reading ffmpeg output"),
            }
            for (sample, pair) in samples.iter_mut().zip(bytes.chunks_exact(2)) {
                *sample = i16::from_le_bytes([pair[0], pair[1]]);
            }
            scores.push(detector.predict(&samples[..]).as_f32());
        }
        let status = child.wait().await.context("waiting for ffmpeg")?;
        Ok::<_, anyhow::Error>((scores, status))
    };
    let (scores, status) = tokio::time::timeout(READ_TIMEOUT, listen)
        .await
        .context("ffmpeg took too long reading the audio")??;
    if !status.success() {
        let text = errors.await.unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        bail!(
            "ffmpeg failed ({status}): {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    Ok(scores)
}

/// Identifies a version of a file: a hash of its path, its size and its
/// modification time.
async fn file_key(path: &Path) -> anyhow::Result<String> {
    let metadata = tokio::fs::metadata(path)
        .await
        .with_context(|| format!("reading {}", path.display()))?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    Ok(format!(
        "{}-{}-{mtime}",
        hex::encode(&digest[..8]),
        metadata.len()
    ))
}

/// Marks a cached file as recently used, so cleaning keeps it.
fn touch(path: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_short_files_whole_and_samples_long_ones() {
        assert_eq!(windows(0.0), vec![]);
        assert_eq!(windows(f64::NAN), vec![]);
        assert_eq!(windows(45.0 * 60.0), {
            let step = (2700.0 - 120.0) / 9.0;
            (0..10)
                .map(|i| (i as f64 * step, 120.0))
                .collect::<Vec<_>>()
        });
        assert_eq!(windows(20.0 * 60.0), vec![(0.0, 1200.0)]);
        let long = windows(2.0 * 3600.0);
        assert_eq!(long.len(), WINDOWS);
        assert_eq!(long.first(), Some(&(0.0, WINDOW_SECS)));
        let (start, length) = long.last().unwrap();
        assert!((start + length - 7200.0).abs() < 1e-6);
    }

    #[test]
    fn keeps_scores_compactly() {
        let speech = Speech::from_frames(vec![0.0, 0.5, f32::NAN, 1.0, 0.333]);
        let bytes = speech.to_bytes();
        assert_eq!(bytes, vec![0, 100, NOT_READ, 200, 67]);
        let back = Speech::from_bytes(&bytes);
        assert_eq!(back.frames()[1], 0.5);
        assert!(back.frames()[2].is_nan());
        assert!((back.read_secs() - 4.0 * FRAME_SECS).abs() < 1e-9);
    }

    #[test]
    fn listens_to_the_centre_of_surround_tracks() {
        let args: Vec<String> = window_args(Path::new("/m/a.mkv"), 1, 300.0, 120.0, true)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.join(" "),
            "-hide_banner -nostdin -loglevel error -ss 300.000 -i file:/m/a.mkv -t 120.000 \
             -map 0:1 -af pan=mono|c0=FC -vn -sn -dn -ac 1 -ar 16000 -f s16le -"
        );
        let args: Vec<String> = window_args(Path::new("/m/a.mkv"), 2, 0.0, 60.0, false)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.contains(&"-ss".to_string()) && !args.contains(&"-af".to_string()));
    }
}
