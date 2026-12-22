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
//!
//! When the client plays the video as it is and only the container or the
//! audio is the problem, the video is copied instead (a remux). Keyframes
//! can't be forced then, so segments start on the file's own keyframes,
//! read from its index when the session starts: the playlist is still
//! complete up front, with segments of slightly different lengths. ffmpeg's
//! segment muxer cuts at exactly those keyframes, and restarts after a
//! seek begin at the keyframe that starts the segment.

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
use crate::media::probe::StreamInfo;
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

/// Copied video: segments are at least `segment_secs` long, so they end at
/// the first keyframe after that. Files whose keyframes are further apart
/// than this make segments too long to play well, and get encoded.
const MAX_COPIED_SEGMENT_SECS: f64 = 30.0;
/// Copied video: no segment boundary this close to the end of the file.
const MIN_LAST_SEGMENT_SECS: f64 = 1.0;
/// Copied video: a restart seeks to this much before the keyframe that
/// starts its first segment (and after the keyframe before), then drops
/// everything before the seek point.
const SEEK_MARGIN_SECS: f64 = 0.1;
/// Copied video keeps the file's timestamps, moved later by this much so
/// that none is negative (B-frames and audio priming start just before
/// zero). Any constant works: players line up the timeline from the
/// segments themselves.
const COPY_TIMESTAMP_OFFSET: &str = "10";
/// Copied video: cut points given to one ffmpeg run. Command lines have a
/// length limit (32 767 characters on Windows); a run is replaced when it
/// gets past them, normally long after being stopped for running ahead.
const MAX_CUTS_PER_JOB: u32 = 1000;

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
    /// Copy the video unchanged instead of encoding it.
    pub copy_video: Option<CopiedVideo>,
    /// With copied video: copy the audio unchanged too, instead of
    /// converting it to AAC. The value is its HLS CODECS name.
    pub copy_audio: Option<String>,
}

/// Video copied into the stream as it is.
#[derive(Debug, Clone)]
pub struct CopiedVideo {
    /// The segments, which start on the video's keyframes.
    pub segments: Segments,
    /// The HLS CODECS name, e.g. "avc1.640029".
    pub codec: String,
    /// The file's bitrate in bits per second, if known.
    pub bitrate: Option<u64>,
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
        if let Some(copy) = &self.copy_video {
            let height = self.source_height.unwrap_or(1080);
            let estimate = match height {
                ..=720 => 5_000_000,
                721..=1088 => 15_000_000,
                _ => 40_000_000,
            };
            return copy.bitrate.filter(|b| *b > 0).unwrap_or(estimate);
        }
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

    /// The ffmpeg command line for copying the video (and maybe the audio)
    /// into segments from `start_segment`, and the segment after the last
    /// one it finishes. Segments are written as `<prefix><n>.part` and
    /// listed in `<prefix>segments.csv` once complete.
    pub fn copy_args(
        &self,
        segments: &Segments,
        input: &Path,
        out_dir: &Path,
        start_segment: u32,
        prefix: &str,
    ) -> (Vec<OsString>, u32) {
        let total = segments.count();
        let cuts = segments
            .keyframes
            .as_ref()
            .expect("copied video has keyframe segments");
        // Cut points are the starts of the segments after the first, up to
        // `last` (exclusive). When that isn't the end, the run's final
        // segment goes on to the end of the file and isn't used.
        let last = total.min(start_segment.saturating_add(MAX_CUTS_PER_JOB + 1));
        let end_segment = if last == total { total } else { last - 1 };
        // The segment muxer measures cut points from the first video packet
        // it gets, which is the keyframe starting `start_segment`.
        let base = match start_segment {
            0 => cuts.first,
            n => segments.start(n),
        };
        let mut times: Vec<String> = (start_segment + 1..last)
            .map(|i| format!("{:.6}", segments.start(i) - base))
            .collect();
        if times.is_empty() {
            // Only the last segment: a cut point that's never reached.
            times.push("1000000000".into());
        }

        let mut args: Vec<OsString> = Vec::new();
        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));
        push(&["-hide_banner", "-nostdin", "-loglevel", "warning", "-y"]);
        // The file's own timestamps throughout, so every run lines up.
        push(&["-copyts"]);
        if start_segment > 0 {
            let seek = cuts.seeks[start_segment as usize];
            push(&["-seek_timestamp", "1", "-ss", &format!("{seek:.6}")]);
        }
        args.push("-i".into());
        args.push(ffmpeg_file_arg(input));

        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));
        match self.video_stream {
            Some(index) => push(&["-map", &format!("0:{index}")]),
            None => push(&["-map", "0:v:0"]),
        }
        match self.audio_stream {
            Some(index) => push(&["-map", &format!("0:{index}")]),
            None => push(&["-an"]),
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);
        push(&["-c:v", "copy"]);
        if self.audio_stream.is_some() {
            match self.copy_audio {
                Some(_) => push(&["-c:a", "copy"]),
                None => push(&[
                    "-c:a",
                    "aac",
                    "-ac",
                    "2",
                    "-ar",
                    "48000",
                    "-b:a",
                    &format!("{}k", self.audio_bitrate_kbps),
                ]),
            }
        }
        if start_segment > 0 {
            // ffmpeg seeks to a keyframe at or before the seek point, often
            // the cluster before. Drop what comes before it, so the video
            // starts at the segment's keyframe.
            push(&["-copypriorss", "0"]);
        }
        push(&["-max_muxing_queue_size", "2048"]);
        push(&["-output_ts_offset", COPY_TIMESTAMP_OFFSET]);
        push(&[
            "-f",
            "segment",
            "-segment_format",
            "mpegts",
            "-segment_times",
            &times.join(","),
            "-segment_time_delta",
            "0.005",
            "-segment_start_number",
            &start_segment.to_string(),
            "-segment_list_type",
            "csv",
            "-segment_list",
        ]);
        args.push(
            out_dir
                .join(format!("{prefix}segments.csv"))
                .into_os_string(),
        );
        args.push(out_dir.join(format!("{prefix}%d.part")).into_os_string());
        (args, end_segment)
    }
}

/// The HLS CODECS name of a video stream that is copied, e.g. avc1.640029.
/// Files probed before levels were recorded get a level that fits their
/// resolution.
pub fn video_codec_name(stream: &StreamInfo) -> Option<String> {
    let height = stream.height.unwrap_or(1080);
    match stream.codec.as_deref()? {
        "h264" => {
            let (profile, constraints): (u8, u8) = match stream.profile.as_deref() {
                Some("Baseline") => (66, 0),
                Some("Constrained Baseline") => (66, 0x40),
                Some("Main") => (77, 0x40),
                Some("Extended") => (88, 0),
                Some("High 10" | "High 10 Intra") => (110, 0),
                Some("High 4:2:2" | "High 4:2:2 Intra") => (122, 0),
                Some("High 4:4:4 Predictive" | "High 4:4:4 Intra") => (244, 0),
                _ => (100, 0),
            };
            let level = stream.level.unwrap_or(match height {
                ..=576 => 30,
                577..=720 => 31,
                721..=1088 => 41,
                _ => 51,
            });
            Some(format!("avc1.{profile:02x}{constraints:02x}{level:02x}"))
        }
        "hevc" => {
            let main10 = stream.profile.as_deref() == Some("Main 10");
            let level = stream
                .level
                .unwrap_or(if height <= 1088 { 123 } else { 153 });
            Some(match main10 {
                true => format!("hvc1.2.4.L{level}.B0"),
                false => format!("hvc1.1.6.L{level}.B0"),
            })
        }
        _ => None,
    }
}

/// The HLS CODECS name of an audio stream that is copied.
pub fn audio_codec_name(stream: &StreamInfo) -> Option<String> {
    let name = match stream.codec.as_deref()? {
        "aac" => match stream.profile.as_deref() {
            Some("HE-AAC") => "mp4a.40.5",
            Some("HE-AACv2") => "mp4a.40.29",
            _ => "mp4a.40.2",
        },
        "mp3" => "mp4a.40.34",
        "ac3" => "ac-3",
        "eac3" => "ec-3",
        _ => return None,
    };
    Some(name.to_string())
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

/// Where a stream's segments start.
#[derive(Debug, Clone, PartialEq)]
pub struct Segments {
    /// Start of every segment in seconds on the playlist's timeline, which
    /// is the file's own. The first is 0.
    starts: Vec<f64>,
    duration: f64,
    /// EXT-X-TARGETDURATION.
    target: u32,
    /// Set when the segments start on the video's keyframes.
    keyframes: Option<KeyframeCuts>,
}

#[derive(Debug, Clone, PartialEq)]
struct KeyframeCuts {
    /// The first keyframe, where the video of a run from the start begins.
    first: f64,
    /// Per segment, where ffmpeg seeks to so that it begins at the keyframe
    /// starting the segment: a little before it, and after the keyframe
    /// before.
    seeks: Vec<f64>,
}

impl Segments {
    /// Segments of `segment_secs` for encoded video, which has keyframes
    /// forced on every boundary.
    pub fn fixed(duration: f64, segment_secs: u32) -> Self {
        let count = segment_count(duration, segment_secs);
        Self {
            starts: (0..count).map(|i| i as f64 * segment_secs as f64).collect(),
            duration,
            target: segment_secs + 1,
            keyframes: None,
        }
    }

    /// Segments of at least `segment_secs` that start on `keyframes` (in
    /// seconds, ascending), for copied video. Fails, with the reason, when
    /// the keyframes are too far apart.
    pub fn at_keyframes(
        keyframes: &[f64],
        duration: f64,
        segment_secs: u32,
    ) -> Result<Self, String> {
        let keyframes: Vec<f64> = keyframes
            .iter()
            .copied()
            .filter(|t| *t < duration)
            .collect();
        let Some(&first) = keyframes.first() else {
            return Err("the file's index lists no keyframes".into());
        };
        let target = segment_secs as f64;
        let mut starts = vec![0.0];
        let mut seeks = vec![0.0];
        let mut previous = first;
        for &keyframe in &keyframes[1..] {
            let segment_start = *starts.last().unwrap_or(&0.0);
            if keyframe - segment_start >= target && duration - keyframe >= MIN_LAST_SEGMENT_SECS {
                starts.push(keyframe);
                seeks.push(keyframe - SEEK_MARGIN_SECS.min((keyframe - previous) / 2.0));
            }
            previous = keyframe;
        }
        let mut segments = Self {
            starts,
            duration,
            target: 0,
            keyframes: Some(KeyframeCuts { first, seeks }),
        };
        let longest = (0..segments.count())
            .map(|i| segments.length(i))
            .fold(0.0, f64::max);
        if longest > MAX_COPIED_SEGMENT_SECS {
            return Err(format!(
                "the video's keyframes are up to {longest:.0} seconds apart"
            ));
        }
        segments.target = (longest.ceil() as u32).max(1);
        Ok(segments)
    }

    pub fn count(&self) -> u32 {
        self.starts.len() as u32
    }

    /// Start of a segment in seconds; the end of the file past the last.
    pub fn start(&self, index: u32) -> f64 {
        self.starts
            .get(index as usize)
            .copied()
            .unwrap_or(self.duration)
    }

    pub fn length(&self, index: u32) -> f64 {
        self.start(index + 1) - self.start(index)
    }

    /// The segment playing at `time` seconds.
    pub fn index_at(&self, time: f64) -> u32 {
        let after = self.starts.partition_point(|start| *start <= time);
        after.saturating_sub(1) as u32
    }

    /// The VOD media playlist listing every segment.
    pub fn playlist(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n",
            self.target
        );
        for i in 0..self.count() {
            let _ = write!(out, "#EXTINF:{:.6},\n{i}.ts\n", self.length(i));
        }
        out.push_str("#EXT-X-ENDLIST\n");
        out
    }
}

/// The VOD media playlist for fixed-length segments.
pub fn media_playlist(duration: f64, segment_secs: u32) -> String {
    Segments::fixed(duration, segment_secs).playlist()
}

/// The master playlist pointing at the single variant.
pub fn master_playlist(plan: &TranscodePlan) -> String {
    let mut info = format!("BANDWIDTH={}", plan.bandwidth_bps());
    let (size, video, audio) = match &plan.copy_video {
        Some(copy) => (
            plan.source_width.zip(plan.source_height),
            copy.codec.as_str(),
            plan.copy_audio.as_deref().unwrap_or("mp4a.40.2"),
        ),
        None => (plan.output_size(), "avc1.640028", "mp4a.40.2"),
    };
    if let Some((w, h)) = size {
        let _ = write!(info, ",RESOLUTION={w}x{h}");
    }
    let codecs = match plan.audio_stream {
        Some(_) => format!("{video},{audio}"),
        None => video.to_string(),
    };
    let _ = write!(info, ",CODECS=\"{codecs}\"");
    format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-STREAM-INF:{info}\nmain.m3u8\n")
}

struct Job {
    child: Child,
    start_segment: u32,
    /// The segment after the last one this job produces.
    end_segment: u32,
    /// The lowest segment index (>= start) that doesn't exist yet.
    next_missing: u32,
    /// Decoding on the graphics card.
    on_card: bool,
    started: Instant,
    /// Set for jobs copying the video.
    copy: Option<CopyJob>,
}

/// A job copying video writes segments under temporary names and lists
/// each one when it's complete; they get their real names from that list.
struct CopyJob {
    /// Starts the names of the job's files, so jobs never share one.
    prefix: String,
    /// Lines of the job's segment list already handled.
    listed: usize,
}

/// One transcoded stream of one playback session.
pub struct HlsStream {
    pub dir: PathBuf,
    pub input: PathBuf,
    pub plan: TranscodePlan,
    pub duration: f64,
    pub segments: Segments,
    pub total_segments: u32,
    transcoder: Transcoder,
    /// Set when decoding on the card failed; later jobs run on the processor.
    on_processor: AtomicBool,
    job: Mutex<Option<Job>>,
    jobs_started: AtomicU32,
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
        let segments = match &plan.copy_video {
            Some(copy) => copy.segments.clone(),
            None => Segments::fixed(duration, plan.segment_secs),
        };
        let total_segments = segments.count();
        Self {
            dir,
            input,
            plan,
            duration,
            segments,
            total_segments,
            transcoder,
            on_processor: AtomicBool::new(false),
            job: Mutex::new(None),
            jobs_started: AtomicU32::new(0),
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
                    self.advance(job).await;
                    let card_failed = self.card_failed(job).await;
                    let running = matches!(job.child.try_wait(), Ok(None));
                    card_failed
                        || !(running
                            && index >= job.start_segment
                            && index < job.end_segment
                            && index <= job.next_missing + LOOKAHEAD_SEGMENTS)
                }
                None => true,
            };
            if restart {
                if let Some(old) = job.take() {
                    self.retire(old).await;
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
                        self.advance(job).await;
                        if self.card_failed(job).await {
                            // Start again where the failed job started, on
                            // the processor, and give it the full wait.
                            let start = job.start_segment.min(index);
                            if let Some(old) = slot.take() {
                                self.retire(old).await;
                            }
                            *slot = Some(self.spawn(start).await?);
                            deadline = tokio::time::Instant::now() + SEGMENT_WAIT;
                            continue;
                        }
                        if let Ok(Some(status)) = job.child.try_wait() {
                            // Segments it finished just before exiting.
                            self.advance(job).await;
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
        let (args, end_segment, copy) = match &self.plan.copy_video {
            Some(_) => {
                let number = self.jobs_started.fetch_add(1, Ordering::Relaxed);
                let prefix = format!("j{number}-");
                let (args, end) = self.plan.copy_args(
                    &self.segments,
                    &self.input,
                    &self.dir,
                    start_segment,
                    &prefix,
                );
                (args, end, Some(CopyJob { prefix, listed: 0 }))
            }
            None => {
                let args = match fell_back {
                    false => self.plan.ffmpeg_args(&self.input, &self.dir, start_segment),
                    true => {
                        self.plan
                            .on_processor()
                            .ffmpeg_args(&self.input, &self.dir, start_segment)
                    }
                };
                (args, self.total_segments, None)
            }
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
            end_segment,
            next_missing: start_segment,
            on_card,
            started: Instant::now(),
            copy,
        })
    }

    /// Notes the segments a job has finished: moves `next_missing` past
    /// them, after giving a copying job's segments their real names.
    async fn advance(&self, job: &mut Job) {
        if let Some(copy) = &mut job.copy {
            collect_finished(&self.dir, copy).await;
        }
        while job.next_missing < job.end_segment && self.segment_path(job.next_missing).is_file() {
            job.next_missing += 1;
        }
    }

    /// Stops a job. A copying job's finished segments are kept and its
    /// unfinished one is deleted.
    async fn retire(&self, mut job: Job) {
        let _ = job.child.kill().await;
        let Some(copy) = &mut job.copy else {
            return;
        };
        collect_finished(&self.dir, copy).await;
        let prefix = copy.prefix.clone();
        if let Ok(mut entries) = tokio::fs::read_dir(&self.dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                if entry.file_name().to_string_lossy().starts_with(&prefix) {
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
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
        let last_requested = self.last_requested.load(Ordering::Relaxed);
        let playing_at = self.segments.start(last_requested);
        {
            let mut job = self.job.lock().await;
            if let Some(current) = job.as_mut() {
                self.advance(current).await;
                if self.card_failed(current).await {
                    // Carry on from the same segment on the processor, for
                    // whoever is waiting for it.
                    let start = current.start_segment;
                    if let Some(old) = job.take() {
                        self.retire(old).await;
                    }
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
                let too_far_ahead =
                    self.segments.start(current.next_missing) > playing_at + MAX_AHEAD_SECS as f64;
                // A copying job past its cut points only writes one long
                // segment that isn't used.
                let past_end = current.next_missing >= current.end_segment;
                if (idle || too_far_ahead || finished || past_end)
                    && let Some(old) = job.take()
                {
                    self.retire(old).await;
                }
            }
        }

        let keep_from = self.segments.index_at(playing_at - KEEP_BEHIND_SECS as f64);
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

/// Gives the segments a copying job has listed as complete their real
/// names. Only whole lines count: ffmpeg may be writing the next one.
async fn collect_finished(dir: &Path, copy: &mut CopyJob) {
    let list = dir.join(format!("{}segments.csv", copy.prefix));
    let Ok(text) = tokio::fs::read_to_string(&list).await else {
        return;
    };
    for line in text.split_inclusive('\n').skip(copy.listed) {
        if !line.ends_with('\n') {
            break;
        }
        let name = line.split(',').next().unwrap_or_default().trim();
        let index = name
            .strip_prefix(copy.prefix.as_str())
            .and_then(|n| n.strip_suffix(".part"))
            .and_then(|n| n.parse::<u32>().ok());
        if let Some(index) = index {
            let part = dir.join(name);
            let target = dir.join(format!("{index}.ts"));
            if target.is_file() {
                // An earlier job made the same segment.
                let _ = tokio::fs::remove_file(&part).await;
            } else if part.is_file() && tokio::fs::rename(&part, &target).await.is_err() {
                // ffmpeg may still have it open (Windows); next time.
                break;
            }
        }
        copy.listed += 1;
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
            copy_video: None,
            copy_audio: None,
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

    /// Keyframes like an encoder places them at scene changes.
    const KEYFRAMES: [f64; 13] = [
        0.0, 2.503, 4.004, 9.301, 13.013, 20.103, 21.021, 27.736, 33.033, 34.535, 41.041, 48.215,
        55.013,
    ];

    #[test]
    fn cuts_segments_at_keyframes() {
        let segments = Segments::at_keyframes(&KEYFRAMES, 60.019, 6).unwrap();
        let starts: Vec<f64> = (0..segments.count()).map(|i| segments.start(i)).collect();
        assert_eq!(
            starts,
            [0.0, 9.301, 20.103, 27.736, 34.535, 41.041, 48.215, 55.013]
        );
        let cuts = segments.keyframes.as_ref().unwrap();
        // Seeks land just before the keyframe, and after the one before.
        assert!((cuts.seeks[1] - 9.201).abs() < 1e-9);
        assert_eq!(cuts.seeks.len(), 8);
        assert_eq!(segments.index_at(0.0), 0);
        assert_eq!(segments.index_at(9.3), 0);
        assert_eq!(segments.index_at(9.301), 1);
        assert_eq!(segments.index_at(59.0), 7);

        let playlist = segments.playlist();
        assert!(
            playlist.contains("#EXT-X-TARGETDURATION:11\n"),
            "{playlist}"
        );
        assert!(playlist.contains("#EXTINF:9.301000,\n0.ts\n#EXTINF:10.802000,\n1.ts\n"));
        assert!(
            playlist.contains("#EXTINF:5.006000,\n7.ts\n#EXT-X-ENDLIST\n"),
            "{playlist}"
        );

        // Keyframes close together: one at least every 6 seconds.
        let dense: Vec<f64> = (0..100).map(|i| i as f64 * 1.001).collect();
        let segments = Segments::at_keyframes(&dense, 100.0, 6).unwrap();
        assert!((0..segments.count() - 1).all(|i| (segments.length(i) - 6.006).abs() < 1e-9));
        // Not a sliver at the end.
        assert!(segments.length(segments.count() - 1) >= MIN_LAST_SEGMENT_SECS);
        let cuts = segments.keyframes.as_ref().unwrap();
        assert!((cuts.seeks[1] - (6.006 - 0.1)).abs() < 1e-9);

        // Keyframes 0.1 s apart: seeking stays after the one before.
        let close = [0.0, 6.0, 6.1, 12.1, 12.15, 20.0];
        let segments = Segments::at_keyframes(&close, 30.0, 6).unwrap();
        let cuts = segments.keyframes.as_ref().unwrap();
        assert_eq!(segments.start(2), 12.1);
        assert!((cuts.seeks[2] - 12.0).abs() < 1e-9, "{:?}", cuts.seeks);
    }

    #[test]
    fn refuses_keyframes_far_apart() {
        let err = Segments::at_keyframes(&[0.0, 40.0, 50.0], 60.0, 6).unwrap_err();
        assert!(err.contains("40 seconds"), "{err}");
        // Nothing after the first keyframe for most of the file.
        assert!(Segments::at_keyframes(&[0.0], 600.0, 6).is_err());
        assert!(Segments::at_keyframes(&[], 600.0, 6).is_err());
        assert!(Segments::at_keyframes(&[0.0, 5.0], 10.0, 6).is_ok());
    }

    fn copy_plan(copy_audio: bool) -> TranscodePlan {
        TranscodePlan {
            source_width: Some(1920),
            source_height: Some(1080),
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&KEYFRAMES, 60.019, 6).unwrap(),
                codec: "avc1.640029".into(),
                bitrate: Some(12_000_000),
            }),
            copy_audio: copy_audio.then(|| "ac-3".into()),
            ..plan()
        }
    }

    fn copy_args(plan: &TranscodePlan, start: u32) -> (Vec<String>, u32) {
        let segments = &plan.copy_video.as_ref().unwrap().segments;
        let (args, end) = plan.copy_args(
            segments,
            Path::new("/m/movie.mkv"),
            Path::new("/t/abc"),
            start,
            "j2-",
        );
        let args = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        (args, end)
    }

    #[test]
    fn copies_from_the_start() {
        let (args, end) = copy_args(&copy_plan(false), 0);
        assert_eq!(end, 8);
        let joined = args.join(" ");
        assert!(
            joined.starts_with(
                "-hide_banner -nostdin -loglevel warning -y -copyts -i file:/m/movie.mkv \
                 -map 0:0 -map 0:1 -sn -dn -map_metadata -1 -map_chapters -1 -c:v copy \
                 -c:a aac -ac 2 -ar 48000 -b:a 192k -max_muxing_queue_size 2048 \
                 -output_ts_offset 10 -f segment -segment_format mpegts"
            ),
            "{joined}"
        );
        assert_eq!(
            value_of(&args, "-segment_times"),
            "9.301000,20.103000,27.736000,34.535000,41.041000,48.215000,55.013000"
        );
        assert_eq!(value_of(&args, "-segment_start_number"), "0");
        let out = Path::new("/t/abc");
        assert_eq!(
            value_of(&args, "-segment_list"),
            out.join("j2-segments.csv").display().to_string()
        );
        assert_eq!(
            args.last().unwrap(),
            &out.join("j2-%d.part").display().to_string()
        );
        assert!(!joined.contains("-ss"));
        assert!(!joined.contains("copypriorss"));
        assert!(!joined.contains("hwaccel") && !joined.contains("-vf"));
    }

    #[test]
    fn copies_from_a_keyframe_after_seeking() {
        let (args, end) = copy_args(&copy_plan(true), 3);
        assert_eq!(end, 8);
        let joined = args.join(" ");
        assert!(
            joined.contains("-copyts -seek_timestamp 1 -ss 27.636000 -i file:/m/movie.mkv"),
            "{joined}"
        );
        assert!(
            joined.contains("-c:v copy -c:a copy -copypriorss 0"),
            "{joined}"
        );
        // Cut points count from the segment's own keyframe.
        assert_eq!(
            value_of(&args, "-segment_times"),
            "6.799000,13.305000,20.479000,27.277000"
        );
        assert_eq!(value_of(&args, "-segment_start_number"), "3");

        // The last segment: nothing to cut.
        let (args, end) = copy_args(&copy_plan(true), 7);
        assert_eq!(end, 8);
        assert_eq!(value_of(&args, "-segment_times"), "1000000000");
    }

    #[test]
    fn copies_long_files_in_stretches() {
        // Five and a half hours.
        let keyframes: Vec<f64> = (0..10_000).map(|i| i as f64 * 2.0).collect();
        let plan = TranscodePlan {
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&keyframes, 20_000.0, 6).unwrap(),
                codec: "avc1.640029".into(),
                bitrate: None,
            }),
            ..plan()
        };
        let (args, end) = copy_args(&plan, 10);
        let times = value_of(&args, "-segment_times");
        assert_eq!(times.split(',').count(), MAX_CUTS_PER_JOB as usize);
        // The run's last segment goes on to the end of the file, so the
        // run is only trusted up to the one before.
        assert_eq!(end, 10 + MAX_CUTS_PER_JOB);
        assert!(times.starts_with("6.000000,12.000000,"));
        assert!(args.join(" ").len() < 20_000);
        // Near the end, the rest of the file.
        let total = plan.copy_video.as_ref().unwrap().segments.count();
        let (args, end) = copy_args(&plan, total - 500);
        assert_eq!(end, total);
        assert_eq!(value_of(&args, "-segment_times").split(',').count(), 499);
    }

    #[test]
    fn describes_copied_streams() {
        let master = master_playlist(&copy_plan(true));
        assert!(
            master.contains("BANDWIDTH=12000000,RESOLUTION=1920x1080"),
            "{master}"
        );
        assert!(master.contains("CODECS=\"avc1.640029,ac-3\""), "{master}");
        let master = master_playlist(&copy_plan(false));
        assert!(
            master.contains("CODECS=\"avc1.640029,mp4a.40.2\""),
            "{master}"
        );
        // Encoded video keeps its description.
        assert!(master_playlist(&plan()).contains("CODECS=\"avc1.640028,mp4a.40.2\""));

        let stream =
            |codec: &str, profile: Option<&str>, level: Option<i64>, height: i64| StreamInfo {
                index: 0,
                kind: "video".into(),
                codec: Some(codec.into()),
                profile: profile.map(Into::into),
                language: None,
                title: None,
                default: false,
                forced: false,
                hearing_impaired: false,
                channels: None,
                width: None,
                height: Some(height),
                pix_fmt: None,
                level,
                color_transfer: None,
            };
        let video = |codec, profile, level, height| {
            video_codec_name(&stream(codec, profile, level, height))
        };
        assert_eq!(
            video("h264", Some("High"), Some(41), 1080).unwrap(),
            "avc1.640029"
        );
        assert_eq!(
            video("h264", Some("Main"), Some(30), 360).unwrap(),
            "avc1.4d401e"
        );
        assert_eq!(
            video("h264", Some("Constrained Baseline"), Some(31), 720).unwrap(),
            "avc1.42401f"
        );
        // Probed before levels were recorded.
        assert_eq!(
            video("h264", Some("High"), None, 2160).unwrap(),
            "avc1.640033"
        );
        assert_eq!(
            video("hevc", Some("Main 10"), Some(153), 2160).unwrap(),
            "hvc1.2.4.L153.B0"
        );
        assert_eq!(
            video("hevc", Some("Main"), None, 1080).unwrap(),
            "hvc1.1.6.L123.B0"
        );
        assert_eq!(video("vp9", None, None, 1080), None);

        let audio = |codec: &str, profile: Option<&str>| {
            audio_codec_name(&StreamInfo {
                kind: "audio".into(),
                ..stream(codec, profile, None, 0)
            })
        };
        assert_eq!(audio("aac", Some("LC")).unwrap(), "mp4a.40.2");
        assert_eq!(audio("aac", Some("HE-AAC")).unwrap(), "mp4a.40.5");
        assert_eq!(audio("eac3", None).unwrap(), "ec-3");
        assert_eq!(audio("dts", None), None);
    }

    #[tokio::test]
    async fn names_finished_segments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        for name in ["j1-4.part", "j1-5.part", "j1-6.part", "5.ts"] {
            std::fs::write(path.join(name), name).unwrap();
        }
        // ffmpeg is still writing the third line.
        std::fs::write(
            path.join("j1-segments.csv"),
            "j1-4.part,0.0,6.0\nj1-5.part,6.0,12.0\nj1-6.pa",
        )
        .unwrap();
        let mut copy = CopyJob {
            prefix: "j1-".into(),
            listed: 0,
        };
        collect_finished(path, &mut copy).await;
        assert_eq!(copy.listed, 2);
        assert_eq!(
            std::fs::read_to_string(path.join("4.ts")).unwrap(),
            "j1-4.part"
        );
        // 5 existed already: the copy is dropped.
        assert_eq!(std::fs::read_to_string(path.join("5.ts")).unwrap(), "5.ts");
        assert!(!path.join("j1-5.part").exists());
        assert!(path.join("j1-6.part").exists() && !path.join("6.ts").exists());

        std::fs::write(
            path.join("j1-segments.csv"),
            "j1-4.part,0.0,6.0\nj1-5.part,6.0,12.0\nj1-6.part,12.0,18.0\n",
        )
        .unwrap();
        collect_finished(path, &mut copy).await;
        assert_eq!(copy.listed, 3);
        assert!(path.join("6.ts").exists());
    }
}
