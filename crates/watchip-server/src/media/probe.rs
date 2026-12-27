//! Reading container, codec and stream details with ffprobe.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use super::{background_command, ffmpeg_file_arg, language};
use crate::db::items::FileInfo;

const PROBE_TIMEOUT: Duration = Duration::from_secs(120);

/// One stream of a media file, as stored in `media_files.streams`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub index: i64,
    /// "video", "audio", "subtitle", ...
    pub kind: String,
    pub codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub forced: bool,
    /// Subtitles for the deaf and hard of hearing (SDH).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hearing_impaired: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pix_fmt: Option<String>,
    /// Codec level of a video stream as ffprobe gives it, e.g. 41 for H.264
    /// level 4.1. Missing for files probed before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<i64>,
    /// "smpte2084" (HDR10/PQ) or "arib-std-b67" (HLG) for HDR video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_transfer: Option<String>,
    /// Frames per second of a video stream, e.g. 23.976. Missing for files
    /// probed before it was recorded (`video_frame_rate` finds it then).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Debug, Deserialize)]
struct ProbeFormat {
    format_name: Option<String>,
    duration: Option<String>,
    bit_rate: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    index: i64,
    codec_type: Option<String>,
    codec_name: Option<String>,
    profile: Option<String>,
    pix_fmt: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    channels: Option<i64>,
    level: Option<i64>,
    color_transfer: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    tags: Tags,
}

#[derive(Debug, Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    default: i64,
    #[serde(default)]
    forced: i64,
    #[serde(default)]
    attached_pic: i64,
    #[serde(default)]
    hearing_impaired: i64,
}

#[derive(Debug, Default, Deserialize)]
struct Tags {
    language: Option<String>,
    title: Option<String>,
}

pub async fn probe(ffprobe: &Path, file: &Path) -> anyhow::Result<FileInfo> {
    let mut command = background_command(ffprobe);
    command
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(PROBE_TIMEOUT, command.output())
        .await
        .context("ffprobe timed out")?
        .context("running ffprobe")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed: {}", stderr.trim());
    }
    let parsed: ProbeOutput =
        serde_json::from_slice(&output.stdout).context("parsing ffprobe output")?;
    Ok(to_file_info(parsed, file))
}

/// How long finding a stream's first packet may take. ffprobe reads the
/// file up to that packet, so a track that starts very late takes a while.
const FIRST_PACKET_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct PacketOutput {
    #[serde(default)]
    packets: Vec<PacketTimes>,
    format: Option<FormatStart>,
}

#[derive(Debug, Deserialize)]
struct PacketTimes {
    pts_time: Option<String>,
    dts_time: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FormatStart {
    start_time: Option<String>,
}

/// When a stream's first packet comes, in seconds after the start of the
/// file; `None` when the stream has no packets at all. The start times
/// ffprobe reports for streams can't tell: a track with nothing in the
/// first few seconds gets the file's start time.
pub async fn first_packet_secs(
    ffprobe: &Path,
    file: &Path,
    stream_index: i64,
) -> anyhow::Result<Option<f64>> {
    let mut command = background_command(ffprobe);
    command
        .args(["-v", "error", "-select_streams"])
        .arg(stream_index.to_string())
        // Reads up to the stream's first packet.
        .args(["-read_intervals", "%+#1"])
        .args([
            "-show_entries",
            "packet=pts_time,dts_time:format=start_time",
        ])
        .args(["-of", "json", "-i"])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(FIRST_PACKET_TIMEOUT, command.output())
        .await
        .context("ffprobe timed out")?
        .context("running ffprobe")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed: {}", stderr.trim());
    }
    let parsed: PacketOutput =
        serde_json::from_slice(&output.stdout).context("parsing ffprobe output")?;
    Ok(first_packet_from(&parsed))
}

/// Where the file's timestamps start, in seconds: ffmpeg's start time for
/// the whole file, which it subtracts when converting (so that an encoded
/// stream and extracted subtitles start at zero). Usually 0, but files cut
/// from a broadcast or a stream can start anywhere.
pub async fn start_secs(ffprobe: &Path, file: &Path) -> anyhow::Result<f64> {
    let mut command = background_command(ffprobe);
    command
        .args(["-v", "error", "-show_entries", "format=start_time"])
        .args(["-of", "json", "-i"])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(FIRST_PACKET_TIMEOUT, command.output())
        .await
        .context("ffprobe timed out")?
        .context("running ffprobe")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed: {}", stderr.trim());
    }
    let parsed: PacketOutput =
        serde_json::from_slice(&output.stdout).context("parsing ffprobe output")?;
    Ok(parsed
        .format
        .and_then(|f| f.start_time)
        .and_then(|t| t.parse::<f64>().ok())
        .filter(|t| t.is_finite())
        .unwrap_or(0.0))
}

/// ffprobe's frame rates are fractions such as "24000/1001", and "0/0" when
/// unknown. The average rate is the one to go by; the "real" base rate is
/// twice it for some interlaced video, so it's only the fallback.
fn frame_rate(average: Option<&str>, base: Option<&str>) -> Option<f64> {
    let parse = |text: &str| {
        let (numerator, denominator) = text.split_once('/').unwrap_or((text, "1"));
        let rate =
            numerator.trim().parse::<f64>().ok()? / denominator.trim().parse::<f64>().ok()?;
        (rate.is_finite() && rate > 1.0 && rate < 1000.0).then_some(rate)
    };
    average.and_then(parse).or_else(|| base.and_then(parse))
}

#[derive(Debug, Deserialize)]
struct FrameRateOutput {
    #[serde(default)]
    streams: Vec<FrameRates>,
}

#[derive(Debug, Deserialize)]
struct FrameRates {
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
}

/// The frame rate of one video stream, for files probed before
/// `StreamInfo::frame_rate` was recorded. Reads only the file's header.
pub async fn video_frame_rate(
    ffprobe: &Path,
    file: &Path,
    stream_index: i64,
) -> anyhow::Result<Option<f64>> {
    let mut command = background_command(ffprobe);
    command
        .args(["-v", "error", "-select_streams"])
        .arg(stream_index.to_string())
        .args(["-show_entries", "stream=avg_frame_rate,r_frame_rate"])
        .args(["-of", "json", "-i"])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(FIRST_PACKET_TIMEOUT, command.output())
        .await
        .context("ffprobe timed out")?
        .context("running ffprobe")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed: {}", stderr.trim());
    }
    let parsed: FrameRateOutput =
        serde_json::from_slice(&output.stdout).context("parsing ffprobe output")?;
    Ok(parsed
        .streams
        .first()
        .and_then(|s| frame_rate(s.avg_frame_rate.as_deref(), s.r_frame_rate.as_deref())))
}

/// How long reading the packets of one HLS segment may take.
const SEGMENT_PACKETS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
struct PacketEnds {
    #[serde(default)]
    packets: Vec<PacketEnd>,
}

#[derive(Debug, Deserialize)]
struct PacketEnd {
    pts_time: Option<String>,
    duration_time: Option<String>,
}

/// Where the last packet of the first audio stream in `file` (a short file,
/// such as an HLS segment) ends: its presentation time plus its duration, in
/// seconds as the file's timestamps say. `None` when it has no audio.
pub async fn audio_end_secs(ffprobe: &Path, file: &Path) -> anyhow::Result<Option<f64>> {
    let mut command = background_command(ffprobe);
    command
        .args(["-v", "error", "-select_streams", "a:0"])
        .args(["-show_entries", "packet=pts_time,duration_time"])
        .args(["-of", "json", "-i"])
        .arg(ffmpeg_file_arg(file))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(SEGMENT_PACKETS_TIMEOUT, command.output())
        .await
        .context("ffprobe timed out")?
        .context("running ffprobe")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed: {}", stderr.trim());
    }
    let parsed: PacketEnds =
        serde_json::from_slice(&output.stdout).context("parsing ffprobe output")?;
    Ok(packets_end(&parsed.packets))
}

/// The latest end of the packets. A packet without a duration (the first
/// one of a fragmented MP4 file can lack it) is taken to last as long as
/// the one before.
fn packets_end(packets: &[PacketEnd]) -> Option<f64> {
    let seconds = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|t| t.is_finite())
    };
    let mut end: Option<f64> = None;
    let mut last_duration = 0.0;
    for packet in packets {
        let Some(pts) = seconds(&packet.pts_time) else {
            continue;
        };
        if let Some(duration) = seconds(&packet.duration_time) {
            last_duration = duration;
        }
        let packet_end = pts + last_duration;
        end = Some(end.map_or(packet_end, |e: f64| e.max(packet_end)));
    }
    end
}

fn first_packet_from(output: &PacketOutput) -> Option<f64> {
    let seconds = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|t| t.is_finite())
    };
    let packet = output.packets.first()?;
    let start = output
        .format
        .as_ref()
        .and_then(|f| seconds(&f.start_time))
        .unwrap_or(0.0);
    // A packet without timestamps tells nothing; take it as at the start.
    let time = seconds(&packet.pts_time)
        .or_else(|| seconds(&packet.dts_time))
        .unwrap_or(start);
    Some(time - start)
}

fn to_file_info(probe: ProbeOutput, file: &Path) -> FileInfo {
    let streams: Vec<StreamInfo> = probe
        .streams
        .iter()
        .filter(|s| s.disposition.attached_pic == 0)
        .map(|s| StreamInfo {
            index: s.index,
            kind: s
                .codec_type
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            codec: s.codec_name.clone(),
            profile: s.profile.clone(),
            language: s.tags.language.as_deref().and_then(language::normalize),
            title: s.tags.title.clone(),
            default: s.disposition.default != 0,
            forced: s.disposition.forced != 0,
            hearing_impaired: s.disposition.hearing_impaired != 0,
            channels: s.channels,
            width: s.width,
            height: s.height,
            pix_fmt: s.pix_fmt.clone(),
            level: s
                .level
                .filter(|level| *level > 0 && s.codec_type.as_deref() == Some("video")),
            color_transfer: s.color_transfer.clone(),
            frame_rate: (s.codec_type.as_deref() == Some("video"))
                .then(|| frame_rate(s.avg_frame_rate.as_deref(), s.r_frame_rate.as_deref()))
                .flatten(),
        })
        .collect();

    let video = streams.iter().find(|s| s.kind == "video");
    let audio = default_audio_stream(&streams);
    let format = probe.format.as_ref();

    FileInfo {
        container: format
            .and_then(|f| f.format_name.as_deref())
            .map(|name| normalize_container(name, file)),
        duration_secs: format
            .and_then(|f| f.duration.as_deref())
            .and_then(|d| d.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0),
        bitrate: format
            .and_then(|f| f.bit_rate.as_deref())
            .and_then(|b| b.parse().ok()),
        video_codec: video.and_then(|v| v.codec.clone()),
        video_profile: video.and_then(|v| v.profile.clone()),
        pix_fmt: video.and_then(|v| v.pix_fmt.clone()),
        width: video.and_then(|v| v.width),
        height: video.and_then(|v| v.height),
        audio_codec: audio.and_then(|a| a.codec.clone()),
        audio_channels: audio.and_then(|a| a.channels),
        streams_json: serde_json::to_string(&streams).ok(),
        probe_error: None,
        probed: true,
    }
}

/// The audio stream played by default: the one flagged default, else the first.
pub fn default_audio_stream(streams: &[StreamInfo]) -> Option<&StreamInfo> {
    streams
        .iter()
        .filter(|s| s.kind == "audio")
        .find(|s| s.default)
        .or_else(|| streams.iter().find(|s| s.kind == "audio"))
}

/// Maps ffprobe's format names to the short names clients know.
pub fn normalize_container(format_name: &str, file: &Path) -> String {
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let first = format_name.split(',').next().unwrap_or(format_name);
    match first {
        "mov" if ext == "mov" => "mov".to_string(),
        "mov" => "mp4".to_string(),
        "matroska" if ext == "webm" => "webm".to_string(),
        "matroska" => "mkv".to_string(),
        "mpegts" => "ts".to_string(),
        "mpeg" => "mpeg".to_string(),
        other => other.to_string(),
    }
}

/// Container name guessed from the file extension, for files that couldn't
/// be probed.
pub fn container_from_extension(file: &Path) -> Option<String> {
    let ext = file.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "m4v" => "mp4".to_string(),
        "m2ts" | "mts" => "ts".to_string(),
        "mpg" => "mpeg".to_string(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "streams": [
            {"index": 0, "codec_type": "video", "codec_name": "hevc", "profile": "Main 10",
             "level": 153, "pix_fmt": "yuv420p10le", "width": 3840, "height": 2160, "color_transfer": "smpte2084",
             "avg_frame_rate": "24000/1001", "r_frame_rate": "24000/1001",
             "disposition": {"default": 1, "forced": 0, "attached_pic": 0}},
            {"index": 1, "codec_type": "audio", "codec_name": "eac3", "channels": 6, "level": -99,
             "avg_frame_rate": "0/0", "r_frame_rate": "0/0",
             "disposition": {"default": 0}, "tags": {"language": "eng", "title": "Surround"}},
            {"index": 2, "codec_type": "audio", "codec_name": "aac", "channels": 2,
             "disposition": {"default": 1}, "tags": {"language": "swe"}},
            {"index": 3, "codec_type": "subtitle", "codec_name": "subrip",
             "disposition": {"default": 0, "forced": 1}, "tags": {"language": "und"}},
            {"index": 5, "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle",
             "disposition": {"hearing_impaired": 1}, "tags": {"language": "deu"}},
            {"index": 4, "codec_type": "video", "codec_name": "mjpeg",
             "disposition": {"attached_pic": 1}}
        ],
        "format": {"format_name": "matroska,webm", "duration": "5400.123", "bit_rate": "20000000"}
    }"#;

    #[test]
    fn converts_probe_output() {
        let probe: ProbeOutput = serde_json::from_str(SAMPLE).unwrap();
        let info = to_file_info(probe, Path::new("/m/movie.mkv"));
        assert_eq!(info.container.as_deref(), Some("mkv"));
        assert_eq!(info.duration_secs, Some(5400.123));
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert_eq!(info.pix_fmt.as_deref(), Some("yuv420p10le"));
        assert_eq!(info.height, Some(2160));
        // The stream flagged default wins over the first audio stream.
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.audio_channels, Some(2));
        let streams: Vec<StreamInfo> =
            serde_json::from_str(info.streams_json.as_deref().unwrap()).unwrap();
        assert_eq!(streams.len(), 5, "cover art is dropped");
        assert_eq!(streams[0].level, Some(153));
        assert_eq!(streams[1].level, None, "audio levels are dropped");
        assert!((streams[0].frame_rate.unwrap() - 23.976).abs() < 0.001);
        assert_eq!(streams[1].frame_rate, None);
        assert_eq!(streams[3].language, None, "'und' language is dropped");
        assert!(streams[3].forced);
        assert_eq!(streams[4].language.as_deref(), Some("ger"), "normalised");
        assert!(streams[4].hearing_impaired);
    }

    #[test]
    fn reads_frame_rates() {
        assert_eq!(frame_rate(Some("25/1"), Some("50/1")), Some(25.0));
        assert_eq!(
            frame_rate(Some("0/0"), Some("30000/1001")),
            Some(30000.0 / 1001.0)
        );
        assert_eq!(frame_rate(Some("24"), None), Some(24.0));
        assert_eq!(frame_rate(Some("0/0"), Some("90000/1")), None);
        assert_eq!(frame_rate(Some("1/0"), None), None);
        assert_eq!(frame_rate(None, None), None);
    }

    #[test]
    fn reads_first_packets() {
        let read = |json: &str| first_packet_from(&serde_json::from_str(json).unwrap());
        let late = r#"{"packets": [{"pts_time": "65.000000", "dts_time": "65.000000"}],
                       "format": {"start_time": "0.000000"}}"#;
        assert_eq!(read(late), Some(65.0));
        // Measured from the start of the file.
        let offset = r#"{"packets": [{"pts_time": "11.5", "dts_time": "11.4"}],
                         "format": {"start_time": "1.5"}}"#;
        assert_eq!(read(offset), Some(10.0));
        let no_pts = r#"{"packets": [{"pts_time": "N/A", "dts_time": "3.0"}], "format": {}}"#;
        assert_eq!(read(no_pts), Some(3.0));
        assert_eq!(read(r#"{"packets": [], "format": {}}"#), None);
        assert_eq!(read("{}"), None);
    }

    #[test]
    fn finds_where_the_audio_ends() {
        let read = |json: &str| {
            let parsed: PacketEnds = serde_json::from_str(json).unwrap();
            packets_end(&parsed.packets)
        };
        // The first packet of a fragmented MP4 segment has no duration.
        let segment = r#"{"packets": [
            {"pts_time": "1874.323333", "duration_time": "N/A"},
            {"pts_time": "1874.344667", "duration_time": "0.021333"},
            {"pts_time": "1874.366000"}
        ]}"#;
        let end = read(segment).unwrap();
        assert!((end - 1874.387333).abs() < 1e-6, "{end}");
        assert_eq!(read(r#"{"packets": []}"#), None);
        assert_eq!(read("{}"), None);
    }

    #[test]
    fn normalizes_containers() {
        let mp4 = Path::new("a.mp4");
        assert_eq!(normalize_container("mov,mp4,m4a,3gp,3g2,mj2", mp4), "mp4");
        assert_eq!(
            normalize_container("mov,mp4,m4a,3gp,3g2,mj2", Path::new("a.mov")),
            "mov"
        );
        assert_eq!(
            normalize_container("matroska,webm", Path::new("a.webm")),
            "webm"
        );
        assert_eq!(normalize_container("mpegts", Path::new("a.ts")), "ts");
        assert_eq!(normalize_container("avi", Path::new("a.avi")), "avi");
    }
}
