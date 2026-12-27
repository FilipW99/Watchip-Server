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
//! read from its index when the session starts (or, for files without one,
//! found by reading the whole file once): the playlist is still complete up
//! front, with segments of slightly different lengths. ffmpeg's segment
//! muxer cuts at exactly those keyframes, and restarts after a seek begin
//! at the keyframe that starts the segment. Copied H.264 goes into MPEG-TS
//! segments; HEVC into fragmented MP4 ones, which share one initialization
//! segment, as hls.js and Apple's players take HEVC no other way.
//!
//! ffmpeg writes nothing until the audio track's first frame arrives, so a
//! track that starts a minute into the file would hold up the first segment
//! for as long as reading (and decoding) that minute takes. Jobs starting
//! before such a track play silence instead, and stop at the segment where
//! the track begins; the job from there fills the rest of that segment with
//! silence.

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
use crate::media::probe::{self, StreamInfo};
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
/// segment, and hasn't encoded a frame for this long, has failed: ffmpeg
/// doesn't recover by itself, and some formats keep it running without
/// producing anything.
const CARD_STALL: Duration = Duration::from_secs(10);
/// Where ffmpeg lists the video frames it encodes, in the session's folder,
/// for jobs on the card (see `CudaFilters::frame_log`).
const FRAME_LOG: &str = "encoded-frames.txt";

/// Audio that starts this much after a job's start is filled in with
/// silence. Less is left as it is: players cope with that.
const LATE_AUDIO_SECS: f64 = 0.5;
/// Silence, in the format the audio is converted to.
const SILENCE: &str = "anullsrc=r=48000:cl=stereo";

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
/// A packet that should start at a time is taken to if it starts this
/// close to it: times read back from segments are rounded.
const PACKET_TIME_TOLERANCE_SECS: f64 = 0.001;
/// A run carries the audio on from the segment before only if that ends
/// this close to the run's first keyframe; anything further off can't be
/// right (see `TranscodePlan::copy_args`).
const MAX_CARRY_ON_SECS: f64 = 2.0;
/// Copied video from a file without a seek index (MPEG-TS, AVI): ffmpeg
/// finds a time by searching the file, and the audio near that point can
/// lie before or after the video in the file. A restart begins its video at
/// least this long before the segment it's for, and the stretch before the
/// segment is thrown away, so that the segment's audio is all there.
const AUDIO_PREROLL_SECS: f64 = 2.0;
/// How far after a keyframe a restart into a file without a seek index
/// seeks to, so that the video starts with the keyframe after it.
const AFTER_KEYFRAME_SECS: f64 = 0.01;
/// Copied video keeps the file's timestamps, moved later by this much so
/// that none is negative (B-frames and audio priming start just before
/// zero). Any constant works: players line up the timeline from the
/// segments themselves.
const COPY_TIMESTAMP_OFFSET: &str = "10";
/// ffmpeg's MPEG-TS muxer starts timestamps this much late (its default
/// mux delay, twice), copied or not.
const MPEGTS_DELAY_SECS: f64 = 1.4;
/// Copied video: cut points given to one ffmpeg run. Command lines have a
/// length limit (32 767 characters on Windows); a run is replaced when it
/// gets past them, normally long after being stopped for running ahead.
const MAX_CUTS_PER_JOB: u32 = 1000;

/// Fragmented MP4 segments: written as standalone files (each with its own
/// copy of the initialization segment, which is served once), keeping the
/// file's timestamps in the fragments' decode times. Without an edit list
/// and without shifting to zero, those line up across segments and runs.
const FMP4_OPTIONS: &str = "movflags=+frag_keyframe+empty_moov+default_base_moof+frag_discont:\
                            use_editlist=0:avoid_negative_ts=disabled";
/// The initialization segment of fragmented MP4 streams, in the session's
/// folder and in the playlist.
pub const INIT_SEGMENT: &str = "init.mp4";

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
    /// A VobSub subtitle: its `.idx` index file, the `.sub` file with the
    /// pictures (when it isn't simply the index's name with `.sub`), and
    /// which of the index's languages (ffmpeg's stream number).
    VobSub {
        index: PathBuf,
        pictures: Option<PathBuf>,
        stream: usize,
    },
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
    /// Where the audio track starts, in seconds from the start of the file:
    /// 0 when it starts with the video (or that isn't known), infinite when
    /// it has no packets at all.
    pub audio_start_secs: f64,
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
    /// How the segments are packaged.
    pub format: SegmentFormat,
    /// Have ffmpeg make up the video's presentation timestamps, which AVI
    /// files don't store. The keyframe times were found the same way.
    pub generate_pts: bool,
    /// What the master playlist says about the video's range and frame
    /// rate. `None` leaves both out.
    pub labels: Option<VideoLabels>,
}

/// `VIDEO-RANGE` and `FRAME-RATE` of copied video, which always go together:
/// Apple's players refuse HDR10 (PQ) video unless they're told both, and
/// refuse HLG, which plays without either, when told only the range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoLabels {
    /// "SDR", "PQ" or "HLG".
    pub range: &'static str,
    /// Frames per second. It needn't be exact: Apple's player took a
    /// 23.976 fps clip labelled 24, 25 or 60.
    pub frame_rate: f64,
}

impl VideoLabels {
    /// Taken for files whose frame rate can't be found out; the most
    /// common one for films and series.
    pub const USUAL_FRAME_RATE: f64 = 24_000.0 / 1001.0;

    pub fn new(stream: &StreamInfo, frame_rate: f64) -> Self {
        let range = match stream.color_transfer.as_deref() {
            Some("smpte2084") => "PQ",
            Some("arib-std-b67") => "HLG",
            _ => "SDR",
        };
        Self { range, frame_rate }
    }
}

/// How a stream's segments are packaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentFormat {
    /// MPEG-TS (`N.ts`): encoded video, and copied H.264.
    Ts,
    /// Fragmented MP4 (`init.mp4`, then `N.m4s`): copied HEVC, which hls.js
    /// and Apple's players only take this way.
    Fmp4,
}

impl SegmentFormat {
    /// The format copied video in `codec` (ffprobe's name) goes into.
    pub fn for_codec(codec: &str) -> Self {
        match codec {
            "hevc" => Self::Fmp4,
            _ => Self::Ts,
        }
    }

    /// The file extension of media segments.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Ts => "ts",
            Self::Fmp4 => "m4s",
        }
    }
}

/// Where a video's keyframes are, as copying it needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Keyframes {
    /// Times in seconds on the file's own timeline (as ffmpeg reports them),
    /// ascending.
    pub times: Vec<f64>,
    /// Where playback starts on the file's timeline: ffmpeg's start time for
    /// files read through, 0 for files with an index.
    pub origin: f64,
    pub source: KeyframeSource,
    /// How much data lies between the keyframes, when the index says.
    pub bytes: Option<IndexBytes>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyframeSource {
    /// The file's seek index (Matroska Cues, MP4 sample tables), which
    /// ffmpeg also seeks with: a seek lands on the keyframe before.
    Index,
    /// Reading the whole file. ffmpeg finds a time in such a file by
    /// searching, so restarts begin a little earlier (see
    /// `AUDIO_PREROLL_SECS`).
    Scan,
}

pub use crate::media::keyframes::Bytes as IndexBytes;

/// Video processing on an NVIDIA card: decoding with `-hwaccel cuda`,
/// scaling with `scale_cuda`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CudaFilters {
    /// Convert HDR to SDR on the card too, with `tonemap_cuda`.
    pub tonemap: bool,
    /// Have ffmpeg list the frames it encodes (`-stats_enc_post`, ffmpeg 6.1
    /// and later), so that a slow first segment isn't taken for a card that
    /// stalled. ffmpeg's `-progress` reports stay silent until the first
    /// segment's audio arrives.
    pub frame_log: bool,
}

/// Where a job's audio comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobAudio {
    /// No audio track was chosen.
    None,
    /// The audio track.
    Track,
    /// The audio track, which starts during the job's first segment, after
    /// silence.
    Padded,
    /// Silence: the audio track starts in segment `until` or later. The job
    /// stops there.
    Silence { until: u32 },
}

/// The ffmpeg that runs a stream's transcodes.
#[derive(Debug, Clone)]
pub struct Transcoder {
    pub ffmpeg: PathBuf,
    /// Reads back finished segments (see `HlsStream::previous_audio_end`).
    pub ffprobe: PathBuf,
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

    /// The stream's BANDWIDTH: for copied video the peak bitrate of a
    /// segment, as HLS asks (Apple's players complain about segments over
    /// it), plus the audio and what the container adds.
    pub fn bandwidth_bps(&self) -> u64 {
        if let Some(copy) = &self.copy_video {
            let average = copy.bitrate.filter(|b| *b > 0);
            let video = match (copy.segments.peak_bps(), average) {
                (Some(peak), average) => peak.max(average.unwrap_or(0)),
                // Without sizes in the index: twice the average, a guess
                // that stays above most peaks.
                (None, Some(average)) => average * 2,
                (None, None) => match self.source_height.unwrap_or(1080) {
                    ..=720 => 10_000_000,
                    721..=1088 => 30_000_000,
                    _ => 80_000_000,
                },
            };
            let audio = match (self.audio_stream, self.copy_audio.as_deref()) {
                (None, _) => 0,
                (Some(_), None) => self.audio_bitrate_kbps as u64 * 1000,
                // Copied audio at the most its format usually takes.
                (Some(_), Some("ec-3")) => 1_536_000,
                (Some(_), Some("ac-3")) => 640_000,
                (Some(_), Some(_)) => 512_000,
            };
            return (video + audio) * 21 / 20;
        }
        let audio = if self.audio_stream.is_some() {
            self.audio_bitrate_kbps as u64
        } else {
            0
        };
        (self.video_bitrate_kbps() as u64 + audio) * 1000
    }

    /// Where the playlist starts in the segments' timestamps, in MPEG-TS
    /// units (90 kHz): WebVTT renditions map their cue times to it with
    /// X-TIMESTAMP-MAP, since players line subtitles up by timestamp.
    pub fn playlist_start_90k(&self) -> u64 {
        let (start, format) = match &self.copy_video {
            // Encoded segments count from zero.
            None => (0.0, SegmentFormat::Ts),
            // Copied ones keep the file's timestamps, moved later.
            Some(copy) => (
                copy.segments.origin() + COPY_TIMESTAMP_OFFSET.parse::<f64>().unwrap_or(0.0),
                copy.format,
            ),
        };
        let delay = match format {
            SegmentFormat::Ts => MPEGTS_DELAY_SECS,
            SegmentFormat::Fmp4 => 0.0,
        };
        ((start + delay) * 90_000.0).round() as u64
    }

    /// How much later than on the file's timeline copied segments'
    /// timestamps are: the offset they're given, plus the MPEG-TS muxer's
    /// delay.
    fn copied_timestamp_shift(&self) -> f64 {
        let delay = match self.segment_format() {
            SegmentFormat::Ts => MPEGTS_DELAY_SECS,
            SegmentFormat::Fmp4 => 0.0,
        };
        COPY_TIMESTAMP_OFFSET.parse::<f64>().unwrap_or(0.0) + delay
    }

    /// How the stream's segments are packaged.
    pub fn segment_format(&self) -> SegmentFormat {
        self.copy_video
            .as_ref()
            .map_or(SegmentFormat::Ts, |copy| copy.format)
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

    /// Where the audio of a job starting at `start_segment` comes from.
    fn job_audio(&self, segments: &Segments, start_segment: u32) -> JobAudio {
        if self.audio_stream.is_none() {
            return JobAudio::None;
        }
        let late_by = self.audio_start_secs - segments.start(start_segment);
        // Copied audio can't be padded with silence; it isn't copied when it
        // starts late.
        if self.copy_audio.is_some() || !audio_starts_late(late_by) {
            return JobAudio::Track;
        }
        let until = match self.audio_start_secs < segments.duration {
            true => segments.index_at(self.audio_start_secs),
            false => segments.count(),
        };
        match until > start_segment {
            true => JobAudio::Silence { until },
            false => JobAudio::Padded,
        }
    }

    /// The ffmpeg command line for producing segments from `start_segment`,
    /// and the segment after the last one it produces.
    pub fn ffmpeg_args(
        &self,
        segments: &Segments,
        input: &Path,
        out_dir: &Path,
        start_segment: u32,
    ) -> (Vec<OsString>, u32) {
        let seg = self.segment_secs;
        let start_secs = start_segment as u64 * seg as u64;
        let audio = self.job_audio(segments, start_segment);
        let end_segment = match audio {
            JobAudio::Silence { until } => until,
            _ => segments.count(),
        };
        let length = segments.start(end_segment) - segments.start(start_segment);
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
            Some(BurnIn::VobSub {
                index,
                pictures,
                stream,
            }) => {
                // The index lists every picture's time, so ffmpeg seeks in
                // it exactly, to the picture showing at the start position.
                // That picture starts before the position, so it is kept
                // rather than cut off as -ss normally would (-noaccurate_seek);
                // -seek_timestamp keeps the times as they are in the file.
                args.extend(["-f", "vobsub"].map(OsString::from));
                if let Some(pictures) = pictures {
                    args.push("-sub_name".into());
                    args.push(ffmpeg_file_arg(pictures));
                }
                if start_secs > 0 {
                    args.extend(
                        ["-noaccurate_seek", "-seek_timestamp", "1", "-ss"].map(OsString::from),
                    );
                    args.push(start_secs.to_string().into());
                }
                args.push("-i".into());
                args.push(ffmpeg_file_arg(index));
                Some(format!("1:s:{stream}"))
            }
            None => None,
        };
        let silence_input = match audio {
            JobAudio::Silence { .. } => {
                let index = match &self.burn_in {
                    Some(BurnIn::File(_) | BurnIn::VobSub { .. }) => 2,
                    _ => 1,
                };
                args.extend(["-f", "lavfi", "-i"].map(OsString::from));
                args.push(format!("{SILENCE}:d={length:.6}").into());
                Some(index)
            }
            _ => None,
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
        match (silence_input, self.audio_stream) {
            (Some(input), _) => push(&["-map", &format!("{input}:a:0")]),
            (None, Some(index)) => push(&["-map", &format!("0:{index}")]),
            (None, None) => push(&["-an"]),
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);

        if subtitle_input.is_none() {
            push(&["-vf", &self.video_filter(false)]);
        }
        let encoder_args = self.encoder_args();
        push(&encoder_args.iter().map(String::as_str).collect::<Vec<_>>());
        push(&["-force_key_frames", &format!("expr:gte(t,n_forced*{seg})")]);
        if self.cuda.is_some_and(|cuda| cuda.frame_log) {
            let log = out_dir.join(FRAME_LOG);
            push(&["-stats_enc_post:v:0", &log.to_string_lossy()]);
            push(&["-stats_enc_post_fmt:v:0", "{n}"]);
        }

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
        if audio == JobAudio::Padded {
            // The job starts at zero after seeking.
            push(&["-af", &padding_filter(0.0)]);
        }

        push(&["-max_muxing_queue_size", "2048"]);
        if let JobAudio::Silence { .. } = audio {
            push(&["-t", &format!("{length:.6}")]);
        }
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
        (args, end_segment)
    }

    /// The ffmpeg command line for copying the video (and maybe the audio)
    /// into segments from `start_segment`, and the segment after the last
    /// one it finishes. Segments are written as `<prefix><n>.part` and
    /// listed in `<prefix>segments.csv` once complete. When the run begins
    /// before its first segment (see `Segments::preroll`), the stretch up to
    /// it is written as segment `start_segment - 1`, which isn't used.
    ///
    /// `previous_audio_end` is where the audio of the segment before ends,
    /// on the file's timeline, when an earlier run made that segment: this
    /// run's audio then carries on from exactly there (see
    /// `HlsStream::previous_audio_end`).
    pub fn copy_args(
        &self,
        segments: &Segments,
        input: &Path,
        out_dir: &Path,
        start_segment: u32,
        prefix: &str,
        previous_audio_end: Option<f64>,
    ) -> (Vec<OsString>, u32) {
        let total = segments.count();
        let cuts = segments
            .keyframes
            .as_ref()
            .expect("copied video has keyframe segments");
        let copy = self.copy_video.as_ref();
        let format = self.segment_format();
        let audio = self.job_audio(segments, start_segment);
        // The run produces no segment from `stop` on.
        let stop = match audio {
            JobAudio::Silence { until } => until,
            _ => total,
        };
        // Cut points are the starts of the segments after the first, up to
        // `last` (exclusive). When that isn't the end, the run's final
        // segment goes on to the end of the file and isn't used.
        let last = total
            .min(start_segment.saturating_add(MAX_CUTS_PER_JOB + 1))
            .min(stop.saturating_add(1));
        let end_segment = if last == total && stop == total {
            total
        } else {
            last - 1
        };
        let run = cuts.runs[start_segment as usize];
        // Segment starts on the file's timeline.
        let at = |index: u32| cuts.origin + segments.start(index);
        // A run that takes over from an earlier one carries the audio on
        // from exactly where the segment before ends. Started at the seek
        // point instead, it would leave a gap whenever the keyframe has
        // frames before it in decode order that show before it (HEVC
        // usually does): the earlier run's segment ended its audio at the
        // keyframe's decode time, up to a few tenths of a second before the
        // seek point. LG's TVs stop at any gap in the audio, even 30 ms, and
        // stay stopped.
        let carry_on = previous_audio_end.filter(|end| {
            audio == JobAudio::Track && (end - at(start_segment)).abs() < MAX_CARRY_ON_SECS
        });
        let encode_audio = self.audio_stream.is_some() && self.copy_audio.is_none();
        let seek = match (carry_on, run.seek, run.earliest_seek) {
            // Copied audio starts with the first packet after the seek
            // point (-copypriorss 0), so seek to the one that comes next,
            // if that still starts the video with the segment's keyframe.
            // Copied packets keep their times, so they line up exactly.
            // A run that begins before its segment (`preroll`) gets the
            // same packets there as the earlier run did.
            (Some(end), Some(seek), Some(earliest)) if !encode_audio => {
                Some((end - PACKET_TIME_TOLERANCE_SECS).min(seek).max(earliest))
            }
            _ => run.seek,
        };
        // Where the run's audio starts: the seek point, or the start of the
        // file; converted audio carrying on starts where the segment before
        // ends. The encoder's first packet (its priming, which plays as
        // silence) then takes the place of that segment's last one, so the
        // two overlap by one packet rather than leave even a rounding gap.
        let audio_from = match carry_on {
            Some(end) if encode_audio => end,
            _ => seek.unwrap_or(cuts.origin),
        };
        // The segment muxer measures cut points from the first video packet
        // it gets, which is the keyframe the run begins with.
        let mut times: Vec<String> = Vec::new();
        if run.preroll {
            times.push(format!("{:.6}", at(start_segment) - run.video));
        }
        times.extend((start_segment + 1..last).map(|i| format!("{:.6}", at(i) - run.video)));
        if times.is_empty() {
            // Only the last segment: a cut point that's never reached.
            times.push("1000000000".into());
        }
        let first_number = match run.preroll {
            true => start_segment - 1,
            false => start_segment,
        };

        let silence = matches!(audio, JobAudio::Silence { .. });
        // Audio converted from the file after a seek is trimmed to the seek
        // point with atrim. ffmpeg's own trimming (-accurate_seek) adds the
        // file's start time to the seek point when timestamps are copied, so
        // in a file that doesn't start at zero (MPEG-TS hardly ever does) it
        // cut that much audio away.
        let trim_audio = (seek.is_some() || carry_on.is_some()) && !silence && encode_audio;

        let mut args: Vec<OsString> = Vec::new();
        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));
        push(&["-hide_banner", "-nostdin", "-loglevel", "warning", "-y"]);
        // The file's own timestamps throughout, so every run lines up.
        push(&["-copyts"]);
        if copy.is_some_and(|copy| copy.generate_pts) {
            push(&["-fflags", "+genpts"]);
        }
        if let Some(seek) = seek {
            if trim_audio {
                push(&["-noaccurate_seek"]);
            }
            push(&["-seek_timestamp", "1", "-ss", &format!("{seek:.6}")]);
        }
        args.push("-i".into());
        args.push(ffmpeg_file_arg(input));
        if silence {
            // On the file's timeline, from where the run's audio starts to
            // the cut where the audio track takes over.
            let length = at(stop) - audio_from;
            if audio_from != 0.0 {
                args.extend(["-itsoffset".into(), format!("{audio_from:.6}").into()]);
            }
            args.extend(["-f", "lavfi", "-i"].map(OsString::from));
            args.push(format!("{SILENCE}:d={length:.6}").into());
        }

        let mut push = |values: &[&str]| args.extend(values.iter().map(OsString::from));
        match self.video_stream {
            Some(index) => push(&["-map", &format!("0:{index}")]),
            None => push(&["-map", "0:v:0"]),
        }
        match self.audio_stream {
            Some(_) if silence => push(&["-map", "1:a:0"]),
            Some(index) => push(&["-map", &format!("0:{index}")]),
            None => push(&["-an"]),
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);
        push(&["-c:v", "copy"]);
        if format == SegmentFormat::Fmp4 && copy.is_some_and(|copy| copy.codec.starts_with("hvc1"))
        {
            // Apple's players need the hvc1 sample entry (ffmpeg's default
            // is hev1).
            push(&["-tag:v", "hvc1"]);
        }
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
        let mut audio_filters = Vec::new();
        if trim_audio {
            audio_filters.push(format!("atrim=start={audio_from:.6}"));
        }
        if audio == JobAudio::Padded {
            audio_filters.push(padding_filter(audio_from));
        }
        if !audio_filters.is_empty() {
            push(&["-af", &audio_filters.join(",")]);
        }
        if seek.is_some() {
            // ffmpeg seeks to a keyframe at or before the seek point, often
            // the cluster before. Drop what comes before it, so the video
            // starts at the keyframe after the seek point.
            push(&["-copypriorss", "0"]);
        }
        push(&["-max_muxing_queue_size", "2048"]);
        push(&["-output_ts_offset", COPY_TIMESTAMP_OFFSET]);
        push(&["-f", "segment"]);
        match format {
            SegmentFormat::Ts => push(&["-segment_format", "mpegts"]),
            SegmentFormat::Fmp4 => push(&[
                "-segment_format",
                "mp4",
                "-segment_format_options",
                FMP4_OPTIONS,
            ]),
        }
        push(&[
            "-segment_times",
            &times.join(","),
            "-segment_time_delta",
            "0.005",
            "-segment_start_number",
            &first_number.to_string(),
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

/// Whether audio starting this many seconds after the video is filled in
/// with silence. Such a track isn't copied.
pub fn audio_starts_late(secs: f64) -> bool {
    secs > LATE_AUDIO_SECS
}

/// Audio filter that fills the time from `from_secs` (on the timeline the
/// filter sees) to the first audio frame with silence, at the sample rate
/// the audio is converted to.
fn padding_filter(from_secs: f64) -> String {
    let first = (from_secs * 48_000.0).round() as i64;
    format!("aresample=48000:async=1:first_pts={first}")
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
    /// is the file's own from its start (see `Keyframes::origin`). The first
    /// is 0.
    starts: Vec<f64>,
    duration: f64,
    /// EXT-X-TARGETDURATION.
    target: u32,
    /// Set when the segments start on the video's keyframes.
    keyframes: Option<KeyframeCuts>,
    /// The bitrate of the busiest segment, from the index's sizes.
    peak_bps: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
struct KeyframeCuts {
    /// Where the playlist's timeline starts on the file's.
    origin: f64,
    /// Per segment, how a run of ffmpeg producing it begins.
    runs: Vec<RunStart>,
}

/// How a run of ffmpeg copying video from some segment on begins. Times
/// are on the file's timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RunStart {
    /// Where ffmpeg seeks to; None reads from the start of the file.
    seek: Option<f64>,
    /// The keyframe the run's video begins with: the segment's own, or with
    /// `preroll` an earlier one.
    video: f64,
    /// The run begins before the segment, and what comes before is thrown
    /// away.
    preroll: bool,
    /// The earliest point ffmpeg may seek to and still begin the video with
    /// the segment's keyframe: just after the keyframe before (see
    /// `TranscodePlan::copy_args`). None for runs that begin earlier anyway.
    earliest_seek: Option<f64>,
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
            peak_bps: None,
        }
    }

    /// Segments of at least `segment_secs` that start on the video's
    /// keyframes, for copied video. Fails, with the reason, when the
    /// keyframes are too far apart.
    pub fn at_keyframes(
        keyframes: &Keyframes,
        duration: f64,
        segment_secs: u32,
    ) -> Result<Self, String> {
        let origin = keyframes.origin;
        let times: Vec<f64> = keyframes
            .times
            .iter()
            .copied()
            .filter(|t| t - origin < duration)
            .collect();
        let Some(&first) = times.first() else {
            return Err("the file's index lists no keyframes".into());
        };
        let target = segment_secs as f64;
        let mut starts = vec![0.0];
        // Which keyframe each segment starts with.
        let mut first_keyframes = vec![0];
        let mut runs = vec![RunStart {
            seek: None,
            video: first,
            preroll: false,
            earliest_seek: None,
        }];
        for (i, &keyframe) in times.iter().enumerate().skip(1) {
            let start = keyframe - origin;
            let segment_start = *starts.last().unwrap_or(&0.0);
            if start - segment_start < target || duration - start < MIN_LAST_SEGMENT_SECS {
                continue;
            }
            starts.push(start);
            first_keyframes.push(i);
            runs.push(match keyframes.source {
                KeyframeSource::Index => {
                    let previous = times[i - 1];
                    let margin = SEEK_MARGIN_SECS.min((keyframe - previous) / 2.0);
                    RunStart {
                        seek: Some(keyframe - margin),
                        video: keyframe,
                        preroll: false,
                        earliest_seek: Some(previous + margin),
                    }
                }
                KeyframeSource::Scan => {
                    // The last keyframe far enough before, and just after the
                    // one before that to seek to.
                    let earlier =
                        times[..i].partition_point(|t| *t <= keyframe - AUDIO_PREROLL_SECS);
                    let video = times[earlier.saturating_sub(1)];
                    let seek = (earlier >= 2).then(|| {
                        let before = times[earlier - 2];
                        before + AFTER_KEYFRAME_SECS.min((video - before) / 4.0)
                    });
                    RunStart {
                        seek,
                        video,
                        preroll: true,
                        earliest_seek: None,
                    }
                }
            });
        }
        let peak_bps = keyframes.bytes.as_ref().and_then(|bytes| {
            let at = |keyframe: usize| bytes.at.get(keyframe).copied().unwrap_or(bytes.end);
            let mut ends: Vec<usize> = first_keyframes[1..].to_vec();
            ends.push(times.len());
            first_keyframes
                .iter()
                .zip(ends)
                .enumerate()
                .map(|(segment, (&first, end))| {
                    let length =
                        starts.get(segment + 1).copied().unwrap_or(duration) - starts[segment];
                    let size = at(end).saturating_sub(at(first));
                    (size as f64 * 8.0 / length.max(1.0)) as u64
                })
                .max()
        });
        let mut segments = Self {
            starts,
            duration,
            target: 0,
            keyframes: Some(KeyframeCuts { origin, runs }),
            peak_bps,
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

    /// The bitrate of the busiest segment, when the file's index tells.
    pub fn peak_bps(&self) -> Option<u64> {
        self.peak_bps
    }

    /// Where the playlist starts on the file's timeline: 0 for encoded
    /// video, which starts at zero.
    pub fn origin(&self) -> f64 {
        self.keyframes.as_ref().map_or(0.0, |cuts| cuts.origin)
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

    /// Whether a run of ffmpeg copying video from segment `index` on begins
    /// before it, writing the stretch up to it as segment `index - 1`.
    pub fn preroll(&self, index: u32) -> bool {
        self.keyframes
            .as_ref()
            .and_then(|cuts| cuts.runs.get(index as usize))
            .is_some_and(|run| run.preroll)
    }

    /// The VOD media playlist listing every segment.
    pub fn playlist(&self, format: SegmentFormat) -> String {
        let mut out = String::new();
        let version = match format {
            SegmentFormat::Ts => 3,
            SegmentFormat::Fmp4 => 7,
        };
        let _ = write!(
            out,
            "#EXTM3U\n#EXT-X-VERSION:{version}\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n",
            self.target
        );
        if format == SegmentFormat::Fmp4 {
            let _ = writeln!(out, "#EXT-X-MAP:URI=\"{INIT_SEGMENT}\"");
        }
        let extension = format.extension();
        for i in 0..self.count() {
            let _ = write!(out, "#EXTINF:{:.6},\n{i}.{extension}\n", self.length(i));
        }
        out.push_str("#EXT-X-ENDLIST\n");
        out
    }
}

/// The VOD media playlist for fixed-length segments.
pub fn media_playlist(duration: f64, segment_secs: u32) -> String {
    Segments::fixed(duration, segment_secs).playlist(SegmentFormat::Ts)
}

/// A text subtitle track in the master playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleRendition {
    /// Its playlist, relative to the master playlist.
    pub uri: String,
    pub name: String,
    /// An RFC 5646 language tag.
    pub language: Option<String>,
    /// Shown unless the viewer picks another.
    pub default: bool,
}

/// Group of the subtitle renditions.
const SUBTITLE_GROUP: &str = "subs";

/// The master playlist pointing at the single variant, with the subtitle
/// tracks as renditions when there are any.
pub fn master_playlist(plan: &TranscodePlan, subtitles: &[SubtitleRendition]) -> String {
    // Quoted strings can't hold quotes or line breaks.
    let quoted = |text: &str| -> String {
        text.chars()
            .map(|c| if c == '"' || c.is_control() { '\'' } else { c })
            .collect()
    };
    let mut media = String::new();
    for rendition in subtitles {
        let _ = write!(
            media,
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"{SUBTITLE_GROUP}\",NAME=\"{}\"",
            quoted(&rendition.name)
        );
        if let Some(language) = &rendition.language {
            let _ = write!(media, ",LANGUAGE=\"{}\"", quoted(language));
        }
        let yes_no = |value: bool| if value { "YES" } else { "NO" };
        let _ = writeln!(
            media,
            ",DEFAULT={},AUTOSELECT=YES,FORCED=NO,URI=\"{}\"",
            yes_no(rendition.default),
            quoted(&rendition.uri)
        );
    }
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
    if let Some(labels) = plan.copy_video.as_ref().and_then(|copy| copy.labels) {
        let _ = write!(
            info,
            ",FRAME-RATE={:.3},VIDEO-RANGE={}",
            labels.frame_rate, labels.range
        );
    }
    let codecs = match plan.audio_stream {
        Some(_) => format!("{video},{audio}"),
        None => video.to_string(),
    };
    let _ = write!(info, ",CODECS=\"{codecs}\"");
    if !subtitles.is_empty() {
        let _ = write!(info, ",SUBTITLES=\"{SUBTITLE_GROUP}\"");
    }
    format!("#EXTM3U\n#EXT-X-VERSION:3\n{media}#EXT-X-STREAM-INF:{info}\nmain.m3u8\n")
}

/// The media playlist of a WebVTT rendition: the whole track as one
/// segment.
pub fn subtitle_playlist(duration: f64, vtt_uri: &str) -> String {
    format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n\
         #EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{duration:.6},\n{vtt_uri}\n#EXT-X-ENDLIST\n",
        duration.ceil().max(1.0) as u64
    )
}

/// Adds X-TIMESTAMP-MAP to a WebVTT file's header, so that its cue times
/// (from the playlist's start) line up with the segments' timestamps.
pub fn map_vtt_timestamps(vtt: &str, playlist_start_90k: u64) -> String {
    let map = format!("X-TIMESTAMP-MAP=MPEGTS:{playlist_start_90k},LOCAL:00:00:00.000");
    let vtt = vtt.strip_prefix('\u{feff}').unwrap_or(vtt);
    match vtt.find('\n') {
        Some(end) => {
            let (first, rest) = vtt.split_at(end);
            format!("{}\n{map}{rest}", first.trim_end_matches('\r'))
        }
        None => format!("{}\n{map}\n", vtt.trim_end()),
    }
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
    /// Size of the job's frame log when last looked at, and when it last
    /// grew (the start, until it does).
    frame_log: (u64, Instant),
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
    /// A segment the job writes that isn't used: the stretch before its
    /// first segment (see `Segments::preroll`).
    discard: Option<u32>,
    format: SegmentFormat,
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
        let extension = self.plan.segment_format().extension();
        self.dir.join(format!("{index}.{extension}"))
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

    /// Returns the path of the initialization segment of a fragmented MP4
    /// stream. ffmpeg writes it at the start of every segment, so it's taken
    /// from the first one: a job is started for it, where playback last was
    /// (the start, at first) if none is running.
    pub async fn init_segment(&self) -> ApiResult<PathBuf> {
        if self.plan.segment_format() != SegmentFormat::Fmp4 {
            return Err(ApiError::NotFound);
        }
        self.touch();
        let path = self.dir.join(INIT_SEGMENT);
        let deadline = tokio::time::Instant::now() + SEGMENT_WAIT;
        let mut started = false;
        loop {
            if path.is_file() {
                return Ok(path);
            }
            {
                let mut slot = self.job.lock().await;
                let running = match slot.as_mut() {
                    Some(job) => {
                        self.advance(job).await;
                        matches!(job.child.try_wait(), Ok(None))
                    }
                    None => false,
                };
                if path.is_file() {
                    return Ok(path);
                }
                if !running {
                    if started {
                        let log = self.log_tail().await;
                        return Err(anyhow::anyhow!(
                            "ffmpeg exited before writing the stream's header: {log}"
                        )
                        .into());
                    }
                    if let Some(old) = slot.take() {
                        self.retire(old).await;
                    }
                    let start = self
                        .last_requested
                        .load(Ordering::Relaxed)
                        .min(self.total_segments.saturating_sub(1));
                    *slot = Some(self.spawn(start).await?);
                    started = true;
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ApiError::Unavailable(
                    "timed out waiting for the stream's header".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Notices a job on the graphics card that failed before its first
    /// segment: ffmpeg exited, or has encoded nothing for `CARD_STALL`. The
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
                "ffmpeg encoded nothing for {} seconds",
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

    /// Whether a job on the card has gone `CARD_STALL` without encoding a
    /// frame. The time only counts once the warm-up has compiled the CUDA
    /// filters; before that, compiling alone can take half a minute. Without
    /// a frame log, it counts from the job's start.
    fn card_stalled(&self, job: &mut Job) -> bool {
        let size = std::fs::metadata(self.dir.join(FRAME_LOG)).map_or(0, |m| m.len());
        if size > job.frame_log.0 {
            job.frame_log = (size, Instant::now());
        }
        let since = match &self.transcoder.cuda {
            Some(cuda) => match cuda.warmed_up_at() {
                Some(warm) => job.frame_log.1.max(warm),
                None => return false,
            },
            None => job.frame_log.1,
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
        // A previous job's frames mustn't count for this one.
        let _ = tokio::fs::remove_file(self.dir.join(FRAME_LOG)).await;
        let (args, end_segment, copy) = match &self.plan.copy_video {
            Some(_) => {
                let number = self.jobs_started.fetch_add(1, Ordering::Relaxed);
                let prefix = format!("j{number}-");
                let previous_audio_end = self.previous_audio_end(start_segment).await;
                let (args, end) = self.plan.copy_args(
                    &self.segments,
                    &self.input,
                    &self.dir,
                    start_segment,
                    &prefix,
                    previous_audio_end,
                );
                let discard = self
                    .segments
                    .preroll(start_segment)
                    .then(|| start_segment - 1);
                let copy = CopyJob {
                    prefix,
                    listed: 0,
                    discard,
                    format: self.plan.segment_format(),
                };
                (args, end, Some(copy))
            }
            None => {
                let plan = match fell_back {
                    false => &self.plan,
                    true => &self.plan.on_processor(),
                };
                let (args, end) =
                    plan.ffmpeg_args(&self.segments, &self.input, &self.dir, start_segment);
                (args, end, None)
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
            frame_log: (0, Instant::now()),
            copy,
        })
    }

    /// Where the audio of the segment before `index` ends, on the file's
    /// timeline, when that segment is made already: a copying run starting
    /// at `index` takes over from the run that made it, and carries the
    /// audio on from there (see `TranscodePlan::copy_args`). Read back from
    /// the segment, since where a run cut its audio depends on how ffmpeg
    /// interleaved it with the video.
    async fn previous_audio_end(&self, index: u32) -> Option<f64> {
        self.plan.audio_stream?;
        let path = self.segment_path(index.checked_sub(1)?);
        if !path.is_file() {
            return None;
        }
        match probe::audio_end_secs(&self.transcoder.ffprobe, &path).await {
            Ok(end) => end.map(|end| end - self.plan.copied_timestamp_shift()),
            Err(err) => {
                tracing::warn!(
                    "reading where the audio of {} ends: {err:#}",
                    path.display()
                );
                None
            }
        }
    }

    /// Notes the segments a job has finished: moves `next_missing` past
    /// them, after giving a copying job's segments their real names (and
    /// keeping the initialization segment of fragmented MP4).
    async fn advance(&self, job: &mut Job) {
        if let Some(copy) = &mut job.copy {
            if copy.format == SegmentFormat::Fmp4 {
                save_init_segment(&self.dir, &copy.prefix).await;
            }
            collect_finished(&self.dir, copy, job.end_segment).await;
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
        collect_finished(&self.dir, copy, job.end_segment).await;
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
                    .and_then(|n| n.strip_suffix(".ts").or_else(|| n.strip_suffix(".m4s")))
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
/// names. Only whole lines count: ffmpeg may be writing the next one. The
/// segment from `end_segment` on, written when ffmpeg reaches the end of
/// the file before being stopped, runs past its cut and is dropped, as is
/// the stretch before the job's first segment.
async fn collect_finished(dir: &Path, copy: &mut CopyJob, end_segment: u32) {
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
            let target = dir.join(format!("{index}.{}", copy.format.extension()));
            if target.is_file() || index >= end_segment || copy.discard == Some(index) {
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

/// Copies the initialization segment out of the first of a job's segments
/// that has one complete, unless the stream has it already. ffmpeg writes it
/// at the start of every fragmented MP4 segment, the same each time.
async fn save_init_segment(dir: &Path, prefix: &str) {
    let path = dir.join(INIT_SEGMENT);
    if path.is_file() {
        return;
    }
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with(prefix) && name.ends_with(".part")) {
            continue;
        }
        let Ok(data) = read_start(&entry.path(), INIT_READ_LIMIT).await else {
            continue;
        };
        if let Some(init) = fmp4_init(&data) {
            let temporary = dir.join(format!("{prefix}{INIT_SEGMENT}"));
            if tokio::fs::write(&temporary, init).await.is_ok() {
                let _ = tokio::fs::rename(&temporary, &path).await;
            }
            return;
        }
    }
}

/// How much of a segment is read looking for its initialization segment,
/// which is a few kilobytes.
const INIT_READ_LIMIT: u64 = 1024 * 1024;

/// The first `limit` bytes of a file (fewer if it's shorter).
async fn read_start(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await?;
    let mut data = Vec::new();
    file.take(limit).read_to_end(&mut data).await?;
    Ok(data)
}

/// The top-level boxes of an MP4 file: (type, start, end). Stops at a box
/// that runs past the data.
fn mp4_boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], usize, usize)> + '_ {
    let mut position = 0usize;
    std::iter::from_fn(move || {
        let header = data.get(position..position + 8)?;
        let kind: [u8; 4] = header[4..8].try_into().ok()?;
        let size = match u32::from_be_bytes(header[0..4].try_into().ok()?) {
            0 => (data.len() - position) as u64,
            1 => u64::from_be_bytes(data.get(position + 8..position + 16)?.try_into().ok()?),
            size => size as u64,
        };
        let end = position.checked_add(usize::try_from(size).ok()?)?;
        if size < 8 || end > data.len() {
            return None;
        }
        let start = position;
        position = end;
        Some((kind, start, end))
    })
}

/// The initialization segment at the start of a fragmented MP4 segment as
/// ffmpeg writes it (ftyp and moov), once the moov is complete.
fn fmp4_init(data: &[u8]) -> Option<&[u8]> {
    for (kind, _, end) in mp4_boxes(data) {
        match &kind {
            b"moov" => return Some(&data[..end]),
            b"moof" | b"mdat" => return None,
            _ => {}
        }
    }
    None
}

/// A fragmented MP4 segment without its initialization segment: from the
/// first moof (or styp) on.
pub fn fmp4_media(data: &[u8]) -> &[u8] {
    let start = mp4_boxes(data)
        .find(|(kind, ..)| kind == b"moof" || kind == b"styp")
        .map_or(0, |(_, start, _)| start);
    &data[start..]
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
            audio_start_secs: 0.0,
        }
    }

    /// 4K on an NVIDIA card; `hdr` with tonemap_cuda.
    fn card_plan(hdr: bool) -> TranscodePlan {
        TranscodePlan {
            encoder: "h264_nvenc".into(),
            tonemap: hdr,
            cuda: Some(CudaFilters {
                tonemap: hdr,
                frame_log: false,
            }),
            ..plan()
        }
    }

    /// Arguments for a 60-second file.
    fn args(plan: &TranscodePlan, start: u32) -> Vec<String> {
        args_in(plan, "/t/abc", start).0
    }

    fn args_in(plan: &TranscodePlan, out_dir: &str, start: u32) -> (Vec<String>, u32) {
        let segments = Segments::fixed(60.0, plan.segment_secs);
        let (args, end) = plan.ffmpeg_args(
            &segments,
            Path::new("/m/movie.mkv"),
            Path::new(out_dir),
            start,
        );
        let args = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        (args, end)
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
        assert!(master_playlist(&plan(), &[]).contains("RESOLUTION=1920x1080"));
    }

    #[test]
    fn builds_ffmpeg_args_for_a_restart() {
        let (args, end) = args_in(&plan(), "/t/abc", 10);
        assert_eq!(end, 10, "runs to the end");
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
        let args = args_in(&plan, "/t", 10).0;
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
        let args = |start: u32| -> String { args_in(&plan, "/t", start).0.join(" ") };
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
    fn burns_in_vobsub_files() {
        let plan = TranscodePlan {
            burn_in: Some(BurnIn::VobSub {
                index: "/m/movie.idx".into(),
                pictures: None,
                stream: 1,
            }),
            ..plan()
        };
        let joined = args_in(&plan, "/t", 10).0.join(" ");
        assert!(
            joined.contains(
                "-ss 60 -i file:/m/movie.mkv -f vobsub -noaccurate_seek -seek_timestamp 1 \
                 -ss 60 -i file:/m/movie.idx -filter_complex"
            ),
            "{joined}"
        );
        assert!(joined.contains("[1:s:1]scale=w=1920:h=-1[sub]"), "{joined}");
        let joined = args_in(&plan, "/t", 0).0.join(" ");
        assert!(
            joined.contains("-i file:/m/movie.mkv -f vobsub -i file:/m/movie.idx"),
            "{joined}"
        );

        let renamed = TranscodePlan {
            burn_in: Some(BurnIn::VobSub {
                index: "/m/movie.idx".into(),
                pictures: Some("/m/movie.SUB".into()),
                stream: 0,
            }),
            ..plan
        };
        let joined = late_args(&renamed, 65.0, 2).0.join(" ");
        assert!(
            joined.contains("-f vobsub -sub_name file:/m/movie.SUB -noaccurate_seek"),
            "{joined}"
        );
        assert!(joined.contains("-map [video] -map 2:a:0 -sn"), "{joined}");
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
        let first = super::tests::args(&card_plan(false), 0);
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
            cuda: Some(CudaFilters {
                tonemap: false,
                frame_log: false,
            }),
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
        let args = args(&plan(), 0);
        assert!(!args.contains(&"-ss".to_string()));
        assert!(!args.contains(&"-output_ts_offset".to_string()));
    }

    /// Arguments for a 120-second file whose audio starts at `audio_start`.
    fn late_args(plan: &TranscodePlan, audio_start: f64, start: u32) -> (Vec<String>, u32) {
        let plan = TranscodePlan {
            audio_start_secs: audio_start,
            ..plan.clone()
        };
        let segments = Segments::fixed(120.0, 6);
        let (args, end) =
            plan.ffmpeg_args(&segments, Path::new("/m/movie.mkv"), Path::new("/t"), start);
        let args = args
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        (args, end)
    }

    #[test]
    fn plays_silence_until_late_audio() {
        let (args, end) = late_args(&plan(), 65.0, 0);
        assert_eq!(end, 10, "stops at the segment where the audio starts");
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-i file:/m/movie.mkv -f lavfi -i anullsrc=r=48000:cl=stereo:d=60.000000 \
                 -map 0:0 -map 1:a:0 -sn"
            ),
            "{joined}"
        );
        assert!(joined.contains("-c:a aac -ac 2 -ar 48000"), "{joined}");
        assert_eq!(value_of(&args, "-t"), "60.000000");
        assert!(!args.contains(&"-af".to_string()));

        // After a seek into the silence.
        let (args, end) = late_args(&plan(), 65.0, 8);
        assert_eq!(end, 10);
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-ss 48 -i file:/m/movie.mkv -f lavfi -i anullsrc=r=48000:cl=stereo:d=12.000000"
            ),
            "{joined}"
        );
        assert_eq!(value_of(&args, "-t"), "12.000000");

        // The segment where the audio starts begins with silence.
        let (args, end) = late_args(&plan(), 65.0, 10);
        assert_eq!(end, 20, "runs to the end");
        let joined = args.join(" ");
        assert!(joined.contains("-map 0:0 -map 0:1 -sn"), "{joined}");
        assert_eq!(
            value_of(&args, "-af"),
            "aresample=48000:async=1:first_pts=0"
        );
        assert!(!joined.contains("anullsrc") && !args.contains(&"-t".to_string()));

        // From then on, and for audio that's barely late, nothing changes.
        assert_eq!(late_args(&plan(), 65.0, 11), late_args(&plan(), 0.0, 11));
        assert_eq!(late_args(&plan(), 0.4, 0), late_args(&plan(), 0.0, 0));
        assert!(late_args(&plan(), 0.6, 0).0.contains(&"-af".to_string()));
    }

    #[test]
    fn plays_silence_for_empty_audio() {
        let (args, end) = late_args(&plan(), f64::INFINITY, 4);
        assert_eq!(end, 20);
        assert!(
            args.join(" ")
                .contains("-f lavfi -i anullsrc=r=48000:cl=stereo:d=96.000000 -map 0:0 -map 1:a:0")
        );
        assert_eq!(value_of(&args, "-t"), "96.000000");
        // Without an audio track, there's no audio at all.
        let silent = TranscodePlan {
            audio_stream: None,
            ..plan()
        };
        let (args, end) = late_args(&silent, 65.0, 0);
        assert_eq!(end, 20);
        assert!(args.contains(&"-an".to_string()) && !args.join(" ").contains("anullsrc"));
    }

    #[test]
    fn plays_silence_with_burned_in_subtitles() {
        let plan = TranscodePlan {
            burn_in: Some(BurnIn::File("/m/movie.sup".into())),
            ..plan()
        };
        let joined = late_args(&plan, 65.0, 2).0.join(" ");
        assert!(
            joined.contains("-f lavfi -i anullsrc=r=48000:cl=stereo:d=48.000000 -filter_complex"),
            "{joined}"
        );
        assert!(joined.contains("-map [video] -map 2:a:0 -sn"), "{joined}");
    }

    #[test]
    fn logs_encoded_frames_on_the_card() {
        let plan = TranscodePlan {
            cuda: Some(CudaFilters {
                tonemap: false,
                frame_log: true,
            }),
            ..card_plan(false)
        };
        let args = args(&plan, 10);
        let log = Path::new("/t/abc").join(FRAME_LOG);
        assert_eq!(
            value_of(&args, "-stats_enc_post:v:0"),
            log.to_string_lossy()
        );
        assert_eq!(value_of(&args, "-stats_enc_post_fmt:v:0"), "{n}");
        // Not on the processor, nor with an ffmpeg that can't.
        let processor = super::tests::args(&plan.on_processor(), 10);
        assert!(!processor.iter().any(|a| a.starts_with("-stats_enc")));
        let older = super::tests::args(&card_plan(false), 10);
        assert!(!older.iter().any(|a| a.starts_with("-stats_enc")));
    }

    /// Keyframes like an encoder places them at scene changes.
    const KEYFRAMES: [f64; 13] = [
        0.0, 2.503, 4.004, 9.301, 13.013, 20.103, 21.021, 27.736, 33.033, 34.535, 41.041, 48.215,
        55.013,
    ];

    /// Keyframes from a file's index.
    fn indexed(times: &[f64]) -> Keyframes {
        Keyframes {
            times: times.to_vec(),
            origin: 0.0,
            source: KeyframeSource::Index,
            bytes: None,
        }
    }

    #[test]
    fn lists_subtitle_renditions() {
        let subtitles = [
            SubtitleRendition {
                uri: "../subtitles/3.m3u8".into(),
                name: "English \"forced\"".into(),
                language: Some("en".into()),
                default: false,
            },
            SubtitleRendition {
                uri: "../subtitles/abc.m3u8".into(),
                name: "Svenska".into(),
                language: Some("sv".into()),
                default: true,
            },
        ];
        let master = master_playlist(&plan(), &subtitles);
        assert!(
            master.contains(
                "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English 'forced'\",\
                 LANGUAGE=\"en\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"../subtitles/3.m3u8\"\n"
            ),
            "{master}"
        );
        assert!(
            master.contains("DEFAULT=YES,AUTOSELECT=YES,FORCED=NO,URI=\"../subtitles/abc.m3u8\"")
        );
        assert!(
            master.contains(",SUBTITLES=\"subs\"\nmain.m3u8\n"),
            "{master}"
        );
        assert!(!master_playlist(&plan(), &[]).contains("SUBTITLES"));

        let playlist = subtitle_playlist(5400.25, "3.vtt?hls=1");
        assert!(
            playlist.contains("#EXT-X-TARGETDURATION:5401\n"),
            "{playlist}"
        );
        assert!(playlist.contains("#EXTINF:5400.250000,\n3.vtt?hls=1\n#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn maps_webvtt_to_the_segments_timestamps() {
        // Encoded MPEG-TS starts at 1.4 s.
        assert_eq!(plan().playlist_start_90k(), 126_000);
        // Copied video keeps the file's timestamps, 10 s later.
        assert_eq!(copy_plan(false).playlist_start_90k(), 1_026_000);
        let mut late = copy_plan(false);
        let copy = late.copy_video.as_mut().unwrap();
        copy.segments = Segments::at_keyframes(
            &Keyframes {
                origin: 2.0,
                ..indexed(&KEYFRAMES)
            },
            50.0,
            6,
        )
        .unwrap();
        copy.format = SegmentFormat::Fmp4;
        assert_eq!(late.playlist_start_90k(), 1_080_000);

        let map = "X-TIMESTAMP-MAP=MPEGTS:126000,LOCAL:00:00:00.000";
        assert_eq!(
            map_vtt_timestamps("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi\n", 126_000),
            format!("WEBVTT\n{map}\n\n00:00:01.000 --> 00:00:02.000\nHi\n")
        );
        assert_eq!(
            map_vtt_timestamps("\u{feff}WEBVTT\r\n\r\n", 126_000),
            format!("WEBVTT\n{map}\n\r\n")
        );
        assert_eq!(
            map_vtt_timestamps("WEBVTT", 0),
            "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000\n"
        );
    }

    #[test]
    fn bandwidth_is_the_busiest_segment() {
        // 1 MB a second, but 5 MB a second from 20.103 to 27.736 s, which
        // is the third segment.
        let position = |t: f64| (1e6 * t + 4e6 * (t - 20.103).clamp(0.0, 27.736 - 20.103)) as u64;
        let keyframes = Keyframes {
            bytes: Some(IndexBytes {
                at: KEYFRAMES.iter().map(|t| position(*t)).collect(),
                end: position(60.019),
            }),
            ..indexed(&KEYFRAMES)
        };
        let segments = Segments::at_keyframes(&keyframes, 60.019, 6).unwrap();
        assert_eq!(segments.start(2), 20.103);
        let peak = segments.peak_bps().unwrap();
        assert!((39_999_990..=40_000_010).contains(&peak), "{peak}");

        let mut plan = copy_plan(false);
        plan.copy_video.as_mut().unwrap().segments = segments;
        // The peak, AAC at 192 kb/s and 5% for the container.
        let bandwidth = plan.bandwidth_bps();
        assert!(
            (42_201_590..=42_201_610).contains(&bandwidth),
            "{bandwidth}"
        );
    }

    /// Where runs for each segment seek to.
    fn seeks(segments: &Segments) -> Vec<Option<f64>> {
        let cuts = segments.keyframes.as_ref().unwrap();
        cuts.runs.iter().map(|run| run.seek).collect()
    }

    fn close_to(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9)
    }

    #[test]
    fn cuts_segments_at_keyframes() {
        let segments = Segments::at_keyframes(&indexed(&KEYFRAMES), 60.019, 6).unwrap();
        let starts: Vec<f64> = (0..segments.count()).map(|i| segments.start(i)).collect();
        assert_eq!(
            starts,
            [0.0, 9.301, 20.103, 27.736, 34.535, 41.041, 48.215, 55.013]
        );
        // Seeks land just before the keyframe, and after the one before.
        let found = seeks(&segments);
        assert_eq!(found[0], None);
        assert!(close_to(found[1], 9.201));
        assert_eq!(found.len(), 8);
        assert!((1..8).all(|i| !segments.preroll(i)));
        assert_eq!(segments.index_at(0.0), 0);
        assert_eq!(segments.index_at(9.3), 0);
        assert_eq!(segments.index_at(9.301), 1);
        assert_eq!(segments.index_at(59.0), 7);

        let playlist = segments.playlist(SegmentFormat::Ts);
        assert!(
            playlist.contains("#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:11\n"),
            "{playlist}"
        );
        assert!(!playlist.contains("EXT-X-MAP"));
        assert!(playlist.contains("#EXTINF:9.301000,\n0.ts\n#EXTINF:10.802000,\n1.ts\n"));
        assert!(
            playlist.contains("#EXTINF:5.006000,\n7.ts\n#EXT-X-ENDLIST\n"),
            "{playlist}"
        );

        // Keyframes close together: one at least every 6 seconds.
        let dense: Vec<f64> = (0..100).map(|i| i as f64 * 1.001).collect();
        let segments = Segments::at_keyframes(&indexed(&dense), 100.0, 6).unwrap();
        assert!((0..segments.count() - 1).all(|i| (segments.length(i) - 6.006).abs() < 1e-9));
        // Not a sliver at the end.
        assert!(segments.length(segments.count() - 1) >= MIN_LAST_SEGMENT_SECS);
        assert!(close_to(seeks(&segments)[1], 6.006 - 0.1));

        // Keyframes 0.1 s apart: seeking stays after the one before.
        let close = [0.0, 6.0, 6.1, 12.1, 12.15, 20.0];
        let segments = Segments::at_keyframes(&indexed(&close), 30.0, 6).unwrap();
        assert_eq!(segments.start(2), 12.1);
        assert!(
            close_to(seeks(&segments)[2], 12.0),
            "{:?}",
            seeks(&segments)
        );
    }

    /// Keyframes found by reading an MPEG-TS file through: its timeline
    /// starts at 1.4 seconds.
    fn scanned(times: &[f64]) -> Keyframes {
        Keyframes {
            times: times.iter().map(|t| t + 1.4).collect(),
            origin: 1.4,
            source: KeyframeSource::Scan,
            bytes: None,
        }
    }

    #[test]
    fn cuts_scanned_files_at_keyframes() {
        let segments = Segments::at_keyframes(&scanned(&KEYFRAMES), 60.019, 6).unwrap();
        // The playlist starts at the file's start time.
        let starts: Vec<f64> = (0..segments.count()).map(|i| segments.start(i)).collect();
        let expected = [0.0, 9.301, 20.103, 27.736, 34.535, 41.041, 48.215, 55.013];
        assert!(
            starts
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-9),
            "{starts:?}"
        );
        // Runs begin with the last keyframe at least 2 seconds before the
        // segment, seeking to just after the keyframe before that one.
        let cuts = segments.keyframes.as_ref().unwrap();
        let run = |i: usize| cuts.runs[i];
        assert_eq!(run(0).seek, None);
        assert!(!run(0).preroll && (run(0).video - 1.4).abs() < 1e-9);
        // Segment 1 (9.301): the run begins at 4.004, seeking to 2.513.
        assert!(run(1).preroll && (run(1).video - 5.404).abs() < 1e-9);
        assert!(close_to(run(1).seek, 3.913));
        // Segment 3 (27.736): 21.021, after 20.103.
        assert!((run(3).video - 22.421).abs() < 1e-9);
        assert!(close_to(run(3).seek, 21.513));
        assert!(segments.preroll(3) && !segments.preroll(0));

        // Near the start there's no keyframe before to seek past: the run
        // reads from the start of the file.
        let early = Segments::at_keyframes(&scanned(&[0.0, 1.0, 2.5, 5.0, 7.0]), 20.0, 2).unwrap();
        let cuts = early.keyframes.as_ref().unwrap();
        assert_eq!(early.start(1), 2.5);
        assert_eq!(cuts.runs[1].seek, None);
        assert!(cuts.runs[1].preroll && (cuts.runs[1].video - 1.4).abs() < 1e-9);
        // Keyframes close together: the seek stays between them.
        assert!(close_to(cuts.runs[2].seek, 1.4 + 1.0 + 0.01));
        let tight = Segments::at_keyframes(&scanned(&[0.0, 3.1, 3.12, 6.5]), 20.0, 3).unwrap();
        let run = tight.keyframes.as_ref().unwrap().runs[2];
        assert!((run.video - 4.52).abs() < 1e-9);
        assert!(close_to(run.seek, 1.4 + 3.105));
    }

    #[test]
    fn refuses_keyframes_far_apart() {
        let cut = |times: &[f64], duration| Segments::at_keyframes(&indexed(times), duration, 6);
        let err = cut(&[0.0, 40.0, 50.0], 60.0).unwrap_err();
        assert!(err.contains("40 seconds"), "{err}");
        // Nothing after the first keyframe for most of the file.
        assert!(cut(&[0.0], 600.0).is_err());
        assert!(cut(&[], 600.0).is_err());
        assert!(cut(&[0.0, 5.0], 10.0).is_ok());
    }

    fn copy_plan(copy_audio: bool) -> TranscodePlan {
        TranscodePlan {
            source_width: Some(1920),
            source_height: Some(1080),
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&indexed(&KEYFRAMES), 60.019, 6).unwrap(),
                codec: "avc1.640029".into(),
                bitrate: Some(12_000_000),
                format: SegmentFormat::Ts,
                generate_pts: false,
                labels: None,
            }),
            copy_audio: copy_audio.then(|| "ac-3".into()),
            ..plan()
        }
    }

    fn copy_args(plan: &TranscodePlan, start: u32) -> (Vec<String>, u32) {
        copy_args_after(plan, start, None)
    }

    /// `copy_args` for a run taking over from one that made the segment
    /// before, whose audio ends at `previous_audio_end`.
    fn copy_args_after(
        plan: &TranscodePlan,
        start: u32,
        previous_audio_end: Option<f64>,
    ) -> (Vec<String>, u32) {
        let segments = &plan.copy_video.as_ref().unwrap().segments;
        let (args, end) = plan.copy_args(
            segments,
            Path::new("/m/movie.mkv"),
            Path::new("/t/abc"),
            start,
            "j2-",
            previous_audio_end,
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
    fn carries_the_audio_on_from_the_segment_before() {
        // Segment 3 starts at the keyframe at 27.736; the one before is at
        // 21.021. The run that made segment 2 ended its audio at 27.512,
        // the keyframe's decode time, before the seek point (27.636).
        let encoded = copy_plan(false);
        let (args, end) = copy_args_after(&encoded, 3, Some(27.512));
        assert_eq!(end, 8);
        let joined = args.join(" ");
        assert!(
            joined.contains("-copyts -noaccurate_seek -seek_timestamp 1 -ss 27.636000 -i"),
            "{joined}"
        );
        assert_eq!(value_of(&args, "-af"), "atrim=start=27.512000");
        assert_eq!(
            value_of(&args, "-segment_times"),
            "6.799000,13.305000,20.479000,27.277000"
        );
        // Audio that went on past the seek point is cut where it ended.
        let (args, _) = copy_args_after(&encoded, 3, Some(27.7));
        assert_eq!(value_of(&args, "-af"), "atrim=start=27.700000");

        // Copied audio starts with the first packet after the seek point:
        // seek to the one that comes next, still after the keyframe before.
        let copied = copy_plan(true);
        let (args, _) = copy_args_after(&copied, 3, Some(27.512));
        let joined = args.join(" ");
        assert!(
            joined.contains("-copyts -seek_timestamp 1 -ss 27.511000 -i"),
            "{joined}"
        );
        assert!(joined.contains("-c:a copy -copypriorss 0"), "{joined}");
        assert!(!args.contains(&"-af".to_string()));
        let (args, _) = copy_args_after(&copied, 3, Some(27.7));
        assert_eq!(value_of(&args, "-ss"), "27.636000");
        // Still after the keyframe before, so the video starts with the
        // segment's keyframe.
        let close = TranscodePlan {
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&indexed(&[0.0, 5.5, 6.25, 12.5]), 18.0, 6)
                    .unwrap(),
                ..copy_plan(true).copy_video.unwrap()
            }),
            ..copy_plan(true)
        };
        let (args, _) = copy_args_after(&close, 1, Some(5.0));
        assert_eq!(value_of(&args, "-ss"), "5.600000");

        // An end nowhere near the segment's start can't be right.
        assert_eq!(
            copy_args_after(&encoded, 3, Some(24.0)),
            copy_args(&encoded, 3)
        );

        // Silence before late audio is left as it is.
        let late = TranscodePlan {
            audio_start_secs: 30.0,
            ..copy_plan(false)
        };
        assert_eq!(copy_args_after(&late, 1, Some(9.2)), copy_args(&late, 1));
    }

    #[test]
    fn copies_long_files_in_stretches() {
        // Five and a half hours.
        let keyframes: Vec<f64> = (0..10_000).map(|i| i as f64 * 2.0).collect();
        let plan = TranscodePlan {
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&indexed(&keyframes), 20_000.0, 6).unwrap(),
                format: SegmentFormat::Ts,
                generate_pts: false,
                codec: "avc1.640029".into(),
                bitrate: None,
                labels: None,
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
    fn copies_with_silence_until_late_audio() {
        let late = TranscodePlan {
            audio_start_secs: 30.0,
            ..copy_plan(false)
        };
        // The audio starts in segment 3 (27.736 to 34.535).
        let (args, end) = copy_args(&late, 0);
        assert_eq!(end, 3);
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-copyts -i file:/m/movie.mkv -f lavfi -i anullsrc=r=48000:cl=stereo:d=27.736000 \
                 -map 0:0 -map 1:a:0 -sn"
            ),
            "{joined}"
        );
        assert!(joined.contains("-c:v copy -c:a aac"), "{joined}");
        assert_eq!(
            value_of(&args, "-segment_times"),
            "9.301000,20.103000,27.736000"
        );
        assert!(!args.contains(&"-af".to_string()));

        // After a seek, the silence starts where the video does.
        let (args, end) = copy_args(&late, 1);
        assert_eq!(end, 3);
        assert!(
            args.join(" ").contains(
                "-ss 9.201000 -i file:/m/movie.mkv -itsoffset 9.201000 -f lavfi \
                 -i anullsrc=r=48000:cl=stereo:d=18.535000 -map 0:0 -map 1:a:0"
            ),
            "{args:?}"
        );
        assert_eq!(value_of(&args, "-segment_times"), "10.802000,18.435000");

        // The segment where the audio starts: silence from the seek point.
        let (args, end) = copy_args(&late, 3);
        assert_eq!(end, 8);
        assert_eq!(
            value_of(&args, "-af"),
            "atrim=start=27.636000,aresample=48000:async=1:first_pts=1326528"
        );
        assert!(!args.join(" ").contains("anullsrc"));
        assert_eq!(copy_args(&late, 4), copy_args(&copy_plan(false), 4));

        // Copied audio is left alone (it isn't copied when it starts late).
        let copied = TranscodePlan {
            audio_start_secs: 30.0,
            ..copy_plan(true)
        };
        assert_eq!(copy_args(&copied, 0), copy_args(&copy_plan(true), 0));
    }

    #[test]
    fn labels_the_range_and_frame_rate_of_copied_video() {
        let video = |transfer: Option<&str>| StreamInfo {
            index: 0,
            kind: "video".into(),
            codec: Some("hevc".into()),
            profile: Some("Main 10".into()),
            language: None,
            title: None,
            default: true,
            forced: false,
            hearing_impaired: false,
            channels: None,
            width: Some(3840),
            height: Some(2160),
            pix_fmt: Some("yuv420p10le".into()),
            level: Some(153),
            color_transfer: transfer.map(String::from),
            frame_rate: Some(23.976),
        };
        let master = |labels: Option<VideoLabels>| {
            let mut plan = hevc_plan(indexed(&KEYFRAMES));
            plan.copy_video.as_mut().unwrap().labels = labels;
            master_playlist(&plan, &[])
        };
        for (transfer, range) in [
            (Some("smpte2084"), "PQ"),
            (Some("arib-std-b67"), "HLG"),
            (Some("bt709"), "SDR"),
            (None, "SDR"),
        ] {
            let labels = VideoLabels::new(&video(transfer), 24_000.0 / 1001.0);
            assert_eq!(labels.range, range);
            let playlist = master(Some(labels));
            assert!(
                playlist.contains(&format!(
                    "RESOLUTION=3840x2160,FRAME-RATE=23.976,VIDEO-RANGE={range},CODECS="
                )),
                "{playlist}"
            );
        }
        // Neither without the other.
        let playlist = master(None);
        assert!(
            !playlist.contains("FRAME-RATE") && !playlist.contains("VIDEO-RANGE"),
            "{playlist}"
        );
        // Encoded video is H.264 in SDR, as players expect without labels.
        let playlist = master_playlist(&plan(), &[]);
        assert!(!playlist.contains("VIDEO-RANGE"), "{playlist}");
        assert!(playlist.starts_with("#EXTM3U\n#EXT-X-VERSION:3\n"));
    }

    #[test]
    fn describes_copied_streams() {
        let master = master_playlist(&copy_plan(true), &[]);
        // Without sizes from the index: twice the file's 12 Mb/s, the
        // copied AC-3 and 5% for the container.
        assert!(
            master.contains("BANDWIDTH=25872000,RESOLUTION=1920x1080"),
            "{master}"
        );
        assert!(master.contains("CODECS=\"avc1.640029,ac-3\""), "{master}");
        let master = master_playlist(&copy_plan(false), &[]);
        assert!(
            master.contains("CODECS=\"avc1.640029,mp4a.40.2\""),
            "{master}"
        );
        // Encoded video keeps its description.
        assert!(master_playlist(&plan(), &[]).contains("CODECS=\"avc1.640028,mp4a.40.2\""));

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
                frame_rate: None,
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
            discard: None,
            format: SegmentFormat::Ts,
        };
        collect_finished(path, &mut copy, 8).await;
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
        collect_finished(path, &mut copy, 8).await;
        assert_eq!(copy.listed, 3);
        assert!(path.join("6.ts").exists());

        // ffmpeg reached the end of the file before being stopped: the run's
        // last segment goes past its cut point.
        std::fs::write(path.join("j1-7.part"), "j1-7.part").unwrap();
        std::fs::write(
            path.join("j1-segments.csv"),
            "j1-4.part,0.0,6.0\nj1-5.part,6.0,12.0\nj1-6.part,12.0,18.0\nj1-7.part,18.0,60.0\n",
        )
        .unwrap();
        collect_finished(path, &mut copy, 7).await;
        assert_eq!(copy.listed, 4);
        assert!(!path.join("7.ts").exists() && !path.join("j1-7.part").exists());
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    /// A fragmented MP4 segment as ffmpeg writes it.
    fn fmp4_segment(fragments: usize) -> Vec<u8> {
        let mut data = [mp4_box(b"ftyp", b"iso5"), mp4_box(b"moov", &[1; 40])].concat();
        for _ in 0..fragments {
            data.extend(mp4_box(b"moof", &[2; 16]));
            data.extend(mp4_box(b"mdat", &[3; 64]));
        }
        data
    }

    #[test]
    fn splits_fragmented_mp4() {
        let data = fmp4_segment(2);
        assert_eq!(fmp4_init(&data), Some(&data[..60]));
        assert_eq!(fmp4_media(&data), &data[60..]);
        assert_eq!(fmp4_media(&data[60..]), &data[60..]);
        // Still being written.
        assert_eq!(fmp4_init(&data[..50]), None);
        assert_eq!(fmp4_init(&data[60..]), None);
        let mut large = mp4_box(b"ftyp", b"iso5");
        large.extend_from_slice(&1u32.to_be_bytes());
        large.extend_from_slice(b"moov");
        large.extend_from_slice(&24u64.to_be_bytes());
        large.extend_from_slice(&[1; 8]);
        assert_eq!(fmp4_init(&large), Some(&large[..]));
    }

    #[tokio::test]
    async fn names_fragmented_mp4_segments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        // A run from segment 3 that begins before it: 2 isn't used.
        for index in [2, 3] {
            std::fs::write(path.join(format!("j4-{index}.part")), fmp4_segment(1)).unwrap();
        }
        let mut copy = CopyJob {
            prefix: "j4-".into(),
            listed: 0,
            discard: Some(2),
            format: SegmentFormat::Fmp4,
        };
        save_init_segment(path, "j4-").await;
        assert_eq!(
            std::fs::read(path.join(INIT_SEGMENT)).unwrap(),
            &fmp4_segment(1)[..60]
        );
        std::fs::write(
            path.join("j4-segments.csv"),
            "j4-2.part,0.0,6.0\nj4-3.part,6.0,12.0\n",
        )
        .unwrap();
        collect_finished(path, &mut copy, 8).await;
        assert!(!path.join("2.m4s").exists() && !path.join("j4-2.part").exists());
        assert_eq!(std::fs::read(path.join("3.m4s")).unwrap(), fmp4_segment(1));
        assert!(!path.join("3.ts").exists());
    }

    fn hevc_plan(keyframes: Keyframes) -> TranscodePlan {
        TranscodePlan {
            source_width: Some(3840),
            source_height: Some(2160),
            copy_video: Some(CopiedVideo {
                segments: Segments::at_keyframes(&keyframes, 60.019, 6).unwrap(),
                codec: "hvc1.2.4.L153.B0".into(),
                bitrate: None,
                format: SegmentFormat::Fmp4,
                generate_pts: false,
                labels: None,
            }),
            ..plan()
        }
    }

    #[test]
    fn copies_hevc_into_fragmented_mp4() {
        let plan = hevc_plan(indexed(&KEYFRAMES));
        let (args, end) = copy_args(&plan, 3);
        assert_eq!(end, 8);
        let joined = args.join(" ");
        assert!(
            joined.contains("-c:v copy -tag:v hvc1 -c:a aac"),
            "{joined}"
        );
        assert!(
            joined.contains(&format!(
                "-f segment -segment_format mp4 -segment_format_options {FMP4_OPTIONS} \
                 -segment_times 6.799000,13.305000,20.479000,27.277000"
            )),
            "{joined}"
        );
        assert_eq!(value_of(&args, "-segment_start_number"), "3");
        assert!(args.last().unwrap().ends_with("j2-%d.part"));

        let segments = &plan.copy_video.as_ref().unwrap().segments;
        let playlist = segments.playlist(plan.segment_format());
        assert!(
            playlist.starts_with(
                "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:11\n#EXT-X-MEDIA-SEQUENCE:0\n\
                 #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:9.301000,\n0.m4s\n"
            ),
            "{playlist}"
        );
        assert!(master_playlist(&plan, &[]).contains("CODECS=\"hvc1.2.4.L153.B0,mp4a.40.2\""));
        // H.264 stays in MPEG-TS.
        assert_eq!(copy_plan(false).segment_format(), SegmentFormat::Ts);
        assert!(
            !copy_args(&copy_plan(false), 3)
                .0
                .contains(&"-tag:v".to_string())
        );
        assert_eq!(SegmentFormat::for_codec("hevc"), SegmentFormat::Fmp4);
        assert_eq!(SegmentFormat::for_codec("h264"), SegmentFormat::Ts);
    }

    #[test]
    fn copies_scanned_files_with_preroll() {
        let plan = hevc_plan(scanned(&KEYFRAMES));
        // From the start: no seek, cut points from the first keyframe.
        let (args, _) = copy_args(&plan, 0);
        let joined = args.join(" ");
        assert!(joined.contains("-copyts -i file:/m/movie.mkv"), "{joined}");
        assert!(!joined.contains("-ss") && !joined.contains("copypriorss"));
        assert_eq!(
            value_of(&args, "-segment_times"),
            "9.301000,20.103000,27.736000,34.535000,41.041000,48.215000,55.013000"
        );
        // Segment 3 (27.736 in the playlist, 29.136 in the file): the video
        // begins at 22.421 after seeking to just past 21.503, and the
        // stretch up to the segment is written as segment 2.
        let (args, end) = copy_args(&plan, 3);
        assert_eq!(end, 8);
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-copyts -noaccurate_seek -seek_timestamp 1 -ss 21.513000 -i file:/m/movie.mkv"
            ),
            "{joined}"
        );
        assert!(joined.contains("-copypriorss 0"));
        assert_eq!(value_of(&args, "-af"), "atrim=start=21.513000");
        assert_eq!(
            value_of(&args, "-segment_times"),
            "6.715000,13.514000,20.020000,27.194000,33.992000"
        );
        assert_eq!(value_of(&args, "-segment_start_number"), "2");

        // Late audio: silence from the seek point, which is on the file's
        // timeline.
        let late = TranscodePlan {
            audio_start_secs: 30.0,
            ..plan.clone()
        };
        let (args, end) = copy_args(&late, 1);
        assert_eq!(end, 3);
        assert!(
            args.join(" ").contains(
                "-ss 3.913000 -i file:/m/movie.mkv -itsoffset 3.913000 -f lavfi \
                 -i anullsrc=r=48000:cl=stereo:d=25.223000"
            ),
            "{args:?}"
        );
        let (args, _) = copy_args(&late, 0);
        assert!(
            args.join(" ").contains(
                "-i file:/m/movie.mkv -itsoffset 1.400000 -f lavfi \
                 -i anullsrc=r=48000:cl=stereo:d=27.736000"
            ),
            "{args:?}"
        );
        let (args, _) = copy_args(&late, 3);
        assert_eq!(
            value_of(&args, "-af"),
            "atrim=start=21.513000,aresample=48000:async=1:first_pts=1032624"
        );
    }

    #[test]
    fn trims_converted_audio_after_seeking() {
        // ffmpeg's own trimming would start the audio late in a file that
        // doesn't start at zero; atrim starts it at the seek point.
        let (args, _) = copy_args(&copy_plan(false), 3);
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-copyts -noaccurate_seek -seek_timestamp 1 -ss 27.636000 -i file:/m/movie.mkv"
            ),
            "{joined}"
        );
        assert_eq!(value_of(&args, "-af"), "atrim=start=27.636000");
        // Not from the start, where there's nothing to trim, nor for copied
        // audio.
        let (args, _) = copy_args(&copy_plan(false), 0);
        assert!(!args.iter().any(|a| a == "-af" || a == "-noaccurate_seek"));
        let (args, _) = copy_args(&copy_plan(true), 3);
        assert!(!args.iter().any(|a| a == "-af" || a == "-noaccurate_seek"));
    }

    #[test]
    fn copies_indexed_files_that_start_late_on_their_own_timeline() {
        // The file's timestamps start at 5 s, so its keyframes are 5 s
        // later than KEYFRAMES; the playlist starts at zero.
        let keyframes = Keyframes {
            times: KEYFRAMES.iter().map(|t| t + 5.0).collect(),
            origin: 5.0,
            source: KeyframeSource::Index,
            bytes: None,
        };
        let segments = Segments::at_keyframes(&keyframes, 60.019, 6).unwrap();
        let plain = Segments::at_keyframes(&indexed(&KEYFRAMES), 60.019, 6).unwrap();
        assert_eq!(segments.count(), plain.count());
        assert!(
            (0..segments.count()).all(|i| (segments.start(i) - plain.start(i)).abs() < 1e-9),
            "{segments:?}"
        );
        let mut plan = copy_plan(false);
        plan.copy_video.as_mut().unwrap().segments = segments;
        let (args, _) = copy_args(&plan, 3);
        let joined = args.join(" ");
        // Seeks and trims on the file's timeline.
        assert!(
            joined.contains("-seek_timestamp 1 -ss 32.636000 -i file:/m/movie.mkv"),
            "{joined}"
        );
        assert_eq!(value_of(&args, "-af"), "atrim=start=32.636000");
        // Cut points are the same distances apart.
        assert_eq!(
            value_of(&args, "-segment_times"),
            value_of(&copy_args(&copy_plan(false), 3).0, "-segment_times")
        );

        // Silence before late audio starts where the file does.
        let late = TranscodePlan {
            audio_start_secs: 30.0,
            ..plan
        };
        let (args, _) = copy_args(&late, 0);
        assert!(
            args.join(" ")
                .contains("-itsoffset 5.000000 -f lavfi -i anullsrc"),
            "{args:?}"
        );
    }

    #[test]
    fn generates_timestamps_for_avi() {
        let mut plan = copy_plan(false);
        plan.copy_video.as_mut().unwrap().generate_pts = true;
        let joined = copy_args(&plan, 3).0.join(" ");
        assert!(
            joined.contains(
                "-copyts -fflags +genpts -noaccurate_seek -seek_timestamp 1 -ss 27.636000 -i"
            ),
            "{joined}"
        );
        assert!(
            !copy_args(&copy_plan(false), 3)
                .0
                .contains(&"+genpts".to_string())
        );
    }
}
