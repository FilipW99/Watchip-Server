//! Subtitles: finding a video's tracks, choosing one, and preparing it.
//!
//! Text subtitles are drawn by the client, so they never force a transcode:
//! ASS/SSA as they are, so their styling and positioning can be shown, and
//! the rest (SRT, WebVTT, MP4 timed text, ...) converted to WebVTT. Image
//! subtitles (Blu-ray PGS, DVD VobSub, DVB) can't become text, so they are
//! burned into the video while transcoding.

pub mod convert;
pub mod extract;
pub mod matroska;
pub mod online;
pub mod pgs;
pub mod sidecar;
pub mod sync;
pub mod text;
pub mod vobsub;

use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::media::language;
use crate::media::probe::StreamInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleFormat {
    /// Shown by the client, as WebVTT or ASS (see `convert::TextFormat`).
    Text,
    /// Burned into the video.
    Image,
}

/// How a subtitle codec (ffmpeg's name) can be shown, if at all.
pub fn format_of(codec: &str) -> Option<SubtitleFormat> {
    match codec {
        "subrip" | "srt" | "ass" | "ssa" | "webvtt" | "mov_text" | "text" | "microdvd" | "mpl2"
        | "pjs" | "realtext" | "sami" | "stl" | "subviewer" | "subviewer1" | "vplayer"
        | "jacosub" => Some(SubtitleFormat::Text),
        "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub" => {
            Some(SubtitleFormat::Image)
        }
        // Teletext and ARIB captions need ffmpeg libraries most builds lack.
        _ => None,
    }
}

/// A short, human name for a subtitle codec.
pub fn codec_label(codec: &str) -> &str {
    match codec {
        "subrip" | "srt" => "SRT",
        "ass" => "ASS",
        "ssa" => "SSA",
        "webvtt" => "WebVTT",
        "mov_text" => "MP4 text",
        "hdmv_pgs_subtitle" => "PGS",
        "dvd_subtitle" => "VobSub",
        "dvb_subtitle" => "DVB",
        "xsub" => "XSUB",
        other => other,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackSource {
    /// A stream of the video file, by ffprobe index.
    Embedded(i64),
    /// A separate subtitle file, and which of its subtitle streams (only
    /// VobSub files have more than one).
    External { path: PathBuf, stream: usize },
}

#[derive(Debug, Clone, Serialize)]
pub struct SubtitleTrack {
    /// Stable for a given file: the stream index for embedded tracks, a hash
    /// of the file name for external ones.
    pub id: String,
    pub codec: String,
    pub format: SubtitleFormat,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    pub external: bool,
    #[serde(skip)]
    pub source: TrackSource,
}

/// Subtitle tracks inside the video file that can be shown.
pub fn embedded_tracks(streams: &[StreamInfo]) -> Vec<SubtitleTrack> {
    streams
        .iter()
        .filter(|s| s.kind == "subtitle")
        .filter_map(|s| {
            let codec = s.codec.clone()?;
            let format = format_of(&codec)?;
            Some(SubtitleTrack {
                id: s.index.to_string(),
                codec,
                format,
                // Older probe results weren't normalised yet.
                language: s.language.as_deref().and_then(language::normalize),
                title: s.title.clone().filter(|t| !t.trim().is_empty()),
                default: s.default,
                forced: s.forced,
                hearing_impaired: s.hearing_impaired,
                external: false,
                source: TrackSource::Embedded(s.index),
            })
        })
        .collect()
}

fn external_track(file: sidecar::Sidecar) -> Option<SubtitleTrack> {
    let format = format_of(file.codec)?;
    let digest = match file.stream {
        0 => Sha256::digest(file.relative.as_bytes()),
        n => Sha256::digest(format!("{}#{n}", file.relative).as_bytes()),
    };
    Some(SubtitleTrack {
        id: format!("x{}", hex::encode(&digest[..6])),
        codec: file.codec.to_string(),
        format,
        language: file.language,
        title: file.title,
        default: file.default,
        forced: file.forced,
        hearing_impaired: file.hearing_impaired,
        external: true,
        source: TrackSource::External {
            path: file.path,
            stream: file.stream,
        },
    })
}

/// All subtitle tracks of a video: embedded ones first, then files next to
/// it and downloads Watchip keeps under `downloads_root`. Reads the file
/// system; call from a blocking task.
pub fn find_tracks(
    video: &Path,
    streams: &[StreamInfo],
    downloads_root: &Path,
) -> Vec<SubtitleTrack> {
    let mut tracks = embedded_tracks(streams);
    let downloads = online::fallback_dir(downloads_root, video);
    tracks.extend(
        sidecar::find(video, Some(&downloads))
            .into_iter()
            .filter_map(external_track),
    );
    tracks
}

/// Preference value for subtitles without a language tag.
pub const UNKNOWN_LANGUAGE: &str = "und";

/// Picks the subtitles to show when the user hasn't chosen for this video.
///
/// `preferred` is the user's subtitle language (`None` for off). Full
/// subtitles in that language are shown unless the audio is already in it;
/// otherwise only forced subtitles for the audio language are shown.
/// Text tracks win over image tracks (no transcode), regular ones over SDH.
pub fn auto_select<'a>(
    tracks: &'a [SubtitleTrack],
    preferred: Option<&str>,
    audio_language: Option<&str>,
) -> Option<&'a SubtitleTrack> {
    let best = |candidates: Vec<&'a SubtitleTrack>| {
        // max_by_key keeps the last of equals; reversing keeps the first.
        candidates.into_iter().rev().max_by_key(|t| {
            (
                t.format == SubtitleFormat::Text,
                !t.hearing_impaired,
                t.default,
            )
        })
    };

    if let Some(preferred) = preferred {
        let unknown = preferred == UNKNOWN_LANGUAGE;
        let audio_matches = !unknown && audio_language == Some(preferred);
        if !audio_matches {
            let wanted = |t: &&SubtitleTrack| match &t.language {
                Some(language) => !unknown && language == preferred,
                None => unknown,
            };
            let full = tracks.iter().filter(|t| !t.forced).filter(wanted).collect();
            if let Some(track) = best(full) {
                return Some(track);
            }
        }
    }

    let forced = tracks
        .iter()
        .filter(|t| t.forced)
        .filter(|t| t.language.is_none() || t.language.as_deref() == audio_language)
        .collect();
    best(forced)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, language: Option<&str>, format: SubtitleFormat) -> SubtitleTrack {
        SubtitleTrack {
            id: id.into(),
            codec: match format {
                SubtitleFormat::Text => "subrip".into(),
                SubtitleFormat::Image => "hdmv_pgs_subtitle".into(),
            },
            format,
            language: language.map(str::to_string),
            title: None,
            default: false,
            forced: false,
            hearing_impaired: false,
            external: false,
            source: TrackSource::Embedded(0),
        }
    }

    fn pick<'a>(
        tracks: &'a [SubtitleTrack],
        preferred: Option<&str>,
        audio: Option<&str>,
    ) -> Option<&'a str> {
        auto_select(tracks, preferred, audio).map(|t| t.id.as_str())
    }

    #[test]
    fn classifies_codecs() {
        assert_eq!(format_of("subrip"), Some(SubtitleFormat::Text));
        assert_eq!(format_of("mov_text"), Some(SubtitleFormat::Text));
        assert_eq!(format_of("hdmv_pgs_subtitle"), Some(SubtitleFormat::Image));
        assert_eq!(format_of("dvb_teletext"), None);
    }

    #[test]
    fn lists_embedded_tracks() {
        let streams: Vec<StreamInfo> = serde_json::from_str(
            r#"[
                {"index": 0, "kind": "video", "codec": "h264"},
                {"index": 2, "kind": "subtitle", "codec": "subrip", "language": "deu", "title": " "},
                {"index": 3, "kind": "subtitle", "codec": "hdmv_pgs_subtitle", "forced": true},
                {"index": 4, "kind": "subtitle", "codec": "dvb_teletext"}
            ]"#,
        )
        .unwrap();
        let tracks = embedded_tracks(&streams);
        assert_eq!(tracks.len(), 2, "teletext can't be shown");
        assert_eq!(tracks[0].id, "2");
        assert_eq!(tracks[0].language.as_deref(), Some("ger"));
        assert_eq!(tracks[0].title, None);
        assert_eq!(tracks[1].format, SubtitleFormat::Image);
        assert!(tracks[1].forced);
    }

    #[test]
    fn picks_the_preferred_language() {
        let tracks = vec![
            track("eng", Some("eng"), SubtitleFormat::Text),
            track("swe-pgs", Some("swe"), SubtitleFormat::Image),
            track("swe-srt", Some("swe"), SubtitleFormat::Text),
        ];
        assert_eq!(pick(&tracks, Some("swe"), Some("eng")), Some("swe-srt"));
        assert_eq!(pick(&tracks, Some("eng"), None), Some("eng"));
        assert_eq!(pick(&tracks, None, Some("eng")), None);
        assert_eq!(pick(&tracks, Some("fin"), Some("eng")), None);
        // No subtitles in the language you already hear.
        assert_eq!(pick(&tracks, Some("eng"), Some("eng")), None);
    }

    #[test]
    fn prefers_regular_over_sdh_and_default_flags() {
        let mut sdh = track("sdh", Some("eng"), SubtitleFormat::Text);
        sdh.hearing_impaired = true;
        let plain = track("plain", Some("eng"), SubtitleFormat::Text);
        let mut flagged = track("flagged", Some("eng"), SubtitleFormat::Text);
        flagged.default = true;
        let tracks = vec![sdh.clone(), plain.clone()];
        assert_eq!(pick(&tracks, Some("eng"), Some("swe")), Some("plain"));
        let tracks = vec![sdh, plain, flagged];
        assert_eq!(pick(&tracks, Some("eng"), Some("swe")), Some("flagged"));
    }

    #[test]
    fn shows_forced_subtitles_for_the_audio_language() {
        let mut forced_eng = track("forced-eng", Some("eng"), SubtitleFormat::Text);
        forced_eng.forced = true;
        let mut forced_swe = track("forced-swe", Some("swe"), SubtitleFormat::Text);
        forced_swe.forced = true;
        let full = track("eng", Some("eng"), SubtitleFormat::Text);
        let tracks = vec![full, forced_swe, forced_eng];
        assert_eq!(pick(&tracks, None, Some("eng")), Some("forced-eng"));
        assert_eq!(pick(&tracks, Some("eng"), Some("eng")), Some("forced-eng"));
        assert_eq!(pick(&tracks, None, Some("fin")), None);
    }

    #[test]
    fn unknown_language_preference_matches_untagged_files() {
        let tracks = vec![
            track("eng", Some("eng"), SubtitleFormat::Text),
            track("untagged", None, SubtitleFormat::Text),
        ];
        assert_eq!(
            pick(&tracks, Some(UNKNOWN_LANGUAGE), Some("eng")),
            Some("untagged")
        );
    }
}
