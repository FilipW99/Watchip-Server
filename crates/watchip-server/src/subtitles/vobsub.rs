//! VobSub subtitle files: DVD subtitle pictures in an MPEG stream (`.sub`)
//! with a text index (`.idx`) that says when each picture shows.
//!
//! One index can hold several languages. ffmpeg reads the pair from the
//! index file and makes a subtitle stream for each language that has at
//! least one picture, numbered in the order they first appear; the
//! functions here list them the same way.

use std::path::{Path, PathBuf};

use crate::media::language;

/// Most streams ffmpeg reads from one index.
const MAX_STREAMS: usize = 32;

/// A subtitle stream of a VobSub index, as ffmpeg numbers them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStream {
    /// ISO 639-2/B, when the index names a known language.
    pub language: Option<String>,
    /// From an `alt:` line, which some tools write after the language.
    pub title: Option<String>,
}

/// The streams of an index file's text. `None` when ffmpeg would refuse the
/// file (a picture listed before any language).
pub fn streams(index: &str) -> Option<Vec<IndexStream>> {
    // (index number from the "id:" line, stream)
    let mut streams: Vec<(u32, IndexStream)> = Vec::new();
    let mut current: Option<(u32, Option<String>, Option<String>)> = None;
    for line in index.lines() {
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = line.strip_prefix("id:") {
            // "id: en, index: 0"; ffmpeg assumes "und", 0 when it can't
            // read the line.
            let (id, number) = rest
                .split_once(',')
                .and_then(|(id, rest)| {
                    let number = rest.trim().strip_prefix("index:")?.trim().parse().ok()?;
                    Some((id.trim(), number))
                })
                .unwrap_or(("und", 0));
            current = Some((number, language::normalize(id), None));
        } else if let Some(rest) = line.strip_prefix("alt:") {
            if let Some((_, _, title)) = &mut current {
                let rest = rest.trim();
                *title = (!rest.is_empty()).then(|| rest.to_string());
            }
        } else if line.starts_with("timestamp:") {
            let (number, language, title) = current.as_ref()?;
            if !streams.iter().any(|(n, _)| n == number) && streams.len() < MAX_STREAMS {
                streams.push((
                    *number,
                    IndexStream {
                        language: language.clone(),
                        title: title.clone(),
                    },
                ));
            }
        }
    }
    Some(streams.into_iter().map(|(_, stream)| stream).collect())
}

/// The `.sub` file that goes with an index file, whatever the case of its
/// extension.
pub fn data_file(index: &Path) -> Option<PathBuf> {
    let stem = index.file_stem()?;
    let dir = index.parent()?;
    for ext in ["sub", "SUB", "Sub"] {
        let mut name = stem.to_os_string();
        name.push(".");
        name.push(ext);
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Other mixes of case, on case-sensitive file systems.
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        let matches = path.file_stem() == Some(stem)
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sub"));
        (matches && path.is_file()).then_some(path)
    })
}

/// Whether a `.sub` file holds VobSub pictures (an MPEG program stream)
/// rather than MicroDVD text.
pub fn is_picture_stream(path: &Path) -> bool {
    use std::io::Read;
    let mut start = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut start))
        .is_ok_and(|()| start == [0x00, 0x00, 0x01, 0xBA])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_streams_like_ffmpeg() {
        let index = "# VobSub index file, v7 (do not modify this line!)\n\
                     size: 720x480\n\
                     palette: 000000, ffffff, 808080\n\
                     \n\
                     id: en, index: 0\n\
                     timestamp: 00:00:01:000, filepos: 000000000\n\
                     timestamp: 00:00:13:000, filepos: 000000800\n\
                     \n\
                     id: fr, index: 1\n\
                     \n\
                     id: sv, index: 2\r\n\
                     alt: Svenska (kommentar)\r\n\
                     timestamp: 00:00:07:000, filepos: 000001000\r\n\
                     id: --, index: 3\n\
                     timestamp: 00:00:09:000, filepos: 000001800\n";
        assert_eq!(
            streams(index).unwrap(),
            [
                IndexStream {
                    language: Some("eng".into()),
                    title: None
                },
                // No French: it has no pictures, so ffmpeg makes no stream.
                IndexStream {
                    language: Some("swe".into()),
                    title: Some("Svenska (kommentar)".into())
                },
                IndexStream {
                    language: None,
                    title: None
                },
            ]
        );
    }

    #[test]
    fn rejects_pictures_without_a_language() {
        assert_eq!(streams("timestamp: 00:00:01:000, filepos: 0\n"), None);
        assert_eq!(streams("size: 720x480\n").unwrap(), []);
        // An unreadable id line counts as an unknown language.
        assert_eq!(
            streams("id: en\ntimestamp: 00:00:01:000, filepos: 0\n").unwrap(),
            [IndexStream {
                language: None,
                title: None
            }]
        );
    }

    #[test]
    fn finds_the_picture_file() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("Movie.en.idx");
        std::fs::write(&index, "").unwrap();
        std::fs::write(dir.path().join("Movie.sub"), "").unwrap();
        assert_eq!(data_file(&index), None);
        let data = dir.path().join("Movie.en.SUB");
        std::fs::write(&data, [0x00, 0x00, 0x01, 0xBA, 0x44]).unwrap();
        // Spelled either way on case-insensitive file systems.
        let found = data_file(&index).unwrap();
        assert!(
            found
                .file_name()
                .unwrap()
                .eq_ignore_ascii_case("Movie.en.SUB"),
            "{found:?}"
        );
        assert!(is_picture_stream(&data));
        let text = dir.path().join("Other.sub");
        std::fs::write(&text, "{1}{25}Hello\n").unwrap();
        assert!(!is_picture_stream(&text));
    }
}
