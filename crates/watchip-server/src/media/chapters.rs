//! Chapters that mark an intro or end credits by name ("Opening",
//! "Credits", "ED" ...), which Blu-ray rips and anime releases often have.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;

use super::{background_command, ffmpeg_file_arg};

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// A chapter, in seconds from the start of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// What a chapter's name says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Intro,
    Credits,
}

/// Whole chapter names (in lower case, without numbers and punctuation)
/// that name an intro. "Introduction" isn't one: documentaries use it for
/// their opening minutes.
const INTRO_NAMES: &[&str] = &[
    "intro",
    "opening",
    "opening credits",
    "opening titles",
    "opening theme",
    "opening song",
    "op",
    "main title",
    "main titles",
    "title sequence",
    "titles",
    "theme song",
    "theme",
    "intro song",
    "vorspann",
    "generique",
    "generique de debut",
    "sigla",
    "sigla iniziale",
    "abertura",
    "apertura",
    "cabecera",
    "intro start",
];

/// Whole chapter names that name end credits.
const CREDITS_NAMES: &[&str] = &[
    "credits",
    "end credits",
    "ending credits",
    "closing credits",
    "end titles",
    "closing titles",
    "ending",
    "ending theme",
    "ending song",
    "ed",
    "outro",
    "abspann",
    "generique de fin",
    "sigla finale",
    "creditos",
    "creditos finales",
    "eftertexter",
    "rulletekster",
    "aftiteling",
    "credits start",
];

/// What a chapter named `title` is, if its name says.
pub fn part(title: &str) -> Option<Part> {
    let name = normalize(title);
    if INTRO_NAMES.contains(&name.as_str()) {
        Some(Part::Intro)
    } else if CREDITS_NAMES.contains(&name.as_str()) {
        Some(Part::Credits)
    } else {
        None
    }
}

/// Lower case, accents dropped, digits and punctuation (as in "OP1" or
/// "Ending - ") turned into spaces, spaces collapsed.
fn normalize(title: &str) -> String {
    let plain: String = title
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => {
                'a'
            }
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            c if c.is_alphabetic() => c.to_lowercase().next().unwrap_or(c),
            _ => ' ',
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A stretch of a video, as (start, end) in seconds.
pub type TimeSpan = (f64, f64);

/// The first chapter named as an intro and the last named as credits. A
/// part split over several chapters in a row ("Opening", "Opening") is
/// taken whole.
pub fn parts(chapters: &[Chapter]) -> (Option<TimeSpan>, Option<TimeSpan>) {
    let span = |kind: Part, from_end: bool| {
        let mut indexes: Vec<usize> = (0..chapters.len()).collect();
        if from_end {
            indexes.reverse();
        }
        let found = indexes
            .into_iter()
            .find(|&i| part(&chapters[i].title) == Some(kind))?;
        let (mut first, mut last) = (found, found);
        while first > 0 && part(&chapters[first - 1].title) == Some(kind) {
            first -= 1;
        }
        while last + 1 < chapters.len() && part(&chapters[last + 1].title) == Some(kind) {
            last += 1;
        }
        let (start, end) = (chapters[first].start, chapters[last].end);
        (end > start).then_some((start, end))
    };
    (span(Part::Intro, false), span(Part::Credits, true))
}

#[derive(Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    chapters: Vec<ProbeChapter>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: ProbeTags,
}

#[derive(Deserialize, Default)]
struct ProbeTags {
    title: Option<String>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    start_time: Option<String>,
}

/// Reads a file's chapters with ffprobe.
pub async fn read(ffprobe: &Path, file: &Path) -> anyhow::Result<Vec<Chapter>> {
    let mut command = background_command(ffprobe);
    command
        .args(["-v", "error", "-show_chapters"])
        .args(["-show_entries", "format=start_time"])
        .args(["-of", "json", "-i"])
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
    parse(&output.stdout)
}

/// Chapters from ffprobe's JSON, counted from the file's start time (as
/// positions in the player are).
pub fn parse(json: &[u8]) -> anyhow::Result<Vec<Chapter>> {
    let parsed: ProbeOutput = serde_json::from_slice(json).context("parsing ffprobe output")?;
    let seconds = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|t| t.is_finite())
    };
    let origin = parsed
        .format
        .as_ref()
        .and_then(|f| seconds(&f.start_time))
        .unwrap_or(0.0);
    Ok(parsed
        .chapters
        .iter()
        .filter_map(|c| {
            Some(Chapter {
                start: (seconds(&c.start_time)? - origin).max(0.0),
                end: (seconds(&c.end_time)? - origin).max(0.0),
                title: c.tags.title.clone().unwrap_or_default(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_intro_and_credits_names() {
        assert_eq!(part("Opening"), Some(Part::Intro));
        assert_eq!(part("OP1"), Some(Part::Intro));
        assert_eq!(part("  Opening Credits "), Some(Part::Intro));
        assert_eq!(part("Générique"), Some(Part::Intro));
        assert_eq!(part("ED"), Some(Part::Credits));
        assert_eq!(part("End Credits"), Some(Part::Credits));
        assert_eq!(part("Ending - "), Some(Part::Credits));
        assert_eq!(part("Créditos"), Some(Part::Credits));
        assert_eq!(part("Chapter 01"), None);
        assert_eq!(part("00:00:00.000"), None);
        assert_eq!(part("Introduction"), None);
        assert_eq!(part("The Opening Night"), None);
        assert_eq!(part("Preview"), None);
    }

    fn chapter(start: f64, end: f64, title: &str) -> Chapter {
        Chapter {
            start,
            end,
            title: title.into(),
        }
    }

    #[test]
    fn finds_the_parts_of_an_anime_episode() {
        let chapters = [
            chapter(0.0, 95.0, "Prologue"),
            chapter(95.0, 185.0, "Opening"),
            chapter(185.0, 700.0, "Part A"),
            chapter(700.0, 1290.0, "Part B"),
            chapter(1290.0, 1380.0, "Ending"),
            chapter(1380.0, 1410.0, "Preview"),
        ];
        assert_eq!(
            parts(&chapters),
            (Some((95.0, 185.0)), Some((1290.0, 1380.0)))
        );
        assert_eq!(parts(&chapters[2..4]), (None, None));
        // Credits in two chapters.
        let split = [
            chapter(0.0, 1000.0, "Chapter 1"),
            chapter(1000.0, 1100.0, "Credits"),
            chapter(1100.0, 1150.0, "Credits"),
        ];
        assert_eq!(parts(&split).1, Some((1000.0, 1150.0)));
    }

    #[test]
    fn counts_from_the_files_start() {
        let json = br#"{
            "chapters": [
                {"id": 1, "start_time": "11.400000", "end_time": "101.400000", "tags": {"title": "Intro"}},
                {"id": 2, "start_time": "101.400000", "end_time": "1501.400000"}
            ],
            "format": {"start_time": "1.400000"}
        }"#;
        let chapters = parse(json).unwrap();
        assert_eq!(chapters.len(), 2);
        assert!((chapters[0].start - 10.0).abs() < 1e-9);
        assert_eq!(chapters[0].title, "Intro");
        assert_eq!(chapters[1].title, "");
        assert!(parse(br#"{"format": {}}"#).unwrap().is_empty());
    }
}
