//! Converting text subtitles to WebVTT with ffmpeg, cached on disk.
//!
//! Getting an embedded track out of a video means reading the whole file,
//! which can take a while for a large file on a network share, so all text
//! tracks of a file are converted in one pass and kept. Cache entries are
//! keyed on the source file's path, size and modification time, so edited
//! files are converted again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;
use sha2::{Digest, Sha256};

use super::{SubtitleFormat, SubtitleTrack, TrackSource, sidecar};
use crate::media::{background_command, ffmpeg_file_arg};
use crate::util::random_id;

/// Longest a conversion may take. Reading a large remux from a slow network
/// share can take minutes.
const CONVERT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Cached files unused for this long are deleted.
const KEEP_UNUSED: Duration = Duration::from_secs(60 * 24 * 60 * 60);
/// Leftovers of interrupted conversions are deleted after this long.
const KEEP_PARTIAL: Duration = Duration::from_secs(24 * 60 * 60);

pub struct SubtitleCache {
    dir: PathBuf,
    /// One lock per source file, so a file is only converted once at a time.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// What the cache needs to convert one track.
#[derive(Debug, Clone)]
pub struct ConvertJob {
    pub ffmpeg: PathBuf,
    pub video: PathBuf,
    pub track: SubtitleTrack,
    /// The video's other embedded text tracks, converted in the same pass.
    pub siblings: Vec<i64>,
}

impl SubtitleCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            locks: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the path of a WebVTT file for the job's track, converting it
    /// first if needed. The conversion keeps running if the caller gives up
    /// waiting, so a retry finds it done.
    pub async fn webvtt(self: &Arc<Self>, job: ConvertJob) -> anyhow::Result<PathBuf> {
        if job.track.format != SubtitleFormat::Text {
            bail!("only text subtitles can be converted to WebVTT");
        }
        let cache = self.clone();
        tokio::spawn(async move { cache.convert(job).await })
            .await
            .context("subtitle conversion task failed")?
    }

    async fn convert(&self, job: ConvertJob) -> anyhow::Result<PathBuf> {
        match &job.track.source {
            TrackSource::Embedded(index) => self.embedded(&job, *index).await,
            TrackSource::External(path) => self.external(&job.ffmpeg, path).await,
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

    async fn embedded(&self, job: &ConvertJob, index: i64) -> anyhow::Result<PathBuf> {
        let key = file_key(&job.video).await?;
        let output = |i: i64| self.dir.join(format!("{key}-{i}.vtt"));
        let target = output(index);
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
            let mut wanted = vec![index];
            wanted.extend(
                job.siblings
                    .iter()
                    .copied()
                    .filter(|&i| i != index && !output(i).is_file()),
            );
            let outputs: Vec<(String, PathBuf)> = wanted
                .iter()
                .map(|&i| (format!("0:{i}"), output(i)))
                .collect();
            let all = self
                .run_ffmpeg(&job.ffmpeg, &job.video, &outputs)
                .await
                .with_context(|| format!("converting subtitles of {}", job.video.display()));
            match all {
                // One broken track shouldn't keep the others from working.
                Err(err) if outputs.len() > 1 => {
                    tracing::warn!("{err:#}; trying track {index} alone");
                    self.run_ffmpeg(&job.ffmpeg, &job.video, &outputs[..1])
                        .await
                }
                other => other,
            }
        }
        .await;
        self.unlock(&key, lock);
        result?;
        Ok(target)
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
