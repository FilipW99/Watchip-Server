//! Deciding between direct play and transcoding for a client.

use serde::{Deserialize, Serialize};

use crate::db::items::MediaFile;
use crate::media::probe::StreamInfo;
use crate::subtitles::{self, SubtitleFormat, SubtitleTrack};

/// What a client says it can play natively. Codec names use ffprobe's
/// spelling: h264, hevc, vp9, av1, aac, mp3, opus, flac, ac3, eac3, ...
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ClientCapabilities {
    #[serde(default)]
    pub containers: Vec<String>,
    #[serde(default)]
    pub video_codecs: Vec<String>,
    #[serde(default)]
    pub audio_codecs: Vec<String>,
    /// Plays 10-bit H.264 (rare outside desktop players).
    #[serde(default)]
    pub h264_10bit: bool,
    pub max_width: Option<i64>,
    pub max_height: Option<i64>,
}

impl ClientCapabilities {
    fn has(list: &[String], value: &str) -> bool {
        list.iter().any(|v| v.eq_ignore_ascii_case(value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayMethod {
    /// The client plays the original file over HTTP range requests.
    Direct,
    /// ffmpeg converts the file to H.264/AAC HLS on the fly.
    Hls,
}

#[derive(Debug, Clone, Serialize)]
pub struct Decision {
    pub method: PlayMethod,
    /// Why the file can't be played directly (empty for direct play).
    pub reasons: Vec<String>,
}

/// Picks direct play when the client supports the container and every
/// codec; otherwise HLS. `audio` is the stream the user wants to hear and
/// `subtitle` the subtitles to show; image subtitles need burning in.
pub fn decide(
    file: &MediaFile,
    caps: &ClientCapabilities,
    audio: Option<&StreamInfo>,
    default_audio: Option<&StreamInfo>,
    subtitle: Option<&SubtitleTrack>,
) -> Decision {
    let mut reasons = Vec::new();

    if let Some(subtitle) = subtitle
        && subtitle.format == SubtitleFormat::Image
    {
        reasons.push(format!(
            "{} subtitles are burned into the video",
            subtitles::codec_label(&subtitle.codec)
        ));
    }

    match file.container.as_deref() {
        Some(container) => {
            // Browsers play .mov files with mp4 codecs as mp4.
            let accepted = ClientCapabilities::has(&caps.containers, container)
                || (container == "mov" && ClientCapabilities::has(&caps.containers, "mp4"));
            if !accepted {
                reasons.push(format!("container {container} isn't supported"));
            }
        }
        None => reasons.push("the file's container is unknown".to_string()),
    }

    // Without probe data (no ffprobe) only the container can be checked, and
    // transcoding isn't possible anyway, so let the client try.
    if file.probed_at.is_none() {
        return Decision {
            method: if reasons.is_empty() {
                PlayMethod::Direct
            } else {
                PlayMethod::Hls
            },
            reasons,
        };
    }

    if let Some(codec) = file.video_codec.as_deref() {
        if !ClientCapabilities::has(&caps.video_codecs, codec) {
            reasons.push(format!("video codec {codec} isn't supported"));
        } else if codec == "h264" && is_high_bit_depth(file.pix_fmt.as_deref()) && !caps.h264_10bit
        {
            reasons.push("10-bit H.264 isn't supported".to_string());
        }
    }

    if let Some(audio) = audio {
        let codec = audio.codec.as_deref().unwrap_or("unknown");
        if !ClientCapabilities::has(&caps.audio_codecs, codec) {
            reasons.push(format!("audio codec {codec} isn't supported"));
        }
        // Browsers can't reliably switch audio tracks, so another track
        // than the default needs a transcode.
        if default_audio.is_some_and(|d| d.index != audio.index) {
            reasons.push("a non-default audio track was chosen".to_string());
        }
    }

    if let (Some(max), Some(width)) = (caps.max_width, file.width)
        && width > max
    {
        reasons.push(format!(
            "width {width} is above the client's limit of {max}"
        ));
    }
    if let (Some(max), Some(height)) = (caps.max_height, file.height)
        && height > max
    {
        reasons.push(format!(
            "height {height} is above the client's limit of {max}"
        ));
    }

    Decision {
        method: if reasons.is_empty() {
            PlayMethod::Direct
        } else {
            PlayMethod::Hls
        },
        reasons,
    }
}

fn is_high_bit_depth(pix_fmt: Option<&str>) -> bool {
    pix_fmt.is_some_and(|p| p.contains("10") || p.contains("12"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(container: &str, video: &str, pix_fmt: &str) -> MediaFile {
        MediaFile {
            id: 1,
            item_id: 1,
            library_id: 1,
            path: "/x".into(),
            size: 1,
            mtime: 0,
            container: Some(container.into()),
            duration_secs: Some(100.0),
            bitrate: None,
            video_codec: Some(video.into()),
            video_profile: None,
            pix_fmt: Some(pix_fmt.into()),
            width: Some(1920),
            height: Some(1080),
            audio_codec: Some("aac".into()),
            audio_channels: Some(2),
            streams: None,
            probe_error: None,
            probed_at: Some(1),
            added_at: 0,
        }
    }

    fn audio(index: i64, codec: &str) -> StreamInfo {
        StreamInfo {
            index,
            kind: "audio".into(),
            codec: Some(codec.into()),
            profile: None,
            language: None,
            title: None,
            default: false,
            forced: false,
            hearing_impaired: false,
            channels: Some(2),
            width: None,
            height: None,
            pix_fmt: None,
            color_transfer: None,
        }
    }

    fn browser() -> ClientCapabilities {
        ClientCapabilities {
            containers: vec!["mp4".into(), "webm".into()],
            video_codecs: vec!["h264".into(), "vp9".into()],
            audio_codecs: vec!["aac".into(), "mp3".into(), "opus".into()],
            ..Default::default()
        }
    }

    #[test]
    fn direct_plays_compatible_files() {
        let a = audio(1, "aac");
        let d = decide(
            &file("mp4", "h264", "yuv420p"),
            &browser(),
            Some(&a),
            Some(&a),
            None,
        );
        assert_eq!(d.method, PlayMethod::Direct, "{:?}", d.reasons);
        let d = decide(
            &file("mov", "h264", "yuv420p"),
            &browser(),
            Some(&a),
            Some(&a),
            None,
        );
        assert_eq!(d.method, PlayMethod::Direct);
    }

    #[test]
    fn transcodes_unsupported_files() {
        let aac = audio(1, "aac");
        let ac3 = audio(1, "ac3");
        assert_eq!(
            decide(
                &file("mkv", "h264", "yuv420p"),
                &browser(),
                Some(&aac),
                Some(&aac),
                None
            )
            .method,
            PlayMethod::Hls
        );
        assert_eq!(
            decide(
                &file("mp4", "hevc", "yuv420p"),
                &browser(),
                Some(&aac),
                Some(&aac),
                None
            )
            .method,
            PlayMethod::Hls
        );
        assert_eq!(
            decide(
                &file("mp4", "h264", "yuv420p"),
                &browser(),
                Some(&ac3),
                Some(&ac3),
                None
            )
            .method,
            PlayMethod::Hls
        );
        assert_eq!(
            decide(
                &file("mp4", "h264", "yuv420p10le"),
                &browser(),
                Some(&aac),
                Some(&aac),
                None
            )
            .method,
            PlayMethod::Hls
        );
    }

    #[test]
    fn transcodes_for_non_default_audio() {
        let first = audio(1, "aac");
        let second = audio(2, "aac");
        let d = decide(
            &file("mp4", "h264", "yuv420p"),
            &browser(),
            Some(&second),
            Some(&first),
            None,
        );
        assert_eq!(d.method, PlayMethod::Hls);
    }

    #[test]
    fn unprobed_files_are_judged_by_container() {
        let mut unprobed = file("mp4", "h264", "yuv420p");
        unprobed.probed_at = None;
        unprobed.video_codec = None;
        assert_eq!(
            decide(&unprobed, &browser(), None, None, None).method,
            PlayMethod::Direct
        );
        unprobed.container = Some("mkv".into());
        assert_eq!(
            decide(&unprobed, &browser(), None, None, None).method,
            PlayMethod::Hls
        );
    }

    #[test]
    fn burns_in_image_subtitles() {
        let a = audio(1, "aac");
        let track = |codec: &str, format| SubtitleTrack {
            id: "2".into(),
            codec: codec.into(),
            format,
            language: None,
            title: None,
            default: false,
            forced: false,
            hearing_impaired: false,
            external: false,
            source: subtitles::TrackSource::Embedded(2),
        };
        let mp4 = file("mp4", "h264", "yuv420p");
        let srt = track("subrip", SubtitleFormat::Text);
        let d = decide(&mp4, &browser(), Some(&a), Some(&a), Some(&srt));
        assert_eq!(
            d.method,
            PlayMethod::Direct,
            "text subtitles are drawn by the client"
        );
        let pgs = track("hdmv_pgs_subtitle", SubtitleFormat::Image);
        let d = decide(&mp4, &browser(), Some(&a), Some(&a), Some(&pgs));
        assert_eq!(d.method, PlayMethod::Hls);
        assert_eq!(d.reasons, ["PGS subtitles are burned into the video"]);
    }

    #[test]
    fn respects_resolution_limits() {
        let a = audio(1, "aac");
        let caps = ClientCapabilities {
            max_height: Some(720),
            ..browser()
        };
        let d = decide(
            &file("mp4", "h264", "yuv420p"),
            &caps,
            Some(&a),
            Some(&a),
            None,
        );
        assert_eq!(d.method, PlayMethod::Hls);
    }
}
