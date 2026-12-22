//! Finding ffmpeg and ffprobe and checking which encoders they support.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde::Serialize;

use super::background_command;
use super::cuda::Cuda;
use crate::config::TranscodeConfig;

#[derive(Debug, Clone, Serialize)]
pub struct FfmpegInfo {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub version: String,
    /// The H.264 encoder used for transcoding.
    pub video_encoder: String,
    #[serde(skip)]
    pub encoders: BTreeSet<String>,
    #[serde(skip)]
    pub filters: BTreeSet<String>,
    /// Hardware decoders (`-hwaccel` methods).
    #[serde(skip)]
    pub hwaccels: BTreeSet<String>,
    /// ffmpeg can list the frames it encodes (`-stats_enc_post`, 6.1 and
    /// later).
    #[serde(skip)]
    pub encoder_stats: bool,
    /// Set when transcodes decode and scale on an NVIDIA card.
    #[serde(skip)]
    pub cuda: Option<Arc<Cuda>>,
}

impl FfmpegInfo {
    /// HDR to SDR conversion needs the zscale (zimg) and tonemap filters.
    pub fn supports_tonemapping(&self) -> bool {
        self.filters.contains("zscale") && self.filters.contains("tonemap")
    }
}

/// H.264 encoders Watchip knows how to drive, in order of preference for
/// "auto" (hardware first on macOS, where VideoToolbox is always present).
const KNOWN_H264_ENCODERS: &[&str] = &["libx264", "h264_videotoolbox", "h264_nvenc", "h264_qsv"];

/// Looks for ffmpeg and ffprobe. Returns `None` when either is missing; the
/// server still runs, but can't read media info or transcode. `cuda_cache`
/// is where compiled GPU code is kept when decoding on an NVIDIA card.
pub async fn detect(config: &TranscodeConfig, cuda_cache: &Path) -> Option<FfmpegInfo> {
    let ffmpeg = config
        .ffmpeg_path
        .clone()
        .or_else(|| find_binary("ffmpeg"))?;
    let ffprobe = config
        .ffprobe_path
        .clone()
        .or_else(|| sibling(&ffmpeg, "ffprobe"))
        .or_else(|| find_binary("ffprobe"))?;

    let version = run_stdout(&ffmpeg, &["-hide_banner", "-version"])
        .await?
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    let encoders = run_stdout(&ffmpeg, &["-hide_banner", "-encoders"])
        .await
        .map(|out| parse_encoders(&out))
        .unwrap_or_default();
    let filters = run_stdout(&ffmpeg, &["-hide_banner", "-filters"])
        .await
        .map(|out| parse_filters(&out))
        .unwrap_or_default();
    let hwaccels = run_stdout(&ffmpeg, &["-hide_banner", "-hwaccels"])
        .await
        .map(|out| parse_hwaccels(&out))
        .unwrap_or_default();
    let encoder_stats = run_stdout(&ffmpeg, &["-hide_banner", "-h", "long"])
        .await
        .is_some_and(|out| has_option(&out, "-stats_enc_post"));
    let video_encoder = choose_encoder(&config.video_encoder, &encoders);
    let cuda = Cuda::detect(
        config.hardware_decoding,
        &video_encoder,
        &hwaccels,
        &filters,
        cuda_cache,
    )
    .map(Arc::new);

    Some(FfmpegInfo {
        ffmpeg,
        ffprobe,
        version,
        video_encoder,
        encoders,
        filters,
        hwaccels,
        encoder_stats,
        cuda,
    })
}

fn choose_encoder(requested: &str, available: &BTreeSet<String>) -> String {
    if requested != "auto" {
        if !available.contains(requested) {
            tracing::warn!(
                "configured video encoder {requested} isn't available in this ffmpeg build"
            );
        }
        return requested.to_string();
    }
    if cfg!(target_os = "macos") && available.contains("h264_videotoolbox") {
        return "h264_videotoolbox".to_string();
    }
    KNOWN_H264_ENCODERS
        .iter()
        .find(|name| available.contains(**name))
        .unwrap_or(&"libx264")
        .to_string()
}

fn parse_encoders(output: &str) -> BTreeSet<String> {
    // Lines look like " V....D libx264    libx264 H.264 / AVC ..."
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            (flags.len() == 6
                && flags.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
                && is_name(name))
            .then(|| name.to_string())
        })
        .collect()
}

fn parse_filters(output: &str) -> BTreeSet<String> {
    // Lines look like " TSC zscale    V->V    Apply resizing..." (ffmpeg 9
    // prints two flag columns instead of three).
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            let io = parts.next()?;
            let flags_ok = (2..=3).contains(&flags.len())
                && flags
                    .chars()
                    .all(|c| matches!(c, 'T' | 'S' | 'C' | 'A' | '.' | '|'));
            (flags_ok && io.contains("->") && is_name(name)).then(|| name.to_string())
        })
        .collect()
}

fn parse_hwaccels(output: &str) -> BTreeSet<String> {
    // "Hardware acceleration methods:" followed by one name per line.
    output
        .lines()
        .skip_while(|line| !line.trim_end().ends_with(':'))
        .skip(1)
        .map(str::trim)
        .filter(|name| !name.is_empty() && is_name(name))
        .map(str::to_string)
        .collect()
}

/// Whether ffmpeg's help lists an option. Lines look like
/// "-stats_enc_post     write encoding stats after encoding".
fn has_option(help: &str, option: &str) -> bool {
    help.lines()
        .any(|line| line.split_whitespace().next() == Some(option))
}

fn is_name(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn find_binary(name: &str) -> Option<PathBuf> {
    if let Ok(path) = which::which(name) {
        return Some(path);
    }
    // Services started outside a login shell often lack Homebrew's PATH.
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
        .iter()
        .map(|dir| Path::new(dir).join(&exe))
        .find(|path| path.is_file())
}

fn sibling(binary: &Path, name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let candidate = binary.parent()?.join(file);
    candidate.is_file().then_some(candidate)
}

async fn run_stdout(program: &Path, args: &[&str]) -> Option<String> {
    let output = background_command(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_encoder_list() {
        let out = "Encoders:\n V..... = Video\n ------\n V....D libx264              libx264 H.264\n V....D h264_videotoolbox    VideoToolbox H.264 Encoder\n A....D aac                  AAC (Advanced Audio Coding)\n";
        let encoders = parse_encoders(out);
        assert!(encoders.contains("libx264"));
        assert!(encoders.contains("h264_videotoolbox"));
        assert!(encoders.contains("aac"));
        assert!(!encoders.contains("="));
    }

    #[test]
    fn parses_filter_list() {
        let out = "Filters:\n  T.. = Timeline support\n ... zscale            V->V       Apply resizing\n .S tonemap           V->V       Conversion to/from different dynamic ranges.\n";
        let filters = parse_filters(out);
        assert!(filters.contains("zscale"));
        assert!(filters.contains("tonemap"));
        assert!(!filters.contains("="));
    }

    #[test]
    fn parses_hwaccel_list() {
        let out = "Hardware acceleration methods:\nvdpau\ncuda\nvaapi\nqsv\n\n";
        let hwaccels = parse_hwaccels(out);
        assert_eq!(hwaccels.len(), 4);
        assert!(hwaccels.contains("cuda"));
        assert!(parse_hwaccels("Hardware acceleration methods:\n\n").is_empty());
    }

    #[test]
    fn finds_options_in_help() {
        let out = "Per-stream options:\n-stats_enc_pre      write encoding stats before encoding\n\
                   -stats_enc_post     write encoding stats after encoding\n\
                   -stats_enc_post_fmt  format of the stats written with -stats_enc_post\n";
        assert!(has_option(out, "-stats_enc_post"));
        assert!(!has_option(out, "-stats_mux_pre"));
        assert!(!has_option(
            "-progress url  write -stats_enc_post",
            "-stats_enc_post"
        ));
    }

    #[test]
    fn auto_prefers_available_encoders() {
        let only_x264: BTreeSet<String> = ["libx264".to_string()].into();
        assert_eq!(choose_encoder("auto", &only_x264), "libx264");
        assert_eq!(choose_encoder("h264_nvenc", &only_x264), "h264_nvenc");
    }
}
