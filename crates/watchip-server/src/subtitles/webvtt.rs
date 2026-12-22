//! Converting text subtitles to WebVTT, cached on disk.
//!
//! Embedded tracks are read out of the video (see [`super::extract`]); all
//! text tracks of a file are read in one pass and kept, and the cues found
//! so far can be shown while that runs. Subtitle files are converted with
//! ffmpeg. Cache entries are keyed on the source file's path, size and
//! modification time, so edited files are converted again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;
use sha2::{Digest, Sha256};

use super::extract::{self, Job, Source, Wanted};
use super::{SubtitleFormat, SubtitleTrack, TrackSource, sidecar};
use crate::media::{background_command, ffmpeg_file_arg};
use crate::util::random_id;

/// Longest converting a subtitle file may take.
const CONVERT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long a request waits for an embedded track before getting the cues
/// found so far.
const PARTIAL_AFTER: Duration = Duration::from_secs(1);
/// Cached files unused for this long are deleted.
const KEEP_UNUSED: Duration = Duration::from_secs(60 * 24 * 60 * 60);
/// Leftovers of interrupted conversions are deleted after this long.
const KEEP_PARTIAL: Duration = Duration::from_secs(24 * 60 * 60);

pub struct SubtitleCache {
    dir: PathBuf,
    /// One lock per subtitle file, so a file is only converted once at a
    /// time.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Videos whose embedded tracks are being read, by cache key.
    reading: Mutex<HashMap<String, Arc<Job>>>,
}

/// What the cache needs to convert one track.
#[derive(Debug, Clone)]
pub struct ConvertJob {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub video: PathBuf,
    pub track: SubtitleTrack,
    /// The video's other embedded text tracks, read in the same pass.
    pub siblings: Vec<SubtitleTrack>,
    /// Where the viewer is, in seconds: an embedded track is read from
    /// there first.
    pub at: Option<f64>,
}

/// What the cache has for a track.
#[derive(Debug)]
pub enum Prepared {
    /// The whole track as a WebVTT file.
    Ready(PathBuf),
    /// The cues found so far, as WebVTT; the rest is still being read.
    Partial(String),
}

impl SubtitleCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            locks: Mutex::new(HashMap::new()),
            reading: Mutex::new(HashMap::new()),
        }
    }

    /// The job's track as WebVTT, converting it first if needed. An
    /// embedded track that takes a while to read gives what has been found
    /// so far. Converting keeps running if the caller gives up waiting, so
    /// a retry finds it done.
    pub async fn webvtt(self: &Arc<Self>, job: ConvertJob) -> anyhow::Result<Prepared> {
        if job.track.format != SubtitleFormat::Text {
            bail!("only text subtitles can be converted to WebVTT");
        }
        match &job.track.source {
            TrackSource::Embedded(index) => self.embedded(&job, *index).await,
            TrackSource::External(path) => {
                let cache = self.clone();
                let (ffmpeg, path) = (job.ffmpeg.clone(), path.clone());
                tokio::spawn(async move { cache.external(&ffmpeg, &path).await })
                    .await
                    .context("subtitle conversion task failed")?
                    .map(Prepared::Ready)
            }
        }
    }

    fn lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .clone()
    }

    fn unlock(&self, key: &str, lock: Arc<tokio::sync::Mutex<()>>) {
        let mut locks = self.locks.lock().unwrap();
        // The map's reference and ours: nobody else is waiting.
        if Arc::strong_count(&lock) <= 2 {
            locks.remove(key);
        }
    }

    fn embedded_file(&self, key: &str, index: i64) -> PathBuf {
        self.dir.join(format!("{key}-{index}.vtt"))
    }

    async fn embedded(self: &Arc<Self>, job: &ConvertJob, index: i64) -> anyhow::Result<Prepared> {
        let key = file_key(&job.video).await?;
        let target = self.embedded_file(&key, index);
        loop {
            if target.is_file() {
                touch(&target);
                return Ok(Prepared::Ready(target));
            }
            let reading = self.read_embedded(&key, job, index);
            match reading.wait(PARTIAL_AFTER).await {
                // Saved, or a pass for other tracks ended: look again.
                Some(Ok(())) if target.is_file() || !reading.has(index) => continue,
                Some(Ok(())) => bail!("subtitle track {index} couldn't be read"),
                Some(Err(err)) => bail!("{err}"),
                None => {
                    let text = reading
                        .track(index)
                        .map_or_else(|| "WEBVTT\n\n".to_string(), |track| track.webvtt());
                    return Ok(Prepared::Partial(text));
                }
            }
        }
    }

    /// The pass reading the video's embedded tracks, started if there's
    /// none: the job's track and the siblings not converted yet.
    fn read_embedded(self: &Arc<Self>, key: &str, job: &ConvertJob, index: i64) -> Arc<Job> {
        let mut reading = self.reading.lock().unwrap();
        if let Some(running) = reading.get(key) {
            return running.clone();
        }
        let wanted_of = |track: &SubtitleTrack| match track.source {
            TrackSource::Embedded(stream) if track.format == SubtitleFormat::Text => Some(Wanted {
                stream,
                codec: track.codec.clone(),
                language: track.language.clone(),
            }),
            _ => None,
        };
        let mut wanted: Vec<Wanted> = wanted_of(&job.track).into_iter().collect();
        wanted.extend(
            job.siblings
                .iter()
                .filter_map(wanted_of)
                .filter(|w| w.stream != index && !self.embedded_file(key, w.stream).is_file()),
        );
        let running = Job::new(wanted.iter().map(|w| w.stream).collect());
        reading.insert(key.to_string(), running.clone());

        let cache = self.clone();
        let key = key.to_string();
        let source = Source {
            ffmpeg: job.ffmpeg.clone(),
            ffprobe: job.ffprobe.clone(),
            video: job.video.clone(),
        };
        let (at, task) = (job.at, running.clone());
        tokio::spawn(async move {
            let result = match extract::run(&source, &wanted, at, &task).await {
                Ok(read) => cache.save_embedded(&key, &task, &read.streams).await,
                Err(err) => Err(err),
            };
            if let Err(err) = &result {
                tracing::warn!("subtitles of {}: {err:#}", source.video.display());
            }
            {
                let mut reading = cache.reading.lock().unwrap();
                if reading.get(&key).is_some_and(|j| Arc::ptr_eq(j, &task)) {
                    reading.remove(&key);
                }
            }
            task.finish(result.map_err(|err| format!("{err:#}")));
        });
        running
    }

    async fn save_embedded(&self, key: &str, job: &Job, streams: &[i64]) -> anyhow::Result<()> {
        for &stream in streams {
            let Some(track) = job.track(stream) else {
                continue;
            };
            let target = self.embedded_file(key, stream);
            let partial = target.with_extension(format!("{}.part", random_id(4)));
            tokio::fs::write(&partial, track.webvtt()).await?;
            tokio::fs::rename(&partial, &target)
                .await
                .with_context(|| format!("saving {}", target.display()))?;
        }
        Ok(())
    }

    async fn external(&self, ffmpeg: &Path, path: &Path) -> anyhow::Result<PathBuf> {
        let key = file_key(path).await?;
        let target = self.dir.join(format!("{key}.vtt"));
        if target.is_file() {
            touch(&target);
            return Ok(target);
        }

        let lock = self.lock(&key);
        let result = async {
            let _guard = lock.lock().await;
            if target.is_file() {
                return Ok(());
            }
            let size = tokio::fs::metadata(path).await?.len();
            if size > sidecar::MAX_FILE_SIZE {
                bail!("{} is too large for a subtitle file", path.display());
            }
            // ffmpeg expects UTF-8, and drops lines that aren't; subtitle
            // files are often in an older encoding such as Windows-1252.
            let bytes = tokio::fs::read(path)
                .await
                .with_context(|| format!("reading {}", path.display()))?;
            let text = decode_text(&bytes);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("srt")
                .to_ascii_lowercase();
            let source = self
                .dir
                .join(format!("{key}.{}.source.{ext}", random_id(4)));
            tokio::fs::write(&source, text.as_bytes()).await?;
            let result = self
                .run_ffmpeg(ffmpeg, &source, &[("0:s:0".to_string(), target.clone())])
                .await
                .with_context(|| format!("converting {}", path.display()));
            let _ = tokio::fs::remove_file(&source).await;
            result
        }
        .await;
        self.unlock(&key, lock);
        result?;
        Ok(target)
    }

    /// Runs ffmpeg once, writing each mapped stream to its WebVTT file.
    async fn run_ffmpeg(
        &self,
        ffmpeg: &Path,
        input: &Path,
        outputs: &[(String, PathBuf)],
    ) -> anyhow::Result<()> {
        let suffix = random_id(4);
        let partial = |target: &Path| target.with_extension(format!("{suffix}.part"));
        let mut command = background_command(ffmpeg);
        command
            .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(ffmpeg_file_arg(input));
        for (map, target) in outputs {
            command
                .args(["-map", map, "-c:s", "webvtt", "-f", "webvtt"])
                .arg(ffmpeg_file_arg(&partial(target)));
        }
        command.stdout(Stdio::null()).stderr(Stdio::piped());

        let output = tokio::time::timeout(CONVERT_TIMEOUT, command.output()).await;
        let cleanup = || async {
            for (_, target) in outputs {
                let _ = tokio::fs::remove_file(partial(target)).await;
            }
        };
        let output = match output {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => {
                cleanup().await;
                return Err(err).context("running ffmpeg");
            }
            Err(_) => {
                cleanup().await;
                bail!("ffmpeg took too long");
            }
        };
        if !output.status.success() {
            cleanup().await;
            let stderr = String::from_utf8_lossy(&output.stderr);
            let tail: Vec<&str> = stderr.lines().rev().take(3).collect();
            bail!(
                "ffmpeg failed ({}): {}",
                output.status,
                tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
            );
        }
        for (_, target) in outputs {
            tokio::fs::rename(partial(target), target)
                .await
                .with_context(|| format!("saving {}", target.display()))?;
        }
        Ok(())
    }

    /// Deletes cached subtitles nobody has used for a long time.
    pub async fn clean(&self) {
        let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await else {
            return;
        };
        let now = SystemTime::now();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let keep = if name.ends_with(".part") || name.contains(".source.") {
                KEEP_PARTIAL
            } else if name.ends_with(".vtt") {
                KEEP_UNUSED
            } else {
                continue;
            };
            let age = entry
                .metadata()
                .await
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok());
            if age.is_some_and(|age| age > keep) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }
}

/// Cleans the cache now and then once a day.
pub fn spawn_cleanup(cache: Arc<SubtitleCache>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
        loop {
            interval.tick().await;
            cache.clean().await;
        }
    });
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

/// Decodes a subtitle file to text: by its byte order mark, as UTF-8 when
/// valid, otherwise in the legacy encoding it most likely uses.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some((encoding, bom_length)) = Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom_length..]);
        return text.into_owned();
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    let encoding = detector.guess(None, Utf8Detection::Deny);
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    text.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_legacy_encodings() {
        assert_eq!(decode_text("Hej på dig".as_bytes()), "Hej på dig");
        // UTF-8 with a byte order mark.
        assert_eq!(decode_text(b"\xEF\xBB\xBFHej"), "Hej");
        // Windows-1252, as many Swedish SRT files are.
        let latin =
            b"1\r\n00:00:01,000 --> 00:00:02,000\r\nV\xE4lkommen till \xD6rebro, s\xE5 klart!\r\n";
        assert!(decode_text(latin).contains("Välkommen till Örebro, så klart!"));
        // UTF-16 with a byte order mark.
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("Åh".encode_utf16().flat_map(|unit| unit.to_le_bytes()))
            .collect();
        assert_eq!(decode_text(&utf16), "Åh");
        // Windows-1251 Cyrillic.
        let cyrillic =
            b"\xCF\xF0\xE8\xE2\xE5\xF2, \xEA\xE0\xEA \xE4\xE5\xEB\xE0? \xD5\xEE\xF0\xEE\xF8\xEE.";
        assert_eq!(decode_text(cyrillic), "Привет, как дела? Хорошо.");
    }
}
