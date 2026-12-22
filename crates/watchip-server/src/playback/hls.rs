//! On-the-fly HLS transcoding.
//!
//! The server advertises a complete VOD playlist up front (fixed-length
//! segments covering the whole file), so clients can seek anywhere. ffmpeg
//! produces segments from some starting segment onwards, with keyframes
//! forced on every segment boundary and timestamps offset to match the
//! playlist. When a client asks for a segment far from what ffmpeg is
//! producing (a seek), ffmpeg is restarted at that segment.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::time::Duration;

use tokio::process::Child;
use tokio::sync::Mutex;

use crate::error::{ApiError, ApiResult};
use crate::media::{background_command, ffmpeg_file_arg};
use crate::subtitles::pgs;
use crate::util::now;

/// A requested segment this close ahead of the encoder is waited for rather
/// than restarting ffmpeg.
const LOOKAHEAD_SEGMENTS: u32 = 3;
/// How long a segment request waits for ffmpeg.
const SEGMENT_WAIT: Duration = Duration::from_secs(45);
/// Pause encoding (by stopping ffmpeg) once it is this far ahead of playback.
const MAX_AHEAD_SECS: u32 = 300;
/// Segments further behind playback than this are deleted.
const KEEP_BEHIND_SECS: u32 = 300;

/// Image subtitles drawn onto the video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BurnIn {
    /// A subtitle stream of the input file, by ffprobe index.
    Stream(i64),
    /// A PGS subtitle file (`.sup`).
    File(PathBuf),
}

/// Where the part of a subtitle file needed for the current transcode is
/// written, in the session's folder.
const SUBTITLE_FILE: &str = "subtitles.sup";

/// Everything ffmpeg needs besides the start position.
#[derive(Debug, Clone)]
pub struct TranscodePlan {
    pub encoder: String,
    pub x264_preset: String,
    pub x264_crf: u8,
    pub segment_secs: u32,
    pub video_stream: Option<i64>,
    pub audio_stream: Option<i64>,
    pub source_width: Option<i64>,
    pub source_height: Option<i64>,
    pub max_width: i64,
    pub max_video_bitrate_kbps: u32,
    pub audio_bitrate_kbps: u32,
    /// Convert HDR (PQ/HLG) to SDR. Needs ffmpeg's zscale and tonemap filters.
    pub tonemap: bool,
    pub burn_in: Option<BurnIn>,
}

impl TranscodePlan {
    /// Output size after scaling down to `max_width`, rounded to even numbers.
    pub fn output_size(&self) -> Option<(i64, i64)> {
        let (w, h) = (self.source_width?, self.source_height?);
        if w <= 0 || h <= 0 {
            return None;
        }
        let even = |v: i64| (v / 2 * 2).max(2);
        if w > self.max_width {
            let scaled_h = (h as f64 * self.max_width as f64 / w as f64 / 2.0).round() as i64 * 2;
            Some((even(self.max_width), scaled_h.max(2)))
        } else {
            Some((even(w), even(h)))
        }
    }

    /// Video bitrate cap for the output resolution.
    pub fn video_bitrate_kbps(&self) -> u32 {
        let height = self.output_size().map(|(_, h)| h).unwrap_or(1080);
        let by_resolution = match height {
            ..=480 => 2_000,
            481..=720 => 4_000,
            721..=1080 => 8_000,
            _ => 16_000,
        };
        by_resolution.min(self.max_video_bitrate_kbps)
    }

    pub fn bandwidth_bps(&self) -> u64 {
        let audio = if self.audio_stream.is_some() {
            self.audio_bitrate_kbps as u64
        } else {
            0
        };
        (self.video_bitrate_kbps() as u64 + audio) * 1000
    }

    fn video_filter(&self) -> String {
        let mut filters = Vec::new();
        if self.tonemap {
            filters.push(
                "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                 tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv"
                    .to_string(),
            );
        }
        filters.push(format!(
            "scale=w='trunc(min(iw,{})/2)*2':h=-2",
            self.max_width
        ));
        filters.push("format=yuv420p".to_string());
        filters.join(",")
    }

    /// The filter graph for burning in subtitles: the video is converted and
    /// scaled as usual, the subtitle picture is scaled to the output width
    /// (keeping its shape) and laid over the bottom of the frame. Subtitle
    /// canvases are usually the size of the video, but 1080p subtitles on a
    /// 4K video or on a cropped encode are common too.
    fn burn_in_graph(&self, subtitle_input: &str) -> String {
        let video_input = match self.video_stream {
            Some(index) => format!("0:{index}"),
            None => "0:v:0".to_string(),
        };
        let subtitle = match self.output_size() {
            Some((width, _)) => format!("[{subtitle_input}]scale=w={width}:h=-1[sub];"),
            None => format!("[{subtitle_input}]null[sub];"),
        };
        format!(
            "[{video_input}]{video}[base];{subtitle}\
             [base][sub]overlay=x=(main_w-overlay_w)/2:y=main_h-overlay_h:eof_action=pass,\
             format=yuv420p[video]",
            video = self.video_filter(),
        )
    }

    fn encoder_args(&self) -> Vec<String> {
        let kbps = self.video_bitrate_kbps();
        let rate = |flag: &str, value: u32| [flag.to_string(), format!("{value}k")];
        let mut args: Vec<String> = vec!["-c:v".into(), self.encoder.clone()];
        match self.encoder.as_str() {
            "libx264" => {
                args.extend(["-preset".into(), self.x264_preset.clone()]);
                args.extend(["-crf".into(), self.x264_crf.to_string()]);
                args.extend(rate("-maxrate", kbps));
                args.extend(rate("-bufsize", kbps * 2));
                args.extend(["-profile:v".into(), "high".into()]);
            }
            "h264_videotoolbox" => {
                args.extend(rate("-b:v", kbps));
                args.extend(rate("-maxrate", kbps));
                args.extend(rate("-bufsize", kbps * 2));
                args.extend([
                    "-profile:v".into(),
                    "high".into(),
                    "-allow_sw".into(),
                    "1".into(),
                ]);
            }
            "h264_nvenc" => {
                args.extend(["-preset".into(), "p4".into(), "-rc".into(), "vbr".into()]);
                args.extend(rate("-b:v", kbps));
                args.extend(rate("-maxrate", kbps));
                args.extend(rate("-bufsize", kbps * 2));
                args.extend([
                    "-profile:v".into(),
                    "high".into(),
                    "-forced-idr".into(),
                    "1".into(),
                ]);
            }
            "h264_qsv" => {
                args.extend(["-preset".into(), "medium".into()]);
                args.extend(rate("-b:v", kbps));
                args.extend(rate("-maxrate", kbps));
                args.extend(rate("-bufsize", kbps * 2));
                args.extend([
                    "-profile:v".into(),
                    "high".into(),
                    "-forced_idr".into(),
                    "1".into(),
                ]);
            }
            _ => {
                args.extend(rate("-b:v", kbps));
                args.extend(rate("-maxrate", kbps));
                args.extend(rate("-bufsize", kbps * 2));
            }
        }
        args
    }

    /// The ffmpeg command line for producing segments from `start_segment`.
    pub fn ffmpeg_args(&self, input: &Path, out_dir: &Path, start_segment: u32) -> Vec<OsString> {
        let seg = self.segment_secs;
        let start_secs = start_segment as u64 * seg as u64;
        let mut args: Vec<OsString> = Vec::new();
        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));

        push(&["-hide_banner", "-nostdin", "-loglevel", "warning", "-y"]);
        if start_secs > 0 {
            push(&["-ss", &start_secs.to_string()]);
        }
        args.push("-i".into());
        args.push(ffmpeg_file_arg(input));

        let subtitle_input = match &self.burn_in {
            Some(BurnIn::Stream(index)) => Some(format!("0:{index}")),
            Some(BurnIn::File(_)) => {
                // The file is cut to start near the start position (see
                // `HlsStream::spawn`) and read from its beginning, as ffmpeg
                // can't seek in it reliably. Its timeline starts at zero like
                // the video's: -seek_timestamp keeps ffmpeg from moving it to
                // the first subtitle, and -itsoffset lines it up with -ss.
                args.extend(["-seek_timestamp", "1"].map(OsString::from));
                if start_secs > 0 {
                    args.extend(["-itsoffset".into(), format!("-{start_secs}").into()]);
                }
                args.push("-i".into());
                args.push(ffmpeg_file_arg(&out_dir.join(SUBTITLE_FILE)));
                Some("1:s:0".to_string())
            }
            None => None,
        };

        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));
        match &subtitle_input {
            Some(subtitle_input) => {
                push(&["-filter_complex", &self.burn_in_graph(subtitle_input)]);
                push(&["-map", "[video]"]);
            }
            None => match self.video_stream {
                Some(index) => push(&["-map", &format!("0:{index}")]),
                None => push(&["-map", "0:v:0?"]),
            },
        }
        match self.audio_stream {
            Some(index) => push(&["-map", &format!("0:{index}")]),
            None => push(&["-an"]),
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);

        if subtitle_input.is_none() {
            push(&["-vf", &self.video_filter()]);
        }
        let encoder_args = self.encoder_args();
        push(&encoder_args.iter().map(String::as_str).collect::<Vec<_>>());
        push(&["-force_key_frames", &format!("expr:gte(t,n_forced*{seg})")]);

        if self.audio_stream.is_some() {
            push(&[
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-ar",
                "48000",
                "-b:a",
                &format!("{}k", self.audio_bitrate_kbps),
            ]);
        }

        push(&["-max_muxing_queue_size", "2048"]);
        if start_secs > 0 {
            // Keep timestamps on the playlist's timeline after seeking.
            push(&["-output_ts_offset", &start_secs.to_string()]);
        }
        push(&[
            "-f",
            "hls",
            "-hls_time",
            &seg.to_string(),
            "-hls_segment_type",
            "mpegts",
            "-hls_flags",
            "temp_file",
            "-hls_playlist_type",
            "event",
            "-hls_list_size",
            "0",
            "-start_number",
            &start_segment.to_string(),
            "-hls_segment_filename",
        ]);
        args.push(out_dir.join("%d.ts").into_os_string());
        args.push(out_dir.join("ffmpeg.m3u8").into_os_string());
        args
    }
}

/// Number of segments covering `duration`. A final sliver shorter than a
/// quarter second is folded into the previous segment.
pub fn segment_count(duration: f64, segment_secs: u32) -> u32 {
    if duration <= 0.0 || segment_secs == 0 {
        return 0;
    }
    let seg = segment_secs as f64;
    let full = (duration / seg).floor();
    let rest = duration - full * seg;
    let count = if rest >= 0.25 { full + 1.0 } else { full };
    (count as u32).max(1)
}

/// The VOD media playlist listing every segment.
pub fn media_playlist(duration: f64, segment_secs: u32) -> String {
    let count = segment_count(duration, segment_secs);
    let seg = segment_secs as f64;
    let mut out = String::new();
    let _ = write!(
        out,
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n",
        segment_secs + 1
    );
    for i in 0..count {
        let start = i as f64 * seg;
        let length = if i + 1 == count {
            duration - start
        } else {
            seg
        };
        let _ = write!(out, "#EXTINF:{length:.6},\n{i}.ts\n");
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// The master playlist pointing at the single variant.
pub fn master_playlist(plan: &TranscodePlan) -> String {
    let mut info = format!("BANDWIDTH={}", plan.bandwidth_bps());
    if let Some((w, h)) = plan.output_size() {
        let _ = write!(info, ",RESOLUTION={w}x{h}");
    }
    let codecs = if plan.audio_stream.is_some() {
        "avc1.640028,mp4a.40.2"
    } else {
        "avc1.640028"
    };
    let _ = write!(info, ",CODECS=\"{codecs}\"");
    format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-STREAM-INF:{info}\nmain.m3u8\n")
}

struct Job {
    child: Child,
    start_segment: u32,
    /// The lowest segment index (>= start) that doesn't exist yet.
    next_missing: u32,
}

/// One transcoded stream of one playback session.
pub struct HlsStream {
    pub dir: PathBuf,
    pub input: PathBuf,
    pub plan: TranscodePlan,
    pub duration: f64,
    pub total_segments: u32,
    ffmpeg: PathBuf,
    job: Mutex<Option<Job>>,
    last_requested: AtomicU32,
    last_access: AtomicI64,
}

impl HlsStream {
    pub fn new(
        dir: PathBuf,
        input: PathBuf,
        plan: TranscodePlan,
        duration: f64,
        ffmpeg: PathBuf,
    ) -> Self {
        let total_segments = segment_count(duration, plan.segment_secs);
        Self {
            dir,
            input,
            plan,
            duration,
            total_segments,
            ffmpeg,
            job: Mutex::new(None),
            last_requested: AtomicU32::new(0),
            last_access: AtomicI64::new(now()),
        }
    }

    fn segment_path(&self, index: u32) -> PathBuf {
        self.dir.join(format!("{index}.ts"))
    }

    pub fn last_access(&self) -> i64 {
        self.last_access.load(Ordering::Relaxed)
    }

    pub fn touch(&self) {
        self.last_access.store(now(), Ordering::Relaxed);
    }

    /// Returns the path of a finished segment, starting or restarting ffmpeg
    /// as needed and waiting for it to produce the segment.
    pub async fn segment(&self, index: u32) -> ApiResult<PathBuf> {
        if index >= self.total_segments {
            return Err(ApiError::NotFound);
        }
        self.touch();
        self.last_requested.store(index, Ordering::Relaxed);
        let path = self.segment_path(index);
        if path.is_file() {
            return Ok(path);
        }

        {
            let mut job = self.job.lock().await;
            let restart = match job.as_mut() {
                Some(job) => {
                    advance(job, &self.dir, self.total_segments);
                    let running = matches!(job.child.try_wait(), Ok(None));
                    !(running
                        && index >= job.start_segment
                        && index <= job.next_missing + LOOKAHEAD_SEGMENTS)
                }
                None => true,
            };
            if restart {
                if let Some(mut old) = job.take() {
                    let _ = old.child.kill().await;
                }
                *job = Some(self.spawn(index).await?);
            }
        }

        let deadline = tokio::time::Instant::now() + SEGMENT_WAIT;
        loop {
            if path.is_file() {
                return Ok(path);
            }
            {
                let mut job = self.job.lock().await;
                match job.as_mut() {
                    Some(job) => {
                        if let Ok(Some(status)) = job.child.try_wait() {
                            if path.is_file() {
                                return Ok(path);
                            }
                            let log = self.log_tail().await;
                            return Err(anyhow::anyhow!(
                                "ffmpeg exited ({status}) before segment {index}: {log}"
                            )
                            .into());
                        }
                    }
                    None => return Err(ApiError::Unavailable("transcoding was stopped".into())),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ApiError::Unavailable(format!(
                    "timed out waiting for segment {index}"
                )));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn spawn(&self, start_segment: u32) -> ApiResult<Job> {
        tokio::fs::create_dir_all(&self.dir).await?;
        if let Some(BurnIn::File(file)) = &self.plan.burn_in {
            let data = tokio::fs::read(file)
                .await
                .map_err(|err| anyhow::anyhow!("reading {}: {err}", file.display()))?;
            let start_secs = start_segment as f64 * self.plan.segment_secs as f64;
            let part = pgs::from_position(&data, start_secs);
            tokio::fs::write(self.dir.join(SUBTITLE_FILE), part).await?;
        }
        let args = self.plan.ffmpeg_args(&self.input, &self.dir, start_segment);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("ffmpeg.log"))?;
        tracing::debug!(
            "starting ffmpeg at segment {start_segment}: {} {:?}",
            self.ffmpeg.display(),
            args
        );
        let child = background_command(&self.ffmpeg)
            .args(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .map_err(|err| anyhow::anyhow!("starting ffmpeg: {err}"))?;
        Ok(Job {
            child,
            start_segment,
            next_missing: start_segment,
        })
    }

    async fn log_tail(&self) -> String {
        let text = tokio::fs::read_to_string(self.dir.join("ffmpeg.log"))
            .await
            .unwrap_or_default();
        let lines: Vec<&str> = text.lines().rev().take(5).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
    }

    /// Housekeeping, called periodically: stops ffmpeg when nobody is
    /// watching or it's far ahead of playback, and deletes old segments.
    pub async fn maintain(&self, idle_timeout_secs: u64) {
        let seg = self.plan.segment_secs.max(1);
        let last_requested = self.last_requested.load(Ordering::Relaxed);
        {
            let mut job = self.job.lock().await;
            if let Some(current) = job.as_mut() {
                advance(current, &self.dir, self.total_segments);
                let idle = now() - self.last_access() > idle_timeout_secs as i64;
                let finished = !matches!(current.child.try_wait(), Ok(None));
                let too_far_ahead = current.next_missing > last_requested + MAX_AHEAD_SECS / seg;
                if idle || too_far_ahead {
                    let _ = current.child.kill().await;
                }
                if idle || too_far_ahead || finished {
                    *job = None;
                }
            }
        }

        let keep_from = last_requested.saturating_sub(KEEP_BEHIND_SECS / seg);
        if keep_from == 0 {
            return;
        }
        if let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name();
                let Some(index) = name
                    .to_str()
                    .and_then(|n| n.strip_suffix(".ts"))
                    .and_then(|n| n.parse::<u32>().ok())
                else {
                    continue;
                };
                if index < keep_from {
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
    }

    /// Stops ffmpeg and removes all segments.
    pub async fn shutdown(&self) {
        if let Some(mut job) = self.job.lock().await.take() {
            let _ = job.child.kill().await;
        }
        let _ = tokio::fs::remove_dir_all(&self.dir).await;
    }
}

/// Moves `next_missing` past segments that have been written.
fn advance(job: &mut Job, dir: &Path, total: u32) {
    while job.next_missing < total && dir.join(format!("{}.ts", job.next_missing)).is_file() {
        job.next_missing += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> TranscodePlan {
        TranscodePlan {
            encoder: "libx264".into(),
            x264_preset: "veryfast".into(),
            x264_crf: 21,
            segment_secs: 6,
            video_stream: Some(0),
            audio_stream: Some(1),
            source_width: Some(3840),
            source_height: Some(2160),
            max_width: 1920,
            max_video_bitrate_kbps: 10_000,
            audio_bitrate_kbps: 192,
            tonemap: false,
            burn_in: None,
        }
    }

    #[test]
    fn counts_segments() {
        assert_eq!(segment_count(60.0, 6), 10);
        assert_eq!(segment_count(61.0, 6), 11);
        assert_eq!(segment_count(60.1, 6), 10, "tiny tail is folded in");
        assert_eq!(segment_count(2.0, 6), 1);
        assert_eq!(segment_count(0.0, 6), 0);
    }

    #[test]
    fn writes_vod_playlist() {
        let playlist = media_playlist(14.5, 6);
        assert!(playlist.starts_with("#EXTM3U\n"));
        assert!(playlist.contains("#EXT-X-PLAYLIST-TYPE:VOD"));
        assert!(playlist.contains("#EXTINF:6.000000,\n0.ts\n"));
        assert!(playlist.contains("#EXTINF:6.000000,\n1.ts\n"));
        assert!(playlist.contains("#EXTINF:2.500000,\n2.ts\n"));
        assert!(!playlist.contains("3.ts"));
        assert!(playlist.ends_with("#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn scales_to_max_width() {
        assert_eq!(plan().output_size(), Some((1920, 1080)));
        let small = TranscodePlan {
            source_width: Some(1279),
            source_height: Some(533),
            ..plan()
        };
        assert_eq!(small.output_size(), Some((1278, 532)));
        assert_eq!(plan().video_bitrate_kbps(), 8_000);
        assert!(master_playlist(&plan()).contains("RESOLUTION=1920x1080"));
    }

    #[test]
    fn builds_ffmpeg_args_for_a_restart() {
        let args: Vec<String> = plan()
            .ffmpeg_args(Path::new("/m/movie.mkv"), Path::new("/t/abc"), 10)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let joined = args.join(" ");
        assert!(joined.contains("-ss 60 -i file:/m/movie.mkv"), "{joined}");
        assert!(joined.contains("-map 0:0 -map 0:1"));
        assert!(joined.contains("-c:v libx264 -preset veryfast -crf 21"));
        assert!(joined.contains("-force_key_frames expr:gte(t,n_forced*6)"));
        assert!(joined.contains("-output_ts_offset 60"));
        assert!(joined.contains("-start_number 10"));
        let out = Path::new("/t/abc");
        let expected_end = format!(
            "{} {}",
            out.join("%d.ts").display(),
            out.join("ffmpeg.m3u8").display()
        );
        assert!(joined.ends_with(&expected_end), "{joined}");
    }

    #[test]
    fn burns_in_embedded_subtitles() {
        let plan = TranscodePlan {
            burn_in: Some(BurnIn::Stream(3)),
            ..plan()
        };
        let args: Vec<String> = plan
            .ffmpeg_args(Path::new("/m/movie.mkv"), Path::new("/t"), 10)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let joined = args.join(" ");
        assert!(
            joined.contains("-ss 60 -i file:/m/movie.mkv -filter_complex"),
            "{joined}"
        );
        let graph = &args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(graph.starts_with("[0:0]scale="), "{graph}");
        assert!(graph.contains("[0:3]scale=w=1920:h=-1[sub]"), "{graph}");
        assert!(graph.contains("[base][sub]overlay="), "{graph}");
        assert!(graph.ends_with("format=yuv420p[video]"), "{graph}");
        assert!(joined.contains("-map [video] -map 0:1 -sn"), "{joined}");
        assert!(!args.contains(&"-vf".to_string()));
    }

    #[test]
    fn burns_in_subtitle_files() {
        let plan = TranscodePlan {
            burn_in: Some(BurnIn::File("/m/movie.sup".into())),
            ..plan()
        };
        let args = |start: u32| -> String {
            plan.ffmpeg_args(Path::new("/m/movie.mkv"), Path::new("/t"), start)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let subtitles = Path::new("/t").join(SUBTITLE_FILE);
        let joined = args(10);
        assert!(
            joined.contains(&format!(
                "-ss 60 -i file:/m/movie.mkv -seek_timestamp 1 -itsoffset -60 -i file:{}",
                subtitles.display()
            )),
            "{joined}"
        );
        assert!(joined.contains("[1:s:0]scale=w=1920:h=-1[sub]"), "{joined}");
        assert!(args(0).contains(&format!(
            "-i file:/m/movie.mkv -seek_timestamp 1 -i file:{}",
            subtitles.display()
        )));
    }

    #[test]
    fn first_job_has_no_seek() {
        let args: Vec<String> = plan()
            .ffmpeg_args(Path::new("/m/a.mkv"), Path::new("/t"), 0)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.contains(&"-ss".to_string()));
        assert!(!args.contains(&"-output_ts_offset".to_string()));
    }
}
