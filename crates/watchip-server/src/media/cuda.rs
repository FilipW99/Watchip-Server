//! NVIDIA graphics cards: decoding, scaling and HDR conversion with CUDA.
//!
//! With `h264_nvenc` alone, only the encoding runs on the card. When ffmpeg
//! has the `cuda` hwaccel and the `scale_cuda` filter, the video is also
//! decoded and scaled there, and with `tonemap_cuda` (in Jellyfin's ffmpeg
//! build) HDR is converted there too. On a slow server processor that is the
//! difference between 4K HDR not playing at all and playing at three times
//! real time.
//!
//! The CUDA filters compile their GPU code the first time they're used, which
//! takes half a minute on a slow processor. The driver caches the result in
//! `CUDA_CACHE_PATH` (by default `~/.nv`, often not writable in a container),
//! so Watchip points it into its data directory and fills the cache in the
//! background at start-up.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::process::Command;

use super::ffmpeg::FfmpegInfo;
use super::probe::StreamInfo;
use super::{background_command, ffmpeg_file_arg};
use crate::config::HardwareDecoding;

/// The environment variable that tells the driver where to cache compiled
/// GPU code.
const CACHE_ENV: &str = "CUDA_CACHE_PATH";

/// HDR to SDR conversion on the card (Jellyfin's ffmpeg), after `scale_cuda`
/// has produced P010 frames.
pub const TONEMAP_FILTER: &str =
    "tonemap_cuda=format=yuv420p:p=bt709:t=bt709:m=bt709:tonemap=bt2390:peak=100:desat=0";

/// A warm-up step taking longer than this has hung.
const WARM_UP_TIMEOUT: Duration = Duration::from_secs(180);
/// How long decoding the AV1 sample may take. Cards that can't decode AV1
/// can keep ffmpeg running without producing anything.
const AV1_CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// Encoders for the AV1 sample, in order of preference.
const AV1_ENCODERS: &[&str] = &["libsvtav1", "libaom-av1", "librav1e"];

/// Warms up the CUDA filters in the background, if transcodes use the card.
/// `scratch` is a directory for temporary files.
pub fn spawn_warm_up(ffmpeg: Option<&FfmpegInfo>, scratch: &Path) {
    let Some(info) = ffmpeg else { return };
    let Some(cuda) = info.cuda.clone() else {
        return;
    };
    let (ffmpeg, encoders, scratch) = (
        info.ffmpeg.clone(),
        info.encoders.clone(),
        scratch.to_path_buf(),
    );
    tokio::spawn(async move { cuda.warm_up(&ffmpeg, &encoders, &scratch).await });
}

/// What the card can do for transcodes, shared by every playback session.
#[derive(Debug)]
pub struct Cuda {
    /// Set as `CUDA_CACHE_PATH` for ffmpeg, unless the environment already
    /// sets it.
    cache_dir: Option<PathBuf>,
    /// ffmpeg has `tonemap_cuda`.
    pub tonemap: bool,
    /// The card decodes AV1, as found by the check after the warm-up.
    av1: AtomicBool,
    /// When the warm-up finished; GPU code is compiled and cached from then.
    warmed_up: OnceLock<Instant>,
}

impl Cuda {
    /// Decoding on the card needs h264_nvenc as the encoder (frames stay on
    /// the card from decoder to encoder), the `cuda` hwaccel and `scale_cuda`.
    pub fn detect(
        setting: HardwareDecoding,
        encoder: &str,
        hwaccels: &BTreeSet<String>,
        filters: &BTreeSet<String>,
        cache_dir: &Path,
    ) -> Option<Cuda> {
        if setting == HardwareDecoding::Off || encoder != "h264_nvenc" {
            return None;
        }
        if !hwaccels.contains("cuda") || !filters.contains("scale_cuda") {
            tracing::info!(
                "h264_nvenc encodes on the graphics card, but this ffmpeg can't decode \
                 and scale there (it needs the cuda hwaccel and the scale_cuda filter)"
            );
            return None;
        }
        let tonemap = filters.contains("tonemap_cuda");
        let cache_dir = match std::env::var_os(CACHE_ENV) {
            Some(_) => None,
            None => {
                if let Err(err) = std::fs::create_dir_all(cache_dir) {
                    tracing::warn!(
                        "creating the CUDA cache {}: {err}; GPU code will be compiled on \
                         every start",
                        cache_dir.display()
                    );
                }
                Some(cache_dir.to_path_buf())
            }
        };
        tracing::info!(
            "decoding and scaling video on the graphics card{}",
            if tonemap {
                ", HDR conversion too"
            } else {
                "; HDR is converted on the processor (Jellyfin's ffmpeg can do it on the card)"
            }
        );
        Some(Cuda {
            cache_dir,
            tonemap,
            av1: AtomicBool::new(false),
            warmed_up: OnceLock::new(),
        })
    }

    /// Points ffmpeg at the compiler cache.
    pub fn configure(&self, command: &mut Command) {
        if let Some(dir) = &self.cache_dir {
            command.env(CACHE_ENV, dir);
        }
    }

    /// Whether the card is known to decode this video stream.
    pub fn decodes(&self, video: &StreamInfo) -> bool {
        decodable(
            video.codec.as_deref(),
            video.pix_fmt.as_deref(),
            self.av1.load(Ordering::Relaxed),
        )
    }

    /// When the warm-up finished, if it has.
    pub fn warmed_up_at(&self) -> Option<Instant> {
        self.warmed_up.get().copied()
    }

    /// Compiles the CUDA filters into the cache, then checks whether the card
    /// decodes AV1. `scratch` is a directory for the AV1 sample.
    pub async fn warm_up(&self, ffmpeg: &Path, encoders: &BTreeSet<String>, scratch: &Path) {
        let mut steps = vec![(
            "scale_cuda",
            "format=p010le,hwupload_cuda,scale_cuda=w=640:h=-2:format=yuv420p".to_string(),
        )];
        if self.tonemap {
            // tonemap_cuda needs frames marked as HDR.
            steps.push((
                "tonemap_cuda",
                format!(
                    "format=p010le,setparams=color_primaries=bt2020:color_trc=smpte2084:\
                     colorspace=bt2020nc:range=tv,hwupload_cuda,\
                     scale_cuda=w=640:h=-2:format=p010,{TONEMAP_FILTER}"
                ),
            ));
        }
        for (name, filter) in steps {
            let started = Instant::now();
            let args = [
                "-hide_banner",
                "-nostdin",
                "-loglevel",
                "error",
                "-init_hw_device",
                "cuda=c",
                "-filter_hw_device",
                "c",
                "-f",
                "lavfi",
                "-i",
                "color=black:size=1280x720:rate=24",
                "-frames:v",
                "5",
                "-vf",
                &filter,
                "-c:v",
                "h264_nvenc",
                "-f",
                "null",
                "-",
            ];
            match self.run(ffmpeg, &args, WARM_UP_TIMEOUT).await {
                Ok(()) => tracing::info!(
                    "{name} is ready on the graphics card ({:.1} s)",
                    started.elapsed().as_secs_f64()
                ),
                Err(err) => tracing::warn!("warming up {name} on the graphics card failed: {err}"),
            }
        }
        let _ = self.warmed_up.set(Instant::now());

        if let Some(encoder) = AV1_ENCODERS.iter().find(|e| encoders.contains(**e)) {
            let supported = self.check_av1(ffmpeg, encoder, scratch).await;
            self.av1.store(supported, Ordering::Relaxed);
            if supported {
                tracing::info!("the graphics card decodes AV1");
            } else {
                tracing::info!("AV1 is decoded on the processor (the graphics card can't)");
            }
        }
    }

    /// Encodes a few AV1 frames and decodes them on the card.
    async fn check_av1(&self, ffmpeg: &Path, encoder: &str, scratch: &Path) -> bool {
        let sample = scratch.join("watchip-av1-check.mkv");
        let sample_arg = ffmpeg_file_arg(&sample);
        let sample_arg = sample_arg.to_string_lossy();
        let encode = [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=black:size=320x240:rate=24",
            "-frames:v",
            "5",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
            &sample_arg,
        ];
        let decode = [
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-xerror",
            "-hwaccel",
            "cuda",
            "-hwaccel_output_format",
            "cuda",
            "-i",
            &sample_arg,
            "-vf",
            "scale_cuda=w=160:h=-2:format=yuv420p",
            "-c:v",
            "h264_nvenc",
            "-f",
            "null",
            "-",
        ];
        let supported = match self.run(ffmpeg, &encode, WARM_UP_TIMEOUT).await {
            Ok(()) => match self.run(ffmpeg, &decode, AV1_CHECK_TIMEOUT).await {
                Ok(()) => true,
                Err(err) => {
                    tracing::debug!("decoding AV1 on the graphics card: {err}");
                    false
                }
            },
            Err(err) => {
                tracing::debug!("making an AV1 sample with {encoder}: {err}");
                false
            }
        };
        let _ = tokio::fs::remove_file(&sample).await;
        supported
    }

    /// Runs ffmpeg to completion. On failure, returns the end of its output.
    async fn run(&self, ffmpeg: &Path, args: &[&str], timeout: Duration) -> Result<(), String> {
        let mut command = background_command(ffmpeg);
        command
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        self.configure(&mut command);
        let child = command.spawn().map_err(|err| err.to_string())?;
        // On a timeout the child is dropped, which kills it.
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Err(_) => Err(format!("no result after {} s", timeout.as_secs())),
            Ok(Err(err)) => Err(err.to_string()),
            Ok(Ok(output)) if output.status.success() => {
                // -xerror doesn't cover every decoding problem.
                let stderr = String::from_utf8_lossy(&output.stderr);
                match stderr.contains("lacking required capabilities") {
                    true => Err(stderr.trim().to_string()),
                    false => Ok(()),
                }
            }
            Ok(Ok(output)) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let tail: Vec<&str> = stderr.lines().rev().take(3).collect();
                Err(format!(
                    "{}: {}",
                    output.status,
                    tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
                ))
            }
        }
    }
}

/// Formats the card is known to decode into frames `scale_cuda` takes.
/// Others stay on the processor: with `-hwaccel_output_format cuda`, ffmpeg
/// doesn't fall back by itself, and fails (H.264 10-bit) or hangs (AV1 on a
/// card without AV1 support) instead. MPEG-2 and VP9 should work on most
/// cards but haven't been tried.
fn decodable(codec: Option<&str>, pix_fmt: Option<&str>, av1: bool) -> bool {
    let (Some(codec), Some(pix_fmt)) = (codec, pix_fmt) else {
        return false;
    };
    match codec {
        "h264" => pix_fmt == "yuv420p",
        "hevc" => matches!(pix_fmt, "yuv420p" | "yuv420p10le"),
        "vc1" => true,
        // NVDEC's AV1 support is 4:2:0 only.
        "av1" => av1 && matches!(pix_fmt, "yuv420p" | "yuv420p10le"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_known_formats() {
        let on_card = |codec: &str, pix_fmt: &str| decodable(Some(codec), Some(pix_fmt), false);
        assert!(on_card("h264", "yuv420p"));
        assert!(on_card("hevc", "yuv420p"));
        assert!(on_card("hevc", "yuv420p10le"));
        assert!(on_card("vc1", "yuv420p"));

        assert!(!on_card("h264", "yuv420p10le"), "H.264 10-bit fails");
        assert!(!on_card("h264", "yuv422p"));
        assert!(!on_card("hevc", "yuv422p10le"));
        assert!(!on_card("hevc", "yuv444p12le"));
        assert!(!on_card("av1", "yuv420p10le"), "AV1 can hang");
        assert!(!on_card("av1", "yuv444p"));
        assert!(!on_card("mpeg2video", "yuv420p"));
        assert!(!on_card("vp9", "yuv420p"));
        assert!(!on_card("mpeg4", "yuv420p"));
        assert!(!decodable(Some("h264"), None, false));
        assert!(!decodable(None, Some("yuv420p"), false));
    }

    #[test]
    fn decodes_av1_when_the_check_passed() {
        assert!(decodable(Some("av1"), Some("yuv420p10le"), true));
        assert!(decodable(Some("av1"), Some("yuv420p"), true));
        assert!(!decodable(Some("av1"), Some("yuv444p"), true));
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn needs_nvenc_hwaccel_and_scale_cuda() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cuda");
        let hwaccels = set(&["cuda", "vaapi"]);
        let filters = set(&["scale_cuda", "zscale", "tonemap"]);
        let detect = |setting: HardwareDecoding,
                      encoder: &str,
                      hwaccels: &BTreeSet<String>,
                      filters: &BTreeSet<String>| {
            Cuda::detect(setting, encoder, hwaccels, filters, &cache)
        };

        let cuda = detect(HardwareDecoding::Auto, "h264_nvenc", &hwaccels, &filters).unwrap();
        assert!(!cuda.tonemap);
        assert!(cuda.warmed_up_at().is_none());

        assert!(detect(HardwareDecoding::Off, "h264_nvenc", &hwaccels, &filters).is_none());
        assert!(detect(HardwareDecoding::Auto, "libx264", &hwaccels, &filters).is_none());
        assert!(detect(HardwareDecoding::Auto, "h264_qsv", &hwaccels, &filters).is_none());
        assert!(
            detect(
                HardwareDecoding::Auto,
                "h264_nvenc",
                &set(&["vaapi"]),
                &filters
            )
            .is_none()
        );
        assert!(
            detect(
                HardwareDecoding::Auto,
                "h264_nvenc",
                &hwaccels,
                &set(&["zscale"])
            )
            .is_none()
        );

        let jellyfin = set(&["scale_cuda", "tonemap_cuda"]);
        let cuda = detect(HardwareDecoding::Auto, "h264_nvenc", &hwaccels, &jellyfin).unwrap();
        assert!(cuda.tonemap);
    }
}
