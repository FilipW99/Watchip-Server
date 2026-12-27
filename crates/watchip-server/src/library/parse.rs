//! Guessing titles, years and episode numbers from file and folder names.
//!
//! Recommended naming (the same conventions Plex and Jellyfin use):
//!
//! ```text
//! Movies/Blade Runner (1982)/Blade Runner (1982).mkv
//! Shows/Severance (2022)/Season 01/Severance - S01E01 - Good News About Hell.mkv
//! ```
//!
//! A TMDB id can be pinned in a folder or file name with `{tmdb-12345}` or
//! `[tmdbid-12345]`.

use std::path::{Component, Path};
use std::sync::LazyLock;

use regex::Regex;

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "wmv", "ts", "m2ts", "mts", "webm", "mpg", "mpeg", "flv",
    "ogv", "3gp", "divx",
];

/// Folder names that hold extras rather than main content.
const IGNORED_DIRS: &[&str] = &[
    "extras",
    "featurettes",
    "behind the scenes",
    "deleted scenes",
    "interviews",
    "scenes",
    "shorts",
    "trailers",
    "sample",
    "samples",
    "other",
    "@eadir",
    "#recycle",
    "$recycle.bin",
    "lost+found",
    "system volume information",
];

/// File name suffixes that mark extras, e.g. `Movie (2010)-trailer.mkv`.
const IGNORED_SUFFIXES: &[&str] = &[
    "-trailer",
    "-sample",
    "-featurette",
    "-behindthescenes",
    "-deleted",
    "-interview",
    "-scene",
    "-short",
    "-other",
    ".sample",
];

/// Release tags that end the title part of a scene-style name.
const JUNK_TOKENS: &[&str] = &[
    "2160p",
    "1080p",
    "1080i",
    "720p",
    "576p",
    "480p",
    "4k",
    "uhd",
    "bluray",
    "blu-ray",
    "bdrip",
    "brrip",
    "bdremux",
    "remux",
    "webrip",
    "web-dl",
    "webdl",
    "web",
    "hdtv",
    "hdrip",
    "dvdrip",
    "dvd",
    "dvdscr",
    "x264",
    "x265",
    "h264",
    "h265",
    "h.264",
    "h.265",
    "hevc",
    "avc",
    "xvid",
    "divx",
    "hdr",
    "hdr10",
    "hdr10+",
    "dv",
    "dovi",
    "sdr",
    "10bit",
    "8bit",
    "proper",
    "repack",
    "extended",
    "unrated",
    "uncut",
    "remastered",
    "imax",
    "dts",
    "dts-hd",
    "ac3",
    "eac3",
    "aac",
    "atmos",
    "truehd",
    "ddp5",
    "dd5",
    "multi",
    "subbed",
    "dubbed",
];

static TMDB_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[\[{(]\s*tmdb(?:id)?\s*[-=:]\s*(\d+)\s*[\]})]").unwrap());
static OTHER_ID_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\[{(]\s*(?:imdb|tvdb)(?:id)?\s*[-=:]\s*\w+\s*[\]})]").unwrap()
});
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s(\[._-])((?:19|20)\d{2})(?:$|[\s)\]._-])").unwrap());
static BRACKETED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]").unwrap());
static SXXEYY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])s(\d{1,3})[\s._-]*e(\d{1,4})(?:[\s._]*(?:-[\s._]*e?|e)(\d{1,3}))?(?:$|[^0-9])")
        .unwrap()
});
static NXNN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^0-9a-z])(\d{1,2})x(\d{2,3})(?:$|[^0-9])").unwrap());
static EPISODE_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s._-])(?:e|ep|episode)[\s._-]?(\d{1,4})(?:$|[^0-9])").unwrap()
});
/// `showS05E01`: no separator before the season. Only trusted when a season
/// folder agrees, since words like "videos01e02" would match too.
static SXXEYY_JOINED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)s(\d{1,2})e(\d{1,3})(?:$|[^0-9a-z])").unwrap());
/// `Show S02 01`: no `E` before the episode. Only trusted when a season
/// folder agrees; "Show S02 1080p" and "Show S01 2019" don't match.
static SXX_NN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])s(\d{1,2})[\s._-]+(\d{1,3})(?:$|[^0-9a-z])").unwrap()
});
static SEASON_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:season|series|saison|staffel|temporada|s)[\s._-]*(\d{1,3})$").unwrap()
});
static MULTISPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

pub fn is_video_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| VIDEO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Folders the scanner should not descend into.
pub fn is_ignored_dir(name: &str) -> bool {
    name.starts_with('.') || IGNORED_DIRS.contains(&name.to_lowercase().as_str())
}

/// Files that are extras, samples or hidden.
pub fn is_ignored_file(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return true;
    };
    let lower = stem.to_lowercase();
    stem.starts_with('.')
        || lower == "sample"
        || IGNORED_SUFFIXES
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

/// The result of cleaning up a file or folder name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameInfo {
    pub title: String,
    pub year: Option<i64>,
    pub tmdb_id: Option<i64>,
}

/// Turns a scene-style or Plex-style name into a title, year and TMDB id.
pub fn clean_name(raw: &str) -> NameInfo {
    let tmdb_id = TMDB_TAG
        .captures(raw)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse().ok());
    let mut name = TMDB_TAG.replace_all(raw, " ").into_owned();
    name = OTHER_ID_TAG.replace_all(&name, " ").into_owned();

    // Scene names use dots or underscores instead of spaces.
    if !name.contains(' ') && name.matches('.').count() >= 2 {
        name = name.replace('.', " ");
    }
    name = name.replace('_', " ");

    // The year is the last plausible year that isn't the start of the name,
    // so "2001 A Space Odyssey (1968)" keeps its title.
    let year_match = YEAR
        .captures_iter(&name)
        .filter_map(|c| c.get(1))
        .filter(|m| m.start() > 0)
        .last();
    let (mut title, year) = match year_match {
        Some(m) => (
            name[..m.start()].to_string(),
            m.as_str().parse::<i64>().ok(),
        ),
        None => (name.clone(), None),
    };

    title = BRACKETED.replace_all(&title, " ").into_owned();
    // Release tags come after the year, so only names without one need them
    // cut off.
    if year.is_none() {
        title = cut_at_junk(&title);
    }
    title = MULTISPACE.replace_all(&title, " ").into_owned();
    let title = title
        .trim_matches(|c: char| c.is_whitespace() || "-([{.,:".contains(c))
        .to_string();

    NameInfo {
        title,
        year,
        tmdb_id,
    }
}

/// Drops everything from the first release tag on, but never the first word
/// (so a title like "Remux" or "DVD Club" survives).
fn cut_at_junk(title: &str) -> String {
    let mut kept = Vec::new();
    for word in title.split_whitespace() {
        let token = word
            .trim_matches(|c: char| "()[]{}".contains(c))
            .to_lowercase();
        if !kept.is_empty() && JUNK_TOKENS.contains(&token.as_str()) {
            break;
        }
        kept.push(word);
    }
    kept.join(" ")
}

/// Normalises a title into a key for matching the same thing across scans.
pub fn normalize_key(text: &str) -> String {
    let mut key = String::with_capacity(text.len());
    let mut last_space = true;
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            key.push(c);
            last_space = false;
        } else if !last_space {
            key.push(' ');
            last_space = true;
        }
    }
    key.trim_end().to_string()
}

fn relative_dirs<'a>(path: &'a Path, root: &Path) -> Vec<&'a str> {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<&str> = relative
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    parts.pop(); // the file itself
    parts
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieGuess {
    pub title: String,
    pub year: Option<i64>,
    pub tmdb_id: Option<i64>,
}

impl MovieGuess {
    pub fn match_key(&self) -> String {
        match self.tmdb_id {
            Some(id) => format!("movie:tmdb:{id}"),
            None => format!(
                "movie:{}|{}",
                normalize_key(&self.title),
                self.year.map(|y| y.to_string()).unwrap_or_default()
            ),
        }
    }
}

/// Guesses a movie's title from its file name, or its folder's name when the
/// folder is better named.
pub fn guess_movie(path: &Path, root: &Path) -> MovieGuess {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let from_file = clean_name(stem);
    let dirs = relative_dirs(path, root);
    let from_dir = dirs.last().map(|dir| clean_name(dir));

    let chosen = match &from_dir {
        Some(dir)
            if !dir.title.is_empty()
                && (dir.year.is_some() || dir.tmdb_id.is_some() || from_file.title.is_empty()) =>
        {
            dir.clone()
        }
        _ if from_file.title.is_empty() => NameInfo {
            title: stem.to_string(),
            ..Default::default()
        },
        _ => from_file.clone(),
    };
    MovieGuess {
        title: chosen.title,
        year: chosen.year.or(from_file.year),
        tmdb_id: chosen
            .tmdb_id
            .or(from_file.tmdb_id)
            .or(from_dir.and_then(|d| d.tmdb_id)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeGuess {
    pub show_title: String,
    pub show_year: Option<i64>,
    pub show_tmdb_id: Option<i64>,
    /// Identifies the show within a library: its folder, or its title when
    /// episodes sit directly in the library root.
    pub show_key: String,
    pub season: i64,
    pub episode: i64,
    pub episode_end: Option<i64>,
    pub title: Option<String>,
}

/// Guesses show, season and episode from a path such as
/// `Show (2020)/Season 01/Show - S01E02 - Title.mkv`.
pub fn guess_episode(path: &Path, root: &Path) -> Option<EpisodeGuess> {
    let stem = path.file_stem().and_then(|s| s.to_str())?;
    let dirs = relative_dirs(path, root);

    let season_from_dir = dirs
        .iter()
        .rev()
        .find_map(|dir| season_number_from_dir(dir));

    let (season, episode, episode_end, rest, before) = if let Some(c) = SXXEYY.captures(stem) {
        let whole = c.get(0)?;
        let season: i64 = c.get(1)?.as_str().parse().ok()?;
        let episode: i64 = c.get(2)?.as_str().parse().ok()?;
        let end = c
            .get(3)
            .and_then(|m| m.as_str().parse::<i64>().ok())
            .filter(|end| *end > episode && *end <= episode + 20);
        (
            season,
            episode,
            end,
            &stem[whole.end()..],
            &stem[..whole.start()],
        )
    } else if let Some(c) = NXNN.captures(stem) {
        let whole = c.get(0)?;
        let season: i64 = c.get(1)?.as_str().parse().ok()?;
        let episode: i64 = c.get(2)?.as_str().parse().ok()?;
        (
            season,
            episode,
            None,
            &stem[whole.end()..],
            &stem[..whole.start()],
        )
    } else if let Some(c) = EPISODE_ONLY.captures(stem) {
        let whole = c.get(0)?;
        let episode: i64 = c.get(1)?.as_str().parse().ok()?;
        (
            season_from_dir.unwrap_or(1),
            episode,
            None,
            &stem[whole.end()..],
            &stem[..whole.start()],
        )
    } else {
        let loose = loose_episode(stem)?;
        if season_from_dir != Some(loose.season) {
            return None;
        }
        (
            loose.season,
            loose.episode,
            None,
            &stem[loose.end..],
            &stem[..loose.start],
        )
    };

    // The show is the top folder under the library root, unless the files
    // sit directly in the root.
    let show_dir = dirs
        .first()
        .filter(|dir| season_number_from_dir(dir).is_none());
    let show = match show_dir {
        Some(dir) => clean_name(dir),
        None => clean_name(before),
    };
    if show.title.is_empty() {
        return None;
    }
    let show_key = match show_dir {
        Some(dir) => format!("show:dir:{}", normalize_key(dir)),
        None => format!("show:{}", normalize_key(&show.title)),
    };

    let title = clean_episode_title(rest);
    Some(EpisodeGuess {
        show_title: show.title,
        show_year: show.year,
        show_tmdb_id: show.tmdb_id,
        show_key,
        season,
        episode,
        episode_end,
        title,
    })
}

/// A season and episode found by the patterns that need a season folder to
/// agree, and where in the name they were.
struct LooseEpisode {
    season: i64,
    episode: i64,
    start: usize,
    end: usize,
}

/// Tried only when the usual patterns find nothing, so no name that worked
/// before is read differently.
fn loose_episode(stem: &str) -> Option<LooseEpisode> {
    let c = SXXEYY_JOINED
        .captures(stem)
        .or_else(|| SXX_NN.captures(stem))?;
    let whole = c.get(0)?;
    Some(LooseEpisode {
        season: c.get(1)?.as_str().parse().ok()?,
        episode: c.get(2)?.as_str().parse().ok()?,
        start: whole.start(),
        end: whole.end(),
    })
}

/// Why `guess_episode` found no episode in a file, in words for the admin.
pub fn episode_skip_reason(path: &Path, root: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let dirs = relative_dirs(path, root);
    let season_from_dir = dirs
        .iter()
        .rev()
        .find_map(|dir| season_number_from_dir(dir));
    let numbered = SXXEYY.is_match(stem) || NXNN.is_match(stem) || EPISODE_ONLY.is_match(stem);
    let loose = loose_episode(stem);
    if !numbered
        && let Some(loose) = &loose
        && season_from_dir != Some(loose.season)
    {
        let looks_like = format!(
            "The name looks like season {} episode {}",
            loose.season, loose.episode
        );
        return match season_from_dir {
            Some(season) => {
                format!("{looks_like}, but the file is in the folder for season {season}")
            }
            None => format!(
                "{looks_like}; move it into a \"Season {}\" folder or rename it to S{:02}E{:02}",
                loose.season, loose.season, loose.episode
            ),
        };
    }
    if numbered || loose.is_some() {
        return "No show name: put the file in a folder named after the show".into();
    }
    "No season and episode number in the name, such as S01E02".into()
}

fn season_number_from_dir(name: &str) -> Option<i64> {
    if name.eq_ignore_ascii_case("specials") {
        return Some(0);
    }
    SEASON_DIR
        .captures(name.trim())
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse().ok())
}

/// Like `cut_at_junk`, but an episode title made only of release tags is
/// dropped entirely ("S01E02.720p.WEB-DL").
fn cut_episode_junk(text: &str) -> String {
    let mut kept = Vec::new();
    for word in text.split_whitespace() {
        let token = word
            .trim_matches(|c: char| "()[]{}".contains(c))
            .to_lowercase();
        if JUNK_TOKENS.contains(&token.as_str()) {
            break;
        }
        kept.push(word);
    }
    kept.join(" ")
}

fn clean_episode_title(rest: &str) -> Option<String> {
    let mut text = rest.to_string();
    if !text.contains(' ') && text.contains('.') {
        text = text.replace('.', " ");
    }
    text = text.replace('_', " ");
    text = BRACKETED.replace_all(&text, " ").into_owned();
    let text = cut_episode_junk(&text);
    let text = text
        .trim_matches(|c: char| c.is_whitespace() || "-.,:".contains(c))
        .to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(raw: &str) -> (String, Option<i64>) {
        let info = clean_name(raw);
        (info.title, info.year)
    }

    #[test]
    fn cleans_plex_style_names() {
        assert_eq!(
            name("Blade Runner (1982)"),
            ("Blade Runner".into(), Some(1982))
        );
        assert_eq!(name("Alien [1979]"), ("Alien".into(), Some(1979)));
        assert_eq!(name("Mr. Robot (2015)"), ("Mr. Robot".into(), Some(2015)));
    }

    #[test]
    fn cleans_scene_names() {
        assert_eq!(
            name("The.Matrix.1999.1080p.BluRay.x264-GROUP"),
            ("The Matrix".into(), Some(1999))
        );
        assert_eq!(
            name("Inception_2010_720p"),
            ("Inception".into(), Some(2010))
        );
        assert_eq!(name("Heat 1080p BluRay"), ("Heat".into(), None));
    }

    #[test]
    fn keeps_titles_that_look_like_release_tags() {
        assert_eq!(name("Hevc Clip (2021)"), ("Hevc Clip".into(), Some(2021)));
        assert_eq!(name("Remux"), ("Remux".into(), None));
        assert_eq!(name("Proper Job 1080p"), ("Proper Job".into(), None));
    }

    #[test]
    fn keeps_numeric_titles() {
        assert_eq!(name("1917 (2019)"), ("1917".into(), Some(2019)));
        assert_eq!(name("1917"), ("1917".into(), None));
        assert_eq!(
            name("2001 A Space Odyssey (1968)"),
            ("2001 A Space Odyssey".into(), Some(1968))
        );
        assert_eq!(
            name("Blade Runner 2049 (2017)"),
            ("Blade Runner 2049".into(), Some(2017))
        );
    }

    #[test]
    fn extracts_tmdb_ids() {
        let info = clean_name("Dune (2021) {tmdb-438631}");
        assert_eq!(info.title, "Dune");
        assert_eq!(info.year, Some(2021));
        assert_eq!(info.tmdb_id, Some(438631));
        assert_eq!(clean_name("Dune [tmdbid=438631]").tmdb_id, Some(438631));
        assert_eq!(clean_name("Dune (2021) [imdbid-tt1160419]").title, "Dune");
    }

    #[test]
    fn movie_prefers_well_named_folder() {
        let root = Path::new("/media/movies");
        let guess = guess_movie(
            Path::new("/media/movies/Heat (1995)/heat.1080p.bluray.mkv"),
            root,
        );
        assert_eq!(guess.title, "Heat");
        assert_eq!(guess.year, Some(1995));

        let guess = guess_movie(Path::new("/media/movies/Arrival (2016).mp4"), root);
        assert_eq!((guess.title.as_str(), guess.year), ("Arrival", Some(2016)));

        let guess = guess_movie(
            Path::new("/media/movies/misc/The.Thing.1982.720p.mkv"),
            root,
        );
        assert_eq!(
            (guess.title.as_str(), guess.year),
            ("The Thing", Some(1982))
        );
    }

    #[test]
    fn movie_match_keys_group_versions() {
        let root = Path::new("/m");
        let a = guess_movie(Path::new("/m/Heat (1995)/Heat (1995) - 1080p.mkv"), root);
        let b = guess_movie(Path::new("/m/Heat (1995)/Heat (1995) - 4K.mkv"), root);
        assert_eq!(a.match_key(), b.match_key());
    }

    #[test]
    fn parses_standard_episode_paths() {
        let root = Path::new("/tv");
        let guess = guess_episode(
            Path::new("/tv/Severance (2022)/Season 01/Severance - S01E02 - Half Loop.mkv"),
            root,
        )
        .unwrap();
        assert_eq!(guess.show_title, "Severance");
        assert_eq!(guess.show_year, Some(2022));
        assert_eq!((guess.season, guess.episode), (1, 2));
        assert_eq!(guess.title.as_deref(), Some("Half Loop"));
        assert_eq!(guess.show_key, "show:dir:severance 2022");
    }

    #[test]
    fn parses_scene_episode_names() {
        let root = Path::new("/tv");
        let guess =
            guess_episode(Path::new("/tv/The.Office.US.S03E10.720p.WEB-DL.mkv"), root).unwrap();
        assert_eq!(guess.show_title, "The Office US");
        assert_eq!((guess.season, guess.episode), (3, 10));
        assert_eq!(guess.title, None);

        let guess =
            guess_episode(Path::new("/tv/Lost/Lost - 2x05 - ...And Found.avi"), root).unwrap();
        assert_eq!((guess.season, guess.episode), (2, 5));
        assert_eq!(guess.title.as_deref(), Some("And Found"));
    }

    #[test]
    fn parses_multi_episode_files() {
        let root = Path::new("/tv");
        let guess =
            guess_episode(Path::new("/tv/Show/Season 1/Show S01E01-E02.mkv"), root).unwrap();
        assert_eq!((guess.episode, guess.episode_end), (1, Some(2)));
    }

    #[test]
    fn uses_season_folder_for_bare_episode_numbers() {
        let root = Path::new("/tv");
        let guess =
            guess_episode(Path::new("/tv/Planet Earth/Season 2/Episode 04.mkv"), root).unwrap();
        assert_eq!(guess.show_title, "Planet Earth");
        assert_eq!((guess.season, guess.episode), (2, 4));

        let guess = guess_episode(
            Path::new("/tv/Doctor Who/Specials/Doctor Who S00E03.mkv"),
            root,
        )
        .unwrap();
        assert_eq!(guess.season, 0);
    }

    #[test]
    fn parses_names_without_a_separator_or_an_e() {
        let root = Path::new("/tv");
        let guess = guess_episode(
            Path::new("/tv/Some Show/Season 5/grp-someshows05e01.mkv"),
            root,
        )
        .unwrap();
        assert_eq!(guess.show_title, "Some Show");
        assert_eq!((guess.season, guess.episode), (5, 1));
        assert_eq!(guess.title, None);

        let guess = guess_episode(
            Path::new("/tv/Some Show/Season 2/Some Show S02 01.mkv"),
            root,
        )
        .unwrap();
        assert_eq!((guess.season, guess.episode), (2, 1));
        assert_eq!(guess.show_key, "show:dir:some show");

        let guess = guess_episode(
            Path::new("/tv/Some Show/Season 02/Some.Show.S02.13.Final.Part.mkv"),
            root,
        )
        .unwrap();
        assert_eq!((guess.season, guess.episode), (2, 13));
        assert_eq!(guess.title.as_deref(), Some("Final Part"));
    }

    #[test]
    fn loose_names_need_a_matching_season_folder() {
        let root = Path::new("/tv");
        for path in [
            // No season folder.
            "/tv/Some Show/grp-someshows05e01.mkv",
            "/tv/Some Show/Some Show S02 01.mkv",
            // A different season's folder.
            "/tv/Some Show/Season 4/grp-someshows05e01.mkv",
            "/tv/Some Show/Season 1/Some Show S02 01.mkv",
        ] {
            assert_eq!(guess_episode(Path::new(path), root), None, "{path}");
        }
    }

    #[test]
    fn loose_patterns_leave_other_names_alone() {
        let root = Path::new("/tv");
        for path in [
            "/tv/Some Show/Season 2/Some Show S02 1080p.mkv",
            "/tv/Some Show/Season 2/Some.Show.S02.720p.WEB.mkv",
            "/tv/Some Show/Season 1/Some Show S01 2019 Special.mkv",
            // An extra with an X: not episode 1, which exists already.
            "/tv/Some Show/Season 4/Some Show S04X01 Extra.mkv",
        ] {
            assert_eq!(guess_episode(Path::new(path), root), None, "{path}");
        }
        // Names the usual patterns read stay as they were.
        let guess = guess_episode(
            Path::new("/tv/Some Show/Season 2/Some Show S02E03 1080p.mkv"),
            root,
        )
        .unwrap();
        assert_eq!((guess.season, guess.episode), (2, 3));
        let guess = guess_episode(
            Path::new("/tv/Some Show/Season 3/Some Show S02 Episode 4.mkv"),
            root,
        )
        .unwrap();
        assert_eq!((guess.season, guess.episode), (3, 4));
    }

    #[test]
    fn explains_skipped_episodes() {
        let root = Path::new("/tv");
        let reason = |path: &str| episode_skip_reason(Path::new(path), root);
        assert_eq!(
            reason("/tv/Some Show/Season 4/grp-someshows05e01.mkv"),
            "The name looks like season 5 episode 1, but the file is in the folder for season 4"
        );
        assert_eq!(
            reason("/tv/Some Show/Some Show S02 01.mkv"),
            "The name looks like season 2 episode 1; move it into a \"Season 2\" folder or \
             rename it to S02E01"
        );
        assert_eq!(
            reason("/tv/Some Show/Season 4/Some Show S04X01 Extra.mkv"),
            "No season and episode number in the name, such as S01E02"
        );
        for path in ["/tv/Season 1/S01E01.mkv", "/tv/Season 5/s05e01.mkv"] {
            assert_eq!(
                reason(path),
                "No show name: put the file in a folder named after the show",
                "{path}"
            );
        }
    }

    #[test]
    fn rejects_files_without_episode_numbers() {
        assert!(guess_episode(Path::new("/tv/Show/random video.mkv"), Path::new("/tv")).is_none());
    }

    #[test]
    fn filters_extras_and_non_video() {
        assert!(is_video_file(Path::new("a/b.MKV")));
        assert!(!is_video_file(Path::new("a/b.srt")));
        assert!(is_ignored_file(Path::new("Movie (2010)-trailer.mkv")));
        assert!(is_ignored_file(Path::new("sample.mkv")));
        assert!(!is_ignored_file(Path::new("Movie (2010).mkv")));
        assert!(is_ignored_dir("Extras"));
        assert!(is_ignored_dir(".hidden"));
        assert!(!is_ignored_dir("Season 01"));
    }
}
