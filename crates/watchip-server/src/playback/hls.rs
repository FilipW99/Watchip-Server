//! On-the-fly HLS transcoding.
//!
//! The server advertises a complete VOD playlist up front (fixed-length
//! segments covering the whole file), so clients can seek anywhere. ffmpeg
//! produces segments from some starting segment onwards, with keyframes
//! forced on every segment boundary and timestamps offset to match the
//! playlist. When a client asks for a segment far from what ffmpeg is
//! producing (a seek), ffmpeg is restarted at that segment.
//!
//! With an NVIDIA card, video is decoded and scaled on the card. If that
//! fails for a file, the stream switches to the processor for good.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use tokio::process::Child;
use tokio::sync::Mutex;

use crate::error::{ApiError, ApiResult};
use crate::media::cuda::{self, Cuda};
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
/// A job decoding on the graphics card that hasn't finished its first
/// segment by then has failed: ffmpeg doesn't recover by itself, and some
/// formats keep it running without producing anything.
const CARD_STALL: Duration = Duration::from_secs(10);

/// HDR to SDR on the processor with zimg.
const ZSCALE_TONEMAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                              tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv";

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
    /// Convert HDR (PQ/HLG) to SDR on the processor. Needs ffmpeg's zscale
    /// and tonemap filters. Also used after falling back from the card.
    pub tonemap: bool,
    /// Decode and scale on an NVIDIA card (with h264_nvenc).
    pub cuda: Option<CudaFilters>,
    pub burn_in: Option<BurnIn>,
}

/// Video processing on an NVIDIA card: decoding with `-hwaccel cuda`,
/// scaling with `scale_cuda`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CudaFilters {
    /// Convert HDR to SDR on the card too, with `tonemap_cuda`.
    pub tonemap: bool,
}

/// The ffmpeg that runs a stream's transcodes.
#[derive(Debug, Clone)]
pub struct Transcoder {
    pub ffmpeg: PathBuf,
    /// Set when transcodes may use an NVIDIA card.
    pub cuda: Option<Arc<Cuda>>,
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

    /// The same transcode with everything on the processor.
    pub fn on_processor(&self) -> TranscodePlan {
        TranscodePlan {
            cuda: None,
            ..self.clone()
        }
    }

    /// Scaling (and HDR conversion) of the video. On the card, frames stay
    /// there for the encoder unless `on_processor_after` asks for them back,
    /// as burning in subtitles does.
    fn video_filter(&self, on_processor_after: bool) -> String {
        let size = format!("w='trunc(min(iw,{})/2)*2':h=-2", self.max_width);
        let Some(cuda) = self.cuda else {
            // Scale first: converting colours at full 4K and shrinking the
            // picture afterwards takes twice as long.
            return match self.tonemap {
                true => format!("scale={size},{ZSCALE_TONEMAP},format=yuv420p"),
                false => format!("scale={size},format=yuv420p"),
            };
        };
        if cuda.tonemap {
            let filter = format!("scale_cuda={size}:format=p010,{}", cuda::TONEMAP_FILTER);
            match on_processor_after {
                true => format!("{filter},hwdownload,format=yuv420p"),
                false => filter,
            }
        } else if self.tonemap {
            // Without tonemap_cuda, HDR is converted on the processor, after
            // scaling down on the card.
            format!(
                "scale_cuda={size}:format=p010,hwdownload,format=p010le,{ZSCALE_TONEMAP},format=yuv420p"
            )
        } else if on_processor_after {
            format!("scale_cuda={size}:format=nv12,hwdownload,format=nv12")
        } else {
            format!("scale_cuda={size}:format=yuv420p")
        }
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
            video = self.video_filter(true),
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
        if self.cuda.is_some() {
            push(&["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]);
        }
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
            push(&["-vf", &self.video_filter(false)]);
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
    /// Decoding on the graphics card.
    on_card: bool,
    started: Instant,
}

/// One transcoded stream of one playback session.
pub struct HlsStream {
    pub dir: PathBuf,
    pub input: PathBuf,
    pub plan: TranscodePlan,
    pub duration: f64,
    pub total_segments: u32,
    transcoder: Transcoder,
    /// Set when decoding on the card failed; later jobs run on the processor.
    on_processor: AtomicBool,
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
        transcoder: Transcoder,
    ) -> Self {
        let total_segments = segment_count(duration, plan.segment_secs);
        Self {
            dir,
            input,
            plan,
            duration,
            total_segments,
            transcoder,
            on_processor: AtomicBool::new(false),
            job: Mutex::new(None),
            last_requested: AtomicU32::new(0),
            last_access: AtomicI64::new(now()),
        }
    }

    /// Whether this stream has given up on the graphics card.
    pub fn fell_back_to_processor(&self) -> bool {
        self.on_processor.load(Ordering::Relaxed)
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
                    let card_failed = self.card_failed(job).await;
                    let running = matches!(job.child.try_wait(), Ok(None));
                    card_failed
                        || !(running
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

        let mut deadline = tokio::time::Instant::now() + SEGMENT_WAIT;
        loop {
            if path.is_file() {
                return Ok(path);
            }
            {
                let mut slot = self.job.lock().await;
                match slot.as_mut() {
                    Some(job) => {
                        advance(job, &self.dir, self.total_segments);
                        if self.card_failed(job).await {
                            // Start again where the failed job started, on
                            // the processor, and give it the full wait.
                            let start = job.start_segment.min(index);
                            let _ = job.child.kill().await;
                            *slot = Some(self.spawn(start).await?);
                            deadline = tokio::time::Instant::now() + SEGMENT_WAIT;
                            continue;
                        }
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

    /// Notices a job on the graphics card that failed before its first
    /// segment: ffmpeg exited, or has produced nothing for `CARD_STALL`. The
    /// stream then switches to the processor (with a warning in the log) and
    /// this returns true; the caller starts a new job.
    async fn card_failed(&self, job: &mut Job) -> bool {
        if !job.on_card || job.next_missing > job.start_segment {
            return false;
        }
        let reason = if !matches!(job.child.try_wait(), Ok(None)) {
            "ffmpeg exited before its first segment".to_string()
        } else if self.card_stalled(job) {
            let _ = job.child.kill().await;
            format!(
                "ffmpeg produced nothing for {} seconds",
                CARD_STALL.as_secs()
            )
        } else {
            return false;
        };
        tracing::warn!(
            "decoding {} on the graphics card failed ({reason}), continuing on the \
             processor: {}",
            self.input.display(),
            self.log_tail().await
        );
        self.on_processor.store(true, Ordering::Relaxed);
        true
    }

    /// Whether a job on the card has had long enough for its first segment.
    /// The time only counts once the warm-up has compiled the CUDA filters;
    /// before that, compiling alone can take half a minute.
    fn card_stalled(&self, job: &Job) -> bool {
        let since = match &self.transcoder.cuda {
            Some(cuda) => match cuda.warmed_up_at() {
                Some(warm) => job.started.max(warm),
                None => return false,
            },
            None => job.started,
        };
        since.elapsed() >= CARD_STALL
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
        let fell_back = self.fell_back_to_processor();
        let on_card = self.plan.cuda.is_some() && !fell_back;
        let args = match fell_back {
            false => self.plan.ffmpeg_args(&self.input, &self.dir, start_segment),
            true => self
                .plan
                .on_processor()
                .ffmpeg_args(&self.input, &self.dir, start_segment),
        };
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("ffmpeg.log"))?;
        let ffmpeg = &self.transcoder.ffmpeg;
        tracing::debug!(
            "starting ffmpeg at segment {start_segment}: {} {:?}",
            ffmpeg.display(),
            args
        );
        let mut command = background_command(ffmpeg);
        command
            .args(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        if let Some(cuda) = &self.transcoder.cuda {
            cuda.configure(&mut command);
        }
        let child = command
            .spawn()
            .map_err(|err| anyhow::anyhow!("starting ffmpeg: {err}"))?;
        Ok(Job {
            child,
            start_segment,
            next_missing: start_segment,
            on_card,
            started: Instant::now(),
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
                if self.card_failed(current).await {
                    // Carry on from the same segment on the processor, for
                    // whoever is waiting for it.
                    let start = current.start_segment;
                    *job = match self.spawn(start).await {
                        Ok(new) => Some(new),
                        Err(err) => {
                            tracing::warn!("restarting ffmpeg on the processor: {err}");
                            None
                        }
                    };
                    return;
                }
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
            cuda: None,
            burn_in: None,
        }
    }

    /// 4K on an NVIDIA card; `hdr` with tonemap_cuda.
    fn card_plan(hdr: bool) -> TranscodePlan {
        TranscodePlan {
            encoder: "h264_nvenc".into(),
            tonemap: hdr,
            cuda: Some(CudaFilters { tonemap: hdr }),
            ..plan()
        }
    }

    fn args(plan: &TranscodePlan, start: u32) -> Vec<String> {
        plan.ffmpeg_args(Path::new("/m/movie.mkv"), Path::new("/t/abc"), start)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn value_of<'a>(args: &'a [String], flag: &str) -> &'a str {
        let position = args.iter().position(|a| a == flag);
        &args[position.unwrap_or_else(|| panic!("no {flag} in {args:?}")) + 1]
    }

    const SCALE: &str = "w='trunc(min(iw,1920)/2)*2':h=-2";
    const ZSCALE: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                          tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv";
    const TONEMAP_CUDA: &str =
        "tonemap_cuda=format=yuv420p:p=bt709:t=bt709:m=bt709:tonemap=bt2390:peak=100:desat=0";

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
    fn processor_args_are_unchanged() {
        let out = Path::new("/t/abc");
        let segments = out.join("%d.ts").display().to_string();
        let playlist = out.join("ffmpeg.m3u8").display().to_string();
        let expected = [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "warning",
            "-y",
            "-ss",
            "60",
            "-i",
            "file:/m/movie.mkv",
            "-map",
            "0:0",
            "-map",
            "0:1",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-vf",
            "scale=w='trunc(min(iw,1920)/2)*2':h=-2,format=yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "21",
            "-maxrate",
            "8000k",
            "-bufsize",
            "16000k",
            "-profile:v",
            "high",
            "-force_key_frames",
            "expr:gte(t,n_forced*6)",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-b:a",
            "192k",
            "-max_muxing_queue_size",
            "2048",
            "-output_ts_offset",
            "60",
            "-f",
            "hls",
            "-hls_time",
            "6",
            "-hls_segment_type",
            "mpegts",
            "-hls_flags",
            "temp_file",
            "-hls_playlist_type",
            "event",
            "-hls_list_size",
            "0",
            "-start_number",
            "10",
            "-hls_segment_filename",
            &segments,
            &playlist,
        ];
        assert_eq!(args(&plan(), 10), expected);

        for encoder in ["libx264", "h264_videotoolbox", "h264_qsv", "h264_nvenc"] {
            let plan = TranscodePlan {
                encoder: encoder.into(),
                ..plan()
            };
            let args = args(&plan, 10);
            assert_eq!(
                value_of(&args, "-vf"),
                "scale=w='trunc(min(iw,1920)/2)*2':h=-2,format=yuv420p"
            );
            assert!(!args.iter().any(|a| a.contains("cuda")), "{args:?}");
        }
    }

    #[test]
    fn hdr_on_processor_is_scaled_first() {
        let plan = TranscodePlan {
            tonemap: true,
            ..plan()
        };
        let args = args(&plan, 10);
        assert_eq!(
            value_of(&args, "-vf"),
            format!("scale={SCALE},{ZSCALE},format=yuv420p")
        );
        assert!(!args.contains(&"-hwaccel".to_string()));
    }

    #[test]
    fn decodes_and_scales_sdr_on_the_card() {
        let args = args(&card_plan(false), 10);
        let joined = args.join(" ");
        assert!(
            joined.starts_with(
                "-hide_banner -nostdin -loglevel warning -y \
                 -hwaccel cuda -hwaccel_output_format cuda -ss 60 -i file:/m/movie.mkv -map 0:0"
            ),
            "{joined}"
        );
        assert_eq!(
            value_of(&args, "-vf"),
            format!("scale_cuda={SCALE}:format=yuv420p")
        );
        assert!(joined.contains("-c:v h264_nvenc -preset p4 -rc vbr -b:v 8000k"));
        // From the start of the file there's no seek either.
        let first = card_plan(false).ffmpeg_args(Path::new("/m/a.mkv"), Path::new("/t"), 0);
        let first: Vec<_> = first.iter().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            first[5..10].join(" "),
            "-hwaccel cuda -hwaccel_output_format cuda -i"
        );
    }

    #[test]
    fn converts_hdr_on_the_card() {
        let args = args(&card_plan(true), 10);
        assert!(
            args.join(" ")
                .contains("-hwaccel cuda -hwaccel_output_format cuda -ss 60")
        );
        assert_eq!(
            value_of(&args, "-vf"),
            format!("scale_cuda={SCALE}:format=p010,{TONEMAP_CUDA}")
        );
    }

    #[test]
    fn converts_hdr_on_processor_after_decoding_on_the_card() {
        // ffmpeg without tonemap_cuda: scaled down on the card first.
        let plan = TranscodePlan {
            cuda: Some(CudaFilters { tonemap: false }),
            ..card_plan(true)
        };
        assert_eq!(
            value_of(&args(&plan, 10), "-vf"),
            format!(
                "scale_cuda={SCALE}:format=p010,hwdownload,format=p010le,{ZSCALE},format=yuv420p"
            )
        );
    }

    #[test]
    fn falls_back_to_processor_filters() {
        let fallback = card_plan(true).on_processor();
        assert_eq!(fallback.cuda, None);
        assert!(fallback.tonemap);
        let args = args(&fallback, 10);
        assert!(!args.contains(&"-hwaccel".to_string()));
        assert_eq!(
            value_of(&args, "-vf"),
            format!("scale={SCALE},{ZSCALE},format=yuv420p")
        );
        assert!(args.join(" ").contains("-c:v h264_nvenc"));
    }

    #[test]
    fn burns_in_after_scaling_on_the_card() {
        let burn_in = |plan: TranscodePlan| -> (String, String) {
            let plan = TranscodePlan {
                burn_in: Some(BurnIn::Stream(3)),
                ..plan
            };
            let args = args(&plan, 10);
            assert!(!args.contains(&"-vf".to_string()));
            (
                args.join(" "),
                value_of(&args, "-filter_complex").to_string(),
            )
        };
        let tail = "[0:3]scale=w=1920:h=-1[sub];\
                    [base][sub]overlay=x=(main_w-overlay_w)/2:y=main_h-overlay_h:eof_action=pass,\
                    format=yuv420p[video]";

        let (joined, graph) = burn_in(card_plan(false));
        assert!(
            joined.contains("-hwaccel cuda -hwaccel_output_format cuda -ss 60 -i file:/m/movie.mkv -filter_complex"),
            "{joined}"
        );
        assert_eq!(
            graph,
            format!("[0:0]scale_cuda={SCALE}:format=nv12,hwdownload,format=nv12[base];{tail}")
        );

        let (_, graph) = burn_in(card_plan(true));
        assert_eq!(
            graph,
            format!(
                "[0:0]scale_cuda={SCALE}:format=p010,{TONEMAP_CUDA},hwdownload,format=yuv420p[base];{tail}"
            )
        );

        let (joined, graph) = burn_in(plan());
        assert!(!joined.contains("cuda"));
        assert_eq!(
            graph,
            format!("[0:0]scale={SCALE},format=yuv420p[base];{tail}")
        );

        let hdr = TranscodePlan {
            tonemap: true,
            ..plan()
        };
        let (_, graph) = burn_in(hdr);
        assert_eq!(
            graph,
            format!("[0:0]scale={SCALE},{ZSCALE},format=yuv420p[base];{tail}")
        );
    }

    #[test]
    fn decodes_only_the_video_input_on_the_card() {
        let plan = TranscodePlan {
            burn_in: Some(BurnIn::File("/m/movie.sup".into())),
            ..card_plan(false)
        };
        let joined = args(&plan, 10).join(" ");
        let subtitles = Path::new("/t/abc").join(SUBTITLE_FILE);
        assert!(
            joined.contains(&format!(
                "-hwaccel cuda -hwaccel_output_format cuda -ss 60 -i file:/m/movie.mkv \
                 -seek_timestamp 1 -itsoffset -60 -i file:{}",
                subtitles.display()
            )),
            "{joined}"
        );
        assert_eq!(joined.matches("-hwaccel ").count(), 1);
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
