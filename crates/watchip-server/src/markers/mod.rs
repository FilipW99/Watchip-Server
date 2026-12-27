//! The intros and end credits of episodes, for the players' Skip intro
//! button and for showing Up next when the credits start rather than at a
//! fixed time before the end.
//!
//! Episodes are looked at in the background while nobody is watching, and
//! what's found is kept in the database. For each episode, in order:
//!
//! 1. Chapters named as an intro or credits ("Opening", "Credits", "ED"),
//!    which Blu-ray rips and anime releases often have.
//! 2. Music it shares with the nearest episodes of its show (up to four,
//!    from its own season first): the theme of the intro in the first
//!    quarter, the credits music in the last (`media::fingerprint`). Their
//!    fingerprints are kept in the cache, so a new episode only costs
//!    reading its own audio.
//! 3. For credits, the picture: light text on black running to the end
//!    (`media::credits`), for shows with different music in every episode.
//!
//! Credits that end at the end of the video, or with no more than logos or
//! a short preview after them, start Up next. Ones followed by more of the
//! episode (a scene after the credits) get a Skip credits button instead,
//! and episodes without either keep the fixed Up next time.

pub mod detect;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db;
use crate::db::items::MediaFile;
use crate::db::markers::{EpisodeFile, Marker, MarkerKind, MarkerSource};
use crate::media::ffmpeg::FfmpegInfo;
use crate::media::fingerprint::{self, Fingerprint};
use crate::media::probe::{StreamInfo, default_audio_stream};
use crate::media::{chapters, credits, file_key, remove_unused, touch};
use crate::state::AppState;
use detect::Span;

/// The version of the detection. Raising it looks at every episode again.
/// 2: intros from 8 seconds (were 15), so that short themes are found.
pub const VERSION: i64 = 2;
/// Episodes compared with each episode.
const PARTNERS: usize = 4;
/// Shorter videos aren't looked at.
const MIN_DURATION_SECS: f64 = 5.0 * 60.0;
/// Credits ending at most this long before the end of the video lead to
/// the next episode: time for studio logos (House of Cards has 20 s of
/// them) or a preview of the next episode, but not for a scene after the
/// credits (Rick and Morty's run 40 s and more).
pub const AT_END_SECS: f64 = 35.0;

/// The background looks start this long after the server.
const BACKGROUND_DELAY: Duration = Duration::from_secs(3 * 60);
/// How often they look for new episodes.
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(10 * 60);
const BUSY_RETRY: Duration = Duration::from_secs(60);
/// Cached fingerprints unused for this long are deleted.
const KEEP_UNUSED: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// A marker as players get it with a playback.
#[derive(Debug, Clone, Serialize)]
pub struct MarkerView {
    pub kind: MarkerKind,
    pub start_secs: f64,
    pub end_secs: f64,
    /// For credits: whether they run to the end of the video (with at most
    /// `AT_END_SECS` of logos or a preview after them), so that the next
    /// episode can start there. Credits followed by more of the episode get
    /// a Skip credits button instead.
    pub at_end: bool,
    pub source: MarkerSource,
}

fn view(marker: Marker, duration: Option<f64>) -> MarkerView {
    MarkerView {
        kind: marker.kind,
        start_secs: marker.start_secs,
        end_secs: marker.end_secs,
        at_end: marker.kind == MarkerKind::Credits
            && duration.is_some_and(|d| d - marker.end_secs <= AT_END_SECS),
        source: marker.source,
    }
}

/// The markers of a file, for a playback of it.
pub async fn for_file(state: &AppState, file: &MediaFile) -> sqlx::Result<Vec<MarkerView>> {
    Ok(db::markers::for_file(&state.db, file.id)
        .await?
        .into_iter()
        .map(|marker| view(marker, file.duration_secs))
        .collect())
}

/// Where an item counts as watched because its end credits have started:
/// the earliest start of credits that run to the end of one of its files.
pub async fn watched_from(state: &AppState, item_id: i64) -> sqlx::Result<Option<f64>> {
    Ok(db::markers::credits_of_item(&state.db, item_id)
        .await?
        .into_iter()
        .map(|(marker, duration)| view(marker, duration))
        .filter(|view| view.at_end)
        .map(|view| view.start_secs)
        .min_by(f64::total_cmp))
}

/// Which part of an episode's audio a fingerprint is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    Intro,
    Credits,
}

impl Region {
    fn span(self, duration: f64) -> (f64, f64) {
        match self {
            Region::Intro => detect::intro_region(duration),
            Region::Credits => detect::credits_region(duration),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Region::Intro => "intro",
            Region::Credits => "credits",
        }
    }
}

/// Fingerprints and picture checks of files, kept on disk by the files'
/// path, size and modification time.
struct Cache {
    dir: PathBuf,
}

impl Cache {
    async fn fingerprint(
        &self,
        ffmpeg: &FfmpegInfo,
        file: &EpisodeFile,
        audio: i64,
        region: Region,
    ) -> anyhow::Result<Fingerprint> {
        let path = Path::new(&file.path);
        let duration = file
            .duration_secs
            .context("the file's length isn't known")?;
        let (start, length) = region.span(duration);
        let key = file_key(path).await?;
        let target = self.dir.join(format!(
            "{key}-{audio}-{}-{start:.0}-{length:.0}.fp",
            region.name()
        ));
        if let Ok(bytes) = tokio::fs::read(&target).await
            && let Some(fingerprint) = Fingerprint::from_bytes(&bytes)
        {
            touch(&target);
            return Ok(fingerprint);
        }
        let fingerprint = fingerprint::read(&ffmpeg.ffmpeg, path, audio, start, length).await?;
        self.write(&target, &fingerprint.to_bytes()).await;
        Ok(fingerprint)
    }

    /// Where the credits start and end in the picture, if they could be
    /// seen.
    async fn picture_credits(
        &self,
        ffmpeg: &FfmpegInfo,
        file: &EpisodeFile,
        video: i64,
    ) -> anyhow::Result<Option<Span>> {
        let path = Path::new(&file.path);
        let duration = file
            .duration_secs
            .context("the file's length isn't known")?;
        let (_, length) = detect::credits_region(duration);
        let key = file_key(path).await?;
        let target = self.dir.join(format!("{key}-{video}-{length:.0}.credits"));
        if let Ok(text) = tokio::fs::read_to_string(&target).await {
            touch(&target);
            // "start end", or nothing when there were no credits to see.
            let mut times = text.split_whitespace().map(str::parse::<f64>);
            return Ok(match (times.next(), times.next()) {
                (Some(Ok(start)), Some(Ok(end))) => Some(Span { start, end }),
                _ => None,
            });
        }
        let found = credits::find(&ffmpeg.ffmpeg, path, video, duration, length)
            .await?
            .map(|(start, end)| Span { start, end });
        let text = found
            .map(|s| format!("{} {}", s.start, s.end))
            .unwrap_or_default();
        self.write(&target, text.as_bytes()).await;
        Ok(found)
    }

    async fn write(&self, target: &Path, bytes: &[u8]) {
        let partial = target.with_extension("part");
        let written = async {
            tokio::fs::create_dir_all(&self.dir).await?;
            tokio::fs::write(&partial, bytes).await?;
            tokio::fs::rename(&partial, target).await
        };
        if let Err(err) = written.await {
            tracing::warn!("caching {}: {err}", target.display());
        }
    }
}

fn streams_of(file: &EpisodeFile) -> Vec<StreamInfo> {
    file.streams
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

/// The audio track to read for fingerprints: the one played by default,
/// unless that's Dolby TrueHD, which ffmpeg decodes about ten times slower
/// than other sound (a minute for a 22-minute episode). Then another track
/// in the same language, such as the AC-3 that usually comes with TrueHD,
/// that doesn't look like commentary or an audio description: a surround
/// one when TrueHD is surround, as extra stereo tracks often are
/// commentary without saying so.
fn audio_to_read(streams: &[StreamInfo]) -> Option<&StreamInfo> {
    let main = default_audio_stream(streams)?;
    if main.codec.as_deref() != Some("truehd") {
        return Some(main);
    }
    let surround = |s: &StreamInfo| s.channels.is_some_and(|c| c > 2);
    let alternative = streams
        .iter()
        .filter(|s| s.kind == "audio" && s.index != main.index)
        .filter(|s| s.codec.as_deref().is_some_and(|c| c != "truehd"))
        .filter(|s| s.language == main.language)
        .filter(|s| {
            let title = s.title.as_deref().unwrap_or_default().to_lowercase();
            !title.contains("comment") && !title.contains("descri")
        })
        .filter(|s| s.channels.is_some() && (!surround(main) || surround(s)))
        .max_by_key(|s| (s.channels, std::cmp::Reverse(s.index)));
    Some(alternative.unwrap_or(main))
}

/// The episodes of a show to compare `files[index]` with: the nearest ones
/// in the show's order, from its own season first. Specials are compared
/// only with specials.
fn partners(files: &[EpisodeFile], index: usize) -> Vec<usize> {
    let me = &files[index];
    let special = |f: &EpisodeFile| f.season_number == Some(0);
    let mut others: Vec<(bool, usize, usize)> = files
        .iter()
        .enumerate()
        .filter(|(i, f)| *i != index && f.item_id != me.item_id && special(f) == special(me))
        .map(|(i, f)| (f.season_number != me.season_number, i.abs_diff(index), i))
        .collect();
    others.sort();
    others.into_iter().take(PARTNERS).map(|(.., i)| i).collect()
}

/// Identifies the versions of the files an episode was compared with.
fn compared(files: &[EpisodeFile], partners: &[usize]) -> String {
    let mut hasher = Sha256::new();
    for &p in partners {
        let f = &files[p];
        hasher.update(format!("{}:{}:{};", f.id, f.size, f.mtime));
    }
    hex::encode(&hasher.finalize()[..8])
}

fn needs_look(file: &EpisodeFile, compared: &str) -> bool {
    file.scan_version != Some(VERSION)
        || file.scan_size != Some(file.size)
        || file.scan_mtime != Some(file.mtime)
        || file.scan_compared.as_deref() != Some(compared)
}

/// Finds the intro and credits of `files[index]`, comparing it with the
/// episodes at `partners`.
async fn find(
    ffmpeg: &FfmpegInfo,
    cache: &Cache,
    files: &[EpisodeFile],
    index: usize,
    partners: &[usize],
) -> anyhow::Result<Vec<Marker>> {
    let file = &files[index];
    let duration = file.duration_secs.unwrap_or(0.0);
    if duration < MIN_DURATION_SECS {
        return Ok(Vec::new());
    }
    let path = Path::new(&file.path);
    let streams = streams_of(file);
    let mut intro: Option<(Span, MarkerSource)> = None;
    let mut credits: Option<(Span, MarkerSource)> = None;

    match chapters::read(&ffmpeg.ffprobe, path).await {
        Ok(chapters) => {
            let (i, c) = chapters::parts(&chapters);
            let found = |(start, end): (f64, f64)| (Span { start, end }, MarkerSource::Chapters);
            intro = i.map(found);
            credits = c.map(found);
        }
        Err(err) => tracing::debug!("reading the chapters of {}: {err:#}", file.path),
    }

    if (intro.is_none() || credits.is_none())
        && let Some(audio) = audio_to_read(&streams)
    {
        let mut regions = Vec::new();
        if intro.is_none() {
            regions.push(Region::Intro);
        }
        if credits.is_none() {
            regions.push(Region::Credits);
        }
        for region in regions {
            let mine = cache.fingerprint(ffmpeg, file, audio.index, region).await?;
            let min_secs = match region {
                Region::Intro => detect::INTRO_MIN_SECS,
                Region::Credits => detect::CREDITS_MIN_SECS,
            };
            // What each episode compared with shares with this one.
            let mut found: Vec<Vec<Span>> = Vec::new();
            for &p in partners {
                let partner = &files[p];
                let partner_streams = streams_of(partner);
                let Some(their_audio) = audio_to_read(&partner_streams) else {
                    continue;
                };
                if partner.duration_secs.unwrap_or(0.0) < MIN_DURATION_SECS {
                    continue;
                }
                match cache
                    .fingerprint(ffmpeg, partner, their_audio.index, region)
                    .await
                {
                    Ok(theirs) => found.push(detect::shared_spans(&mine, &theirs, min_secs)),
                    Err(err) => tracing::debug!("listening to {}: {err:#}", partner.path),
                }
            }
            let picked = match region {
                Region::Intro => detect::pick_intro(&found),
                Region::Credits => {
                    let all: Vec<Span> = found.concat();
                    detect::pick(&all, detect::CREDITS_MIN_SECS, f64::INFINITY)
                }
            };
            let slot = match region {
                Region::Intro => &mut intro,
                Region::Credits => &mut credits,
            };
            *slot = picked.map(|span| (span, MarkerSource::Audio));
        }
    }

    if credits.is_none()
        && let Some(video) = streams.iter().find(|s| s.kind == "video")
    {
        match cache.picture_credits(ffmpeg, file, video.index).await {
            Ok(Some(span)) => credits = Some((span, MarkerSource::Video)),
            Ok(None) => {}
            // What the audio gave is kept.
            Err(err) => tracing::warn!("looking at the picture of {}: {err:#}", file.path),
        }
    }

    let marker = |kind, (span, source): (Span, MarkerSource)| Marker {
        kind,
        start_secs: span.start,
        end_secs: span.end,
        source,
    };
    Ok([
        intro.map(|found| marker(MarkerKind::Intro, found)),
        credits.map(|found| marker(MarkerKind::Credits, found)),
    ]
    .into_iter()
    .flatten()
    .collect())
}

/// Looks at episodes in the background, one at a time, while nobody is
/// watching.
pub fn spawn_background(state: &AppState) {
    if !state.config.scanner.detect_intros_and_credits || state.ffmpeg.is_none() {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(BACKGROUND_DELAY).await;
        let mut cleaned = std::time::Instant::now();
        remove_unused(&state.paths.markers_cache, KEEP_UNUSED).await;
        loop {
            let pause = match look_at_some(&state).await {
                Pending::Busy => BUSY_RETRY,
                Pending::Done => BACKGROUND_INTERVAL,
            };
            if cleaned.elapsed() > Duration::from_secs(24 * 60 * 60) {
                remove_unused(&state.paths.markers_cache, KEEP_UNUSED).await;
                cleaned = std::time::Instant::now();
            }
            tokio::time::sleep(pause).await;
        }
    });
}

enum Pending {
    /// Stopped because someone started watching.
    Busy,
    Done,
}

async fn look_at_some(state: &AppState) -> Pending {
    if crate::playback::keyframes::busy(state) {
        return Pending::Busy;
    }
    match look_at_new(state, || crate::playback::keyframes::busy(state)).await {
        Ok(true) => Pending::Done,
        Ok(false) => Pending::Busy,
        Err(err) => {
            tracing::warn!("looking for intros and credits: {err:#}");
            Pending::Done
        }
    }
}

/// Looks at every episode that changed, or whose neighbours did, since it
/// was last looked at; shows with the newest episodes first. Stops early
/// (returning false) when `busy` says so.
pub async fn look_at_new(state: &AppState, busy: impl Fn() -> bool) -> anyhow::Result<bool> {
    let Some(ffmpeg) = &state.ffmpeg else {
        return Ok(true);
    };
    let cache = Cache {
        dir: state.paths.markers_cache.clone(),
    };
    let all = db::markers::episode_files(&state.db).await?;
    let mut shows: Vec<Vec<EpisodeFile>> = Vec::new();
    for file in all {
        match shows.last_mut() {
            Some(show) if file.show_id.is_some() && show[0].show_id == file.show_id => {
                show.push(file)
            }
            _ => shows.push(vec![file]),
        }
    }
    // Per show: when its newest episode was added, its episodes, and the
    // ones to look at (index, partners, what they were compared with).
    type Todo = Vec<(usize, Vec<usize>, String)>;
    let mut work: Vec<(i64, Vec<EpisodeFile>, Todo)> = shows
        .into_iter()
        .filter_map(|files| {
            let todo: Todo = (0..files.len())
                .filter_map(|i| {
                    let with = partners(&files, i);
                    let hash = compared(&files, &with);
                    needs_look(&files[i], &hash).then_some((i, with, hash))
                })
                .collect();
            let newest = files.iter().map(|f| f.added_at).max().unwrap_or(0);
            (!todo.is_empty()).then_some((newest, files, todo))
        })
        .collect();
    work.sort_by_key(|(newest, ..)| std::cmp::Reverse(*newest));

    for (_, files, todo) in work {
        let mut found: HashMap<MarkerKind, usize> = HashMap::new();
        let mut looked = 0;
        for (index, with, hash) in todo {
            if busy() {
                return Ok(false);
            }
            let file = &files[index];
            // A file on a drive that's gone is left for later.
            if tokio::fs::metadata(&file.path).await.is_err() {
                continue;
            }
            let (markers, error) = match find(ffmpeg, &cache, &files, index, &with).await {
                Ok(markers) => (markers, None),
                Err(err) => {
                    tracing::warn!(
                        "looking for the intro and credits of {}: {err:#}",
                        file.path
                    );
                    (Vec::new(), Some(format!("{err:#}")))
                }
            };
            for marker in &markers {
                *found.entry(marker.kind).or_default() += 1;
            }
            looked += 1;
            db::markers::store(&state.db, file, &hash, VERSION, &markers, error.as_deref()).await?;
        }
        if looked > 0 {
            tracing::info!(
                "looked for intros and credits in {looked} episodes of {}: found {} intros, \
                 {} credits",
                files[0].path.rsplit(['/', '\\']).nth(2).unwrap_or("a show"),
                found.get(&MarkerKind::Intro).unwrap_or(&0),
                found.get(&MarkerKind::Credits).unwrap_or(&0),
            );
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: i64, season: i64, number: i64) -> EpisodeFile {
        EpisodeFile {
            id,
            item_id: id,
            path: format!("/tv/Show/Season {season}/e{number}.mkv"),
            size: 1000,
            mtime: 1,
            duration_secs: Some(1800.0),
            streams: None,
            added_at: 0,
            show_id: Some(1),
            season_number: Some(season),
            episode_number: Some(number),
            scan_size: None,
            scan_mtime: None,
            scan_compared: None,
            scan_version: None,
        }
    }

    #[test]
    fn compares_with_the_nearest_episodes_of_the_season_first() {
        let files: Vec<EpisodeFile> = [(1, 1), (1, 2), (1, 3), (2, 1), (2, 2), (0, 1), (0, 2)]
            .iter()
            .enumerate()
            .map(|(i, &(s, e))| episode(i as i64 + 1, s, e))
            .collect();
        // Season 1's second episode: the rest of season 1, then season 2.
        assert_eq!(partners(&files, 1), vec![0, 2, 3, 4]);
        assert_eq!(partners(&files, 4), vec![3, 2, 1, 0]);
        // Specials only with specials.
        assert_eq!(partners(&files, 5), vec![6]);
        // Another version of the same episode isn't a partner.
        let mut versions = files.clone();
        versions[1].item_id = versions[0].item_id;
        assert_eq!(partners(&versions, 0), vec![2, 3, 4]);
    }

    #[test]
    fn reads_other_sound_than_truehd() {
        let track =
            |index: i64, codec: &str, language: &str, channels: i64, title: &str| StreamInfo {
                index,
                kind: "audio".into(),
                codec: Some(codec.into()),
                profile: None,
                language: Some(language.into()),
                title: (!title.is_empty()).then(|| title.into()),
                default: index == 1,
                forced: false,
                hearing_impaired: false,
                channels: Some(channels),
                width: None,
                height: None,
                pix_fmt: None,
                level: None,
                color_transfer: None,
                frame_rate: None,
            };
        let read = |streams: &[StreamInfo]| audio_to_read(streams).map(|s| s.index);
        // The AC-3 that comes with TrueHD, not the commentary or another
        // language.
        let blu_ray = [
            track(1, "truehd", "eng", 8, "Dolby Atmos"),
            track(2, "ac3", "ger", 6, ""),
            track(3, "ac3", "eng", 2, "Commentary with the director"),
            track(4, "ac3", "eng", 6, ""),
        ];
        assert_eq!(read(&blu_ray), Some(4));
        // Stereo tracks next to surround TrueHD may be commentary.
        let unclear = [
            track(1, "truehd", "eng", 6, ""),
            track(2, "ac3", "eng", 2, ""),
            track(3, "ac3", "eng", 2, ""),
        ];
        assert_eq!(read(&unclear), Some(1));
        // Other sound is read as it is.
        let usual = [
            track(1, "eac3", "eng", 6, ""),
            track(2, "ac3", "eng", 6, ""),
        ];
        assert_eq!(read(&usual), Some(1));
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn looks_again_when_the_file_or_its_neighbours_change() {
        let mut file = episode(1, 1, 1);
        assert!(needs_look(&file, "abc"));
        file.scan_size = Some(file.size);
        file.scan_mtime = Some(file.mtime);
        file.scan_compared = Some("abc".into());
        file.scan_version = Some(VERSION);
        assert!(!needs_look(&file, "abc"));
        assert!(needs_look(&file, "abd"));
        file.mtime = 2;
        assert!(needs_look(&file, "abc"));
    }

    #[test]
    fn credits_at_the_end_lead_to_the_next_episode() {
        let credits = |start, end| Marker {
            kind: MarkerKind::Credits,
            start_secs: start,
            end_secs: end,
            source: MarkerSource::Audio,
        };
        assert!(view(credits(1700.0, 1780.0), Some(1800.0)).at_end);
        assert!(!view(credits(1500.0, 1600.0), Some(1800.0)).at_end);
        assert!(!view(credits(1700.0, 1780.0), None).at_end);
        let intro = Marker {
            kind: MarkerKind::Intro,
            ..credits(1700.0, 1780.0)
        };
        assert!(!view(intro, Some(1800.0)).at_end);
    }
}
