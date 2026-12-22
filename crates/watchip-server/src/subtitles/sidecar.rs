//! Finding subtitle files that belong to a video.
//!
//! The same layouts as Plex and Jellyfin, plus the `Subs` folders many
//! releases come with:
//!
//! ```text
//! Movie (2010).mkv
//! Movie (2010).srt                    no language given
//! Movie (2010).en.srt                 English
//! Movie (2010).sv.forced.srt          Swedish, forced
//! Movie (2010).English.SDH.srt        English, for the deaf and hard of hearing
//! Subs/Movie (2010).en.srt
//! Subs/Movie (2010)/2_English.srt     one folder per video (TV season packs)
//! Subs/English.srt                    only when the folder holds one video
//! English.srt                         only when the folder holds one video
//! Movie (2010).idx + Movie (2010).sub VobSub, one or more languages
//! ```

use std::path::{Path, PathBuf};

use super::vobsub;
use crate::library::parse;
use crate::media::language;

/// A subtitle file next to (or under) a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub path: PathBuf,
    /// Path relative to the video's folder, with `/` separators.
    pub relative: String,
    /// ffmpeg's name for the format, e.g. "subrip" or "hdmv_pgs_subtitle".
    pub codec: &'static str,
    /// Which subtitle stream of the file this is, as ffmpeg numbers them:
    /// a VobSub index can hold several languages. 0 for other files.
    pub stream: usize,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
}

/// Subtitle file extensions and ffmpeg's codec name for each. A VobSub
/// subtitle is an `.idx` index with its pictures in a `.sub` file of the
/// same name; that `.sub` is part of it, not MicroDVD text.
const EXTENSIONS: &[(&str, &str)] = &[
    ("srt", "subrip"),
    ("vtt", "webvtt"),
    ("ass", "ass"),
    ("ssa", "ssa"),
    ("smi", "sami"),
    ("sami", "sami"),
    ("sub", "microdvd"),
    ("sup", "hdmv_pgs_subtitle"),
    ("idx", "dvd_subtitle"),
];

/// Folders next to a video that hold its subtitles.
const SUBTITLE_DIRS: &[&str] = &["subs", "subtitles", "sub", "subtitle"];

/// Biggest subtitle file considered; anything larger isn't a subtitle.
pub const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;

struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

fn list(dir: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            if name.starts_with('.') {
                return None;
            }
            let path = entry.path();
            Some(Entry {
                is_dir: path.is_dir(),
                name,
                path,
            })
        })
        .collect()
}

/// The codec of a subtitle file, or `None` if the name isn't a subtitle.
fn codec_for(name: &str) -> Option<&'static str> {
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    EXTENSIONS
        .iter()
        .find(|(known, _)| *known == ext)
        .map(|(_, codec)| *codec)
}

fn stem_of(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Whether `name` (without extension) starts with the video's `stem`,
/// followed by the end or a separator. Returns the rest.
fn strip_stem<'a>(name: &'a str, stem: &str) -> Option<&'a str> {
    if name.len() < stem.len() || !name.is_char_boundary(stem.len()) {
        return None;
    }
    let (head, rest) = name.split_at(stem.len());
    if !head.eq_ignore_ascii_case(stem) {
        return None;
    }
    let separated = rest.is_empty() || rest.starts_with(['.', '_', '-', ' ', '[', '(']);
    separated.then_some(rest)
}

/// What a file name says about a subtitle.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tags {
    language: Option<String>,
    title: Option<String>,
    default: bool,
    forced: bool,
    hearing_impaired: bool,
}

fn words(text: &str) -> Vec<&str> {
    text.split(['.', '_', ' ', '[', ']', '(', ')', ',', '+'])
        .map(|word| word.trim_matches('-'))
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .collect()
}

/// Applies a flag word; returns false if the word isn't a flag.
fn apply_flag(tags: &mut Tags, word: &str) -> bool {
    match word.to_lowercase().as_str() {
        "forced" | "foreign" => tags.forced = true,
        "sdh" | "hi" | "cc" | "hoh" => tags.hearing_impaired = true,
        "default" => tags.default = true,
        _ => return false,
    }
    true
}

/// The language of a word such as "en", "English" or "pt-BR".
fn word_language(word: &str) -> Option<&'static str> {
    language::from_word(word).or_else(|| {
        let (primary, _) = word.split_once('-')?;
        language::from_word(primary)
    })
}

/// Reads tags from what follows the video's name: every word counts, and
/// unknown words become the title ("Movie.Commentary.en.srt").
fn tags_after_stem(rest: &str) -> Tags {
    let mut tags = Tags::default();
    let mut title = Vec::new();
    for word in words(rest) {
        if apply_flag(&mut tags, word) {
            continue;
        }
        if tags.language.is_none()
            && let Some(code) = word_language(word)
        {
            tags.language = Some(code.to_string());
            continue;
        }
        if !word.chars().all(|c| c.is_ascii_digit()) {
            title.push(word);
        }
    }
    if !title.is_empty() {
        tags.title = Some(title.join(" "));
    }
    tags
}

/// Reads tags from a file name that isn't based on the video's name
/// ("2_English.srt", "Movie.Name.2010.Swedish.forced.srt"): only flags and
/// a language at the very end count, as the rest is usually a release name.
fn tags_from_suffix(name: &str) -> Tags {
    let mut tags = Tags::default();
    for word in words(name).into_iter().rev() {
        if apply_flag(&mut tags, word) {
            continue;
        }
        tags.language = word_language(word).map(str::to_string);
        break;
    }
    tags
}

/// Finds the subtitle files for `video`, including downloads kept in
/// `downloads` (Watchip's own folder for this video, used when the media
/// folder is read-only). Reads the file system; call from a blocking task.
pub fn find(video: &Path, downloads: Option<&Path>) -> Vec<Sidecar> {
    let (Some(dir), Some(video_name)) = (video.parent(), video.file_name()) else {
        return Vec::new();
    };
    let Some(video_name) = video_name.to_str() else {
        return Vec::new();
    };
    let entries = list(dir);
    let video_stems: Vec<&str> = entries
        .iter()
        .filter(|e| !e.is_dir && parse::is_video_file(&e.path) && !parse::is_ignored_file(&e.path))
        .map(|e| stem_of(&e.name))
        .collect();
    let mut finder = Finder {
        stem: stem_of(video_name),
        only_video: video_stems.len() == 1,
        video_stems,
        found: Vec::new(),
    };

    finder.scan_folder(&entries, "");
    for folder in entries
        .iter()
        .filter(|e| e.is_dir && SUBTITLE_DIRS.contains(&e.name.to_lowercase().as_str()))
    {
        let files = list(&folder.path);
        finder.scan_folder(&files, &format!("{}/", folder.name));
        // Subs/<video name>/...: everything in it belongs to this video.
        for own in files
            .iter()
            .filter(|e| e.is_dir && e.name.eq_ignore_ascii_case(finder.stem))
        {
            let inner = list(&own.path);
            for entry in inner.iter().filter(|e| !e.is_dir) {
                let relative = format!("{}/{}/{}", folder.name, own.name, entry.name);
                finder.add(
                    entry,
                    relative,
                    tags_from_suffix(stem_of(&entry.name)),
                    &inner,
                );
            }
        }
    }

    if let Some(downloads) = downloads {
        let files = list(downloads);
        for entry in files.iter().filter(|e| !e.is_dir) {
            let tags = match strip_stem(stem_of(&entry.name), finder.stem) {
                Some(rest) => tags_after_stem(rest),
                None => tags_from_suffix(stem_of(&entry.name)),
            };
            let relative = format!("downloaded/{}", entry.name);
            finder.add(entry, relative, tags, &files);
        }
    }

    let mut found = finder.found;
    found.sort_by(|a, b| a.relative.cmp(&b.relative));
    found
}

struct Finder<'a> {
    /// The video's file name without extension.
    stem: &'a str,
    /// Names of all videos in the folder, without extensions.
    video_stems: Vec<&'a str>,
    only_video: bool,
    found: Vec<Sidecar>,
}

impl Finder<'_> {
    /// Subtitles named after a video belong to the video with the longest
    /// matching name ("Movie 2.srt" goes with "Movie 2.mkv", not "Movie.mkv").
    fn owner(&self, name: &str) -> Option<&str> {
        self.video_stems
            .iter()
            .filter(|v| strip_stem(name, v).is_some())
            .max_by_key(|v| v.len())
            .copied()
    }

    fn scan_folder(&mut self, files: &[Entry], prefix: &str) {
        for entry in files.iter().filter(|e| !e.is_dir) {
            if codec_for(&entry.name).is_none() {
                continue;
            }
            let entry_stem = stem_of(&entry.name);
            let relative = format!("{prefix}{}", entry.name);
            let tags = match self.owner(entry_stem) {
                Some(owner) if owner.eq_ignore_ascii_case(self.stem) => {
                    tags_after_stem(strip_stem(entry_stem, self.stem).unwrap_or_default())
                }
                None if self.only_video => tags_from_suffix(entry_stem),
                _ => continue,
            };
            self.add(entry, relative, tags, files);
        }
    }

    fn add(&mut self, entry: &Entry, relative: String, tags: Tags, siblings: &[Entry]) {
        let Some(codec) = codec_for(&entry.name) else {
            return;
        };
        let entry_stem = stem_of(&entry.name);
        let has_sibling = |ext: &str| {
            siblings.iter().any(|s| {
                !s.is_dir
                    && stem_of(&s.name) == entry_stem
                    && s.name
                        .rsplit_once('.')
                        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
            })
        };
        // The .sub of a VobSub pair is a picture stream, not text, and
        // useless without its index.
        if codec == "microdvd" && (has_sibling("idx") || vobsub::is_picture_stream(&entry.path)) {
            return;
        }
        if codec == "dvd_subtitle" && !has_sibling("sub") {
            return;
        }
        if !entry
            .path
            .metadata()
            .is_ok_and(|m| m.len() <= MAX_FILE_SIZE)
        {
            return;
        }
        let sidecar = |stream: usize, language: Option<String>, title: Option<String>| Sidecar {
            path: entry.path.clone(),
            relative: relative.clone(),
            codec,
            stream,
            language,
            title,
            default: tags.default,
            forced: tags.forced,
            hearing_impaired: tags.hearing_impaired,
        };
        if codec != "dvd_subtitle" {
            let found = sidecar(0, tags.language.clone(), tags.title.clone());
            self.found.push(found);
            return;
        }
        // A VobSub index names the language of each of its streams.
        let Some(streams) = std::fs::read(&entry.path)
            .ok()
            .and_then(|bytes| vobsub::streams(&String::from_utf8_lossy(&bytes)))
        else {
            return;
        };
        for (number, stream) in streams.into_iter().enumerate() {
            let language = stream.language.or_else(|| tags.language.clone());
            let title = stream.title.or_else(|| tags.title.clone());
            let found = sidecar(number, language, title);
            self.found.push(found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap();
    }

    fn summary(found: &[Sidecar]) -> Vec<String> {
        found
            .iter()
            .map(|s| {
                let mut flags = String::new();
                if s.forced {
                    flags.push_str(" forced");
                }
                if s.hearing_impaired {
                    flags.push_str(" sdh");
                }
                if s.default {
                    flags.push_str(" default");
                }
                format!(
                    "{} {} {}{}{}",
                    s.relative,
                    s.codec,
                    s.language.as_deref().unwrap_or("-"),
                    s.title
                        .as_deref()
                        .map(|t| format!(" '{t}'"))
                        .unwrap_or_default(),
                    flags
                )
            })
            .collect()
    }

    #[test]
    fn finds_files_named_after_the_video() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let video = root.join("Movie (2010).mkv");
        touch(&video);
        touch(&root.join("Movie (2010) 2.mkv"));
        for name in [
            "Movie (2010).srt",
            "Movie (2010).en.srt",
            "Movie (2010).sv.forced.srt",
            "movie (2010).English.SDH.default.ass",
            "Movie (2010).Commentary.en.srt",
            "Movie (2010).pt-BR.vtt",
            "Movie (2010) 2.en.srt",
            "Movie (2010)s.srt",
            "Other.srt",
            "Movie (2010).nfo",
            "Movie (2010).de.sup",
            "Movie (2010).idx",
            "Movie (2010).sub",
            "Subs/Movie (2010).fi.srt",
        ] {
            touch(&root.join(name));
        }
        assert_eq!(
            summary(&find(&video, None)),
            [
                "Movie (2010).Commentary.en.srt subrip eng 'Commentary'",
                "Movie (2010).de.sup hdmv_pgs_subtitle ger",
                "Movie (2010).en.srt subrip eng",
                "Movie (2010).pt-BR.vtt webvtt por",
                "Movie (2010).srt subrip -",
                "Movie (2010).sv.forced.srt subrip swe forced",
                "Subs/Movie (2010).fi.srt subrip fin",
                "movie (2010).English.SDH.default.ass ass eng sdh default",
            ]
        );
    }

    #[test]
    fn single_video_folders_take_any_subtitle() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let video = root.join("Blade.Runner.1982.1080p.BluRay.x264-GRP.mkv");
        touch(&video);
        touch(&root.join("Blade.Runner.1982-trailer.mkv"));
        for name in [
            "English.srt",
            "Blade.Runner.1982.Swedish.forced.srt",
            "Subs/2_English.srt",
            "Subs/3_Svenska.SDH.srt",
            "Subs/notes.txt",
        ] {
            touch(&root.join(name));
        }
        assert_eq!(
            summary(&find(&video, None)),
            [
                "Blade.Runner.1982.Swedish.forced.srt subrip swe forced",
                "English.srt subrip eng",
                "Subs/2_English.srt subrip eng",
                "Subs/3_Svenska.SDH.srt subrip swe sdh",
            ]
        );
    }

    #[test]
    fn season_folders_need_matching_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let e1 = root.join("Show.S01E01.720p.mkv");
        let e2 = root.join("Show.S01E02.720p.mkv");
        touch(&e1);
        touch(&e2);
        for name in [
            "English.srt",
            "Show.S01E02.720p.srt",
            "Subs/Show.S01E01.720p/2_English.srt",
            "Subs/Show.S01E01.720p/3_Dutch.srt",
            "Subs/Show.S01E02.720p/2_English.srt",
        ] {
            touch(&root.join(name));
        }
        assert_eq!(
            summary(&find(&e1, None)),
            [
                "Subs/Show.S01E01.720p/2_English.srt subrip eng",
                "Subs/Show.S01E01.720p/3_Dutch.srt subrip dut",
            ]
        );
        assert_eq!(
            summary(&find(&e2, None)),
            [
                "Show.S01E02.720p.srt subrip -",
                "Subs/Show.S01E02.720p/2_English.srt subrip eng",
            ]
        );
    }

    #[test]
    fn includes_downloads_kept_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("media/Movie (2010).mkv");
        touch(&video);
        let downloads = dir.path().join("data/abc");
        touch(&downloads.join("Movie (2010).sv.srt"));
        touch(&downloads.join("Movie (2010).en.sdh.srt"));
        assert_eq!(
            summary(&find(&video, Some(&downloads))),
            [
                "downloaded/Movie (2010).en.sdh.srt subrip eng sdh",
                "downloaded/Movie (2010).sv.srt subrip swe",
            ]
        );
        assert!(find(&video, Some(&dir.path().join("missing"))).is_empty());
    }

    #[test]
    fn lists_each_language_of_a_vobsub_index() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let video = root.join("Movie (2010).mkv");
        touch(&video);
        let index = "# VobSub index file, v7 (do not modify this line!)\n\
                     id: en, index: 0\n\
                     timestamp: 00:00:01:000, filepos: 000000000\n\
                     id: fr, index: 1\n\
                     id: --, index: 2\n\
                     timestamp: 00:00:02:000, filepos: 000000800\n";
        std::fs::write(root.join("Movie (2010).idx"), index).unwrap();
        std::fs::write(root.join("Movie (2010).sub"), [0, 0, 1, 0xBA]).unwrap();
        std::fs::write(root.join("Movie (2010).forced.idx"), index).unwrap();
        // Without its pictures an index is no use.
        std::fs::write(root.join("Movie (2010).sv.idx"), index).unwrap();
        // Nor are pictures without an index, even though they're a .sub.
        std::fs::write(root.join("Movie (2010).de.sub"), [0, 0, 1, 0xBA]).unwrap();
        std::fs::write(root.join("Movie (2010).forced.sub"), [0, 0, 1, 0xBA]).unwrap();
        let found = find(&video, None);
        assert_eq!(
            summary(&found),
            [
                "Movie (2010).forced.idx dvd_subtitle eng forced",
                "Movie (2010).forced.idx dvd_subtitle - forced",
                "Movie (2010).idx dvd_subtitle eng",
                "Movie (2010).idx dvd_subtitle -",
            ]
        );
        assert_eq!(
            found.iter().map(|s| s.stream).collect::<Vec<_>>(),
            [0, 1, 0, 1]
        );
    }

    #[test]
    fn reads_tags() {
        assert_eq!(
            tags_after_stem(".hi"),
            Tags {
                hearing_impaired: true,
                ..Default::default()
            },
            "'hi' means hearing impaired, not Hindi"
        );
        assert_eq!(
            tags_from_suffix("The.It.Crowd.S01E01").language,
            None,
            "only the last word can be a language"
        );
        assert_eq!(tags_from_suffix("4_Norsk").language.as_deref(), Some("nor"));
    }
}
