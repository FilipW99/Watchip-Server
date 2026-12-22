//! Finding and downloading subtitles online, by hand or automatically.
//!
//! Sources: OpenSubtitles.com (Watchip's API key, the owner's account) and
//! SubDL (the owner's API key). Downloads are saved next to the video, or in
//! Watchip's data folder when the media folder can't be written to, and
//! show up like any other subtitle file.

pub mod archive;
pub mod auto;
pub mod moviehash;
pub mod opensubtitles;
pub mod subdl;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::items::{self, ItemKind, MediaFile};
use crate::db::settings;
use crate::db::subtitles::{self as store, NewDownload};
use crate::media::language;
use crate::state::AppState;
use crate::subtitles::convert::decode_text;
use crate::util::now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[serde(rename = "opensubtitles")]
    OpenSubtitles,
    Subdl,
}

impl Provider {
    pub fn key(self) -> &'static str {
        match self {
            Provider::OpenSubtitles => "opensubtitles",
            Provider::Subdl => "subdl",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::OpenSubtitles => "OpenSubtitles.com",
            Provider::Subdl => "SubDL",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OnlineError {
    /// The daily download allowance is used up.
    #[error("{}", quota_message(*.provider, .resets.as_deref(), *.signed_in))]
    Quota {
        provider: Provider,
        resets: Option<String>,
        signed_in: bool,
    },
    /// The account or key was rejected; checking settings will help.
    #[error("{0}")]
    Account(String),
    /// Rate limited; try again in a moment.
    #[error("the subtitle site is busy; try again in a moment")]
    Busy,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

fn quota_message(provider: Provider, resets: Option<&str>, signed_in: bool) -> String {
    let mut message = format!("The daily {} download limit is used up", provider.name());
    if let Some(resets) = resets {
        message.push_str(&format!(" (it resets at {resets})"));
    }
    if provider == Provider::OpenSubtitles && !signed_in {
        message.push_str(". Sign in to an OpenSubtitles account under Settings for more");
    }
    message
}

/// What to look for: one video in one language.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub episode: bool,
    /// The movie's title, or the show's for episodes.
    pub title: String,
    pub year: Option<i64>,
    /// Movie IMDb id without "tt".
    pub imdb_id: Option<i64>,
    pub tmdb_id: Option<i64>,
    pub show_tmdb_id: Option<i64>,
    pub season: Option<i64>,
    pub episode_number: Option<i64>,
    pub moviehash: Option<String>,
    pub file_name: String,
    /// ISO 639-2/B.
    pub language: String,
}

/// A subtitle found online.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub provider: Provider,
    /// What the provider needs to download it.
    pub id: String,
    pub language: String,
    #[serde(default)]
    pub release: Option<String>,
    #[serde(default)]
    pub hearing_impaired: bool,
    /// Only translates foreign-language parts.
    #[serde(default)]
    pub forced: bool,
    /// Made for this exact file, so it should be in sync.
    #[serde(default)]
    pub hash_match: bool,
    #[serde(default)]
    pub machine_translated: bool,
    #[serde(default)]
    pub downloads: Option<i64>,
    #[serde(default)]
    pub score: i64,
}

/// Shared state: the OpenSubtitles login and spent download allowances.
#[derive(Default)]
pub struct OnlineState {
    pub opensubtitles_login: tokio::sync::Mutex<opensubtitles::LoginCache>,
    /// Providers whose daily downloads are used up, until when.
    exhausted: Mutex<HashMap<Provider, i64>>,
    pub(crate) auto_running: AtomicBool,
}

impl OnlineState {
    fn exhausted(&self, provider: Provider) -> bool {
        self.exhausted
            .lock()
            .unwrap()
            .get(&provider)
            .is_some_and(|until| *until > now())
    }

    fn mark_exhausted(&self, provider: Provider, resets: Option<&str>) {
        // Allowances reset at midnight UTC, or when the site says.
        let until = resets
            .and_then(parse_utc)
            .unwrap_or_else(|| (now() / 86_400 + 1) * 86_400);
        self.exhausted.lock().unwrap().insert(provider, until);
    }
}

/// Reads "2022-04-08T13:03:16.000Z" as Unix seconds.
fn parse_utc(text: &str) -> Option<i64> {
    let (date, time) = text.trim().split_once('T')?;
    let mut date = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.trim_end_matches('Z').split(':');
    let h: i64 = time.next()?.parse().ok()?;
    let min: i64 = time.next()?.parse().ok()?;
    let s: f64 = time.next().unwrap_or("0").parse().ok()?;
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s as i64)
}

/// The sources that can be used, from settings and configuration.
pub struct Sources {
    opensubtitles_key: Option<String>,
    opensubtitles_credentials: Option<(String, String)>,
    subdl_key: Option<String>,
}

impl Sources {
    pub async fn load(state: &AppState) -> anyhow::Result<Self> {
        let get = |key| settings::get(&state.db, key);
        let username = get(settings::OPENSUBTITLES_USERNAME).await?;
        let password = get(settings::OPENSUBTITLES_PASSWORD).await?;
        Ok(Self {
            opensubtitles_key: state.config.subtitles.opensubtitles_key(),
            opensubtitles_credentials: username.zip(password),
            // The owner's own key wins over the one built in.
            subdl_key: get(settings::SUBDL_API_KEY)
                .await?
                .or_else(|| state.config.subtitles.subdl_key()),
        })
    }

    pub fn any(&self) -> bool {
        self.opensubtitles_key.is_some() || self.subdl_key.is_some()
    }

    pub fn providers(&self) -> Vec<Provider> {
        let mut list = Vec::new();
        if self.opensubtitles_key.is_some() {
            list.push(Provider::OpenSubtitles);
        }
        if self.subdl_key.is_some() {
            list.push(Provider::Subdl);
        }
        list
    }

    fn opensubtitles<'a>(&'a self, state: &'a AppState) -> Option<opensubtitles::Client<'a>> {
        Some(opensubtitles::Client {
            http: &state.http,
            api_url: &state.config.subtitles.opensubtitles_api_url,
            api_key: self.opensubtitles_key.as_deref()?,
            credentials: self
                .opensubtitles_credentials
                .as_ref()
                .map(|(u, p)| (u.as_str(), p.as_str())),
            cache: &state.online.opensubtitles_login,
        })
    }

    fn subdl<'a>(&'a self, state: &'a AppState) -> Option<subdl::Client<'a>> {
        Some(subdl::Client {
            http: &state.http,
            api_url: &state.config.subtitles.subdl_api_url,
            download_url: &state.config.subtitles.subdl_download_url,
            api_key: self.subdl_key.as_deref()?,
        })
    }

    /// Searches every source; results come best first. Errors from single
    /// sources are returned alongside the results of the others.
    pub async fn search(&self, state: &AppState, query: &Query) -> (Vec<Candidate>, Vec<String>) {
        let opensubtitles = async {
            match self.opensubtitles(state) {
                Some(client) => Some(client.search(query).await),
                None => None,
            }
        };
        let subdl = async {
            match self.subdl(state) {
                Some(client) => Some(client.search(query).await),
                None => None,
            }
        };
        let (a, b) = tokio::join!(opensubtitles, subdl);
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for (provider, outcome) in [(Provider::OpenSubtitles, a), (Provider::Subdl, b)] {
            match outcome {
                Some(Ok(found)) => results.extend(found),
                Some(Err(err)) => {
                    tracing::warn!("{} search failed: {err:#}", provider.name());
                    errors.push(format!("{}: {err}", provider.name()));
                }
                None => {}
            }
        }
        for candidate in &mut results {
            candidate.score = score(candidate, &query.file_name);
        }
        results.sort_by_key(|c| std::cmp::Reverse(c.score));
        (results, errors)
    }

    /// Downloads a candidate. Returns the file and its extension.
    pub async fn fetch(
        &self,
        state: &AppState,
        candidate: &Candidate,
        query: &Query,
    ) -> Result<(Vec<u8>, String), OnlineError> {
        if state.online.exhausted(candidate.provider) {
            return Err(OnlineError::Quota {
                provider: candidate.provider,
                resets: None,
                signed_in: self.opensubtitles_credentials.is_some(),
            });
        }
        let result = match candidate.provider {
            Provider::OpenSubtitles => match self.opensubtitles(state) {
                Some(client) => client
                    .download(&candidate.id)
                    .await
                    .map(|data| (data, "srt".to_string())),
                None => Err(OnlineError::Account(
                    "OpenSubtitles isn't available in this build".into(),
                )),
            },
            Provider::Subdl => match self.subdl(state) {
                Some(client) => client.download(&candidate.id, query).await,
                None => Err(OnlineError::Account("no SubDL API key is set".into())),
            },
        };
        if let Err(OnlineError::Quota {
            provider, resets, ..
        }) = &result
        {
            state.online.mark_exhausted(*provider, resets.as_deref());
        }
        result
    }

    /// Signs in to OpenSubtitles with the given account, to check it.
    pub async fn verify_opensubtitles(
        state: &AppState,
        username: &str,
        password: &str,
    ) -> Result<Option<i64>, OnlineError> {
        let Some(api_key) = state.config.subtitles.opensubtitles_key() else {
            return Err(OnlineError::Account(
                "this build has no OpenSubtitles API key; set subtitles.opensubtitles_api_key in \
                 the configuration file"
                    .into(),
            ));
        };
        opensubtitles::Client {
            http: &state.http,
            api_url: &state.config.subtitles.opensubtitles_api_url,
            api_key: &api_key,
            credentials: Some((username, password)),
            cache: &state.online.opensubtitles_login,
        }
        .verify()
        .await
    }
}

/// Words of a release name, for comparing with the file name.
fn release_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Ranks a candidate: made for this file first, then a release name like
/// the file's (same source, resolution and group usually means same
/// timing), then popularity. Forced-only, machine-translated and SDH
/// subtitles rank lower.
pub fn score(candidate: &Candidate, file_name: &str) -> i64 {
    let mut score = 0;
    if candidate.hash_match {
        score += 1000;
    }
    if let Some(release) = &candidate.release {
        let file_words = release_words(file_name);
        let shared = release_words(release)
            .iter()
            .filter(|w| file_words.contains(w))
            .count() as i64;
        score += shared.min(12) * 10;
    }
    if candidate.forced {
        score -= 400;
    }
    if candidate.machine_translated {
        score -= 200;
    }
    if candidate.hearing_impaired {
        score -= 15;
    }
    if let Some(downloads) = candidate.downloads.filter(|d| *d > 0) {
        score += ((downloads as f64).log10() * 5.0).min(30.0) as i64;
    }
    score
}

/// Builds the query for a file of an item.
pub async fn query_for(
    state: &AppState,
    file: &MediaFile,
    language: &str,
) -> anyhow::Result<Query> {
    let item = items::get(&state.db, file.item_id).await?;
    let path = PathBuf::from(&file.path);
    let file_name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hash_path = path.clone();
    let moviehash = tokio::task::spawn_blocking(move || moviehash::compute(&hash_path))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten();
    let parse_imdb = |id: &Option<String>| {
        id.as_deref()
            .and_then(|id| id.trim_start_matches("tt").parse::<i64>().ok())
    };
    let mut query = Query {
        episode: item.kind == ItemKind::Episode,
        title: item.title.clone(),
        year: item.year,
        imdb_id: parse_imdb(&item.imdb_id),
        tmdb_id: item.tmdb_id,
        moviehash,
        file_name,
        language: language.to_string(),
        ..Default::default()
    };
    if item.kind == ItemKind::Episode {
        query.season = item.season_number;
        query.episode_number = item.episode_number;
        query.imdb_id = None;
        query.tmdb_id = None;
        let season = match item.parent_id {
            Some(id) => Some(items::get(&state.db, id).await?),
            None => None,
        };
        if let Some(show_id) = season.and_then(|s| s.parent_id) {
            let show = items::get(&state.db, show_id).await?;
            query.title = show.title;
            query.year = show.year;
            query.show_tmdb_id = show.tmdb_id;
        }
    }
    Ok(query)
}

/// Where downloads go when the media folder can't be written to.
pub fn fallback_dir(downloads_root: &Path, video: &Path) -> PathBuf {
    let digest = Sha256::digest(video.to_string_lossy().as_bytes());
    downloads_root.join(hex::encode(&digest[..8]))
}

/// The file name for a downloaded subtitle: "Movie (2010).sv.srt",
/// "Movie (2010).en.sdh.srt", with a number when the name is taken.
fn subtitle_name(stem: &str, candidate: &Candidate, extension: &str, number: u32) -> String {
    let mut name = stem.to_string();
    name.push('.');
    name.push_str(language::to_short(&candidate.language).unwrap_or(&candidate.language));
    if candidate.hearing_impaired {
        name.push_str(".sdh");
    }
    if candidate.forced {
        name.push_str(".forced");
    }
    if number > 1 {
        name.push_str(&format!(".{number}"));
    }
    name.push('.');
    name.push_str(extension);
    name
}

/// Saves a downloaded subtitle for a file and records it. Returns where.
pub async fn save(
    state: &AppState,
    file: &MediaFile,
    candidate: &Candidate,
    data: &[u8],
    extension: &str,
    automatic: bool,
) -> anyhow::Result<PathBuf> {
    let video = PathBuf::from(&file.path);
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "subtitle".into());
    let extension = match extension.to_ascii_lowercase().as_str() {
        ext @ ("srt" | "ass" | "ssa" | "vtt" | "smi" | "sub") => ext.to_string(),
        _ => "srt".to_string(),
    };
    // Stored as UTF-8, whatever the source used.
    let text = decode_text(data);

    let mut folders = Vec::new();
    if let Some(dir) = video.parent() {
        folders.push(dir.to_path_buf());
    }
    folders.push(fallback_dir(&state.paths.downloaded_subtitles, &video));
    let mut last_error = None;
    for folder in folders {
        if let Err(err) = tokio::fs::create_dir_all(&folder).await {
            last_error = Some(err);
            continue;
        }
        // Replace an earlier download of the same kind, never a file Watchip
        // didn't write.
        let mut target = None;
        for number in 1..=20 {
            let path = folder.join(subtitle_name(&stem, candidate, &extension, number));
            let ours = store::is_downloaded(&state.db, &path.to_string_lossy()).await?;
            if !path.exists() || ours {
                target = Some(path);
                break;
            }
        }
        let Some(target) = target else {
            continue;
        };
        match tokio::fs::write(&target, text.as_bytes()).await {
            Ok(()) => {
                store::record_download(
                    &state.db,
                    &NewDownload {
                        media_file_id: file.id,
                        path: &target.to_string_lossy(),
                        language: &candidate.language,
                        provider: candidate.provider.key(),
                        provider_id: &candidate.id,
                        automatic,
                    },
                )
                .await?;
                tracing::info!(
                    "saved {} subtitles from {} to {}",
                    candidate.language,
                    candidate.provider.name(),
                    target.display()
                );
                return Ok(target);
            }
            Err(err) => {
                tracing::debug!("can't write {}: {err}", target.display());
                last_error = Some(err);
            }
        }
    }
    Err(anyhow::anyhow!(
        "couldn't save the subtitles: {}",
        last_error.map_or_else(|| "no usable folder".to_string(), |e| e.to_string())
    ))
}

/// Languages suggested for searching: the user's, the automatic ones, the
/// audio's, then English.
pub async fn suggested_languages(
    state: &AppState,
    user_language: Option<&str>,
    audio_language: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let mut list: Vec<String> = Vec::new();
    let mut add = |code: &str| {
        if code != crate::subtitles::UNKNOWN_LANGUAGE && !list.iter().any(|c| c == code) {
            list.push(code.to_string());
        }
    };
    if let Some(code) = user_language {
        add(code);
    }
    for code in auto::languages(state).await? {
        add(&code);
    }
    if let Some(code) = audio_language {
        add(code);
    }
    add("eng");
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(release: &str) -> Candidate {
        Candidate {
            provider: Provider::OpenSubtitles,
            id: "1".into(),
            language: "swe".into(),
            release: Some(release.into()),
            hearing_impaired: false,
            forced: false,
            hash_match: false,
            machine_translated: false,
            downloads: Some(100),
            score: 0,
        }
    }

    #[test]
    fn ranks_matching_releases_first() {
        let file = "Blade.Runner.1982.Final.Cut.1080p.BluRay.x264-GRP";
        let same = candidate("Blade.Runner.1982.Final.Cut.1080p.BluRay.x264-GRP");
        let other = candidate("Blade Runner 1982 720p WEB-DL");
        let hashed = Candidate {
            hash_match: true,
            ..candidate("whatever")
        };
        let forced = Candidate {
            forced: true,
            ..same.clone()
        };
        assert!(score(&same, file) > score(&other, file));
        assert!(score(&hashed, file) > score(&same, file));
        assert!(score(&forced, file) < score(&other, file));
    }

    #[test]
    fn names_downloads() {
        let mut c = candidate("x");
        assert_eq!(
            subtitle_name("Movie (2010)", &c, "srt", 1),
            "Movie (2010).sv.srt"
        );
        c.hearing_impaired = true;
        assert_eq!(
            subtitle_name("Movie (2010)", &c, "ass", 2),
            "Movie (2010).sv.sdh.2.ass"
        );
        c.language = "khm".into();
        c.hearing_impaired = false;
        assert_eq!(subtitle_name("Movie", &c, "srt", 1), "Movie.khm.srt");
    }

    #[test]
    fn parses_reset_times() {
        assert_eq!(parse_utc("1970-01-02T00:00:00.000Z"), Some(86_400));
        assert_eq!(parse_utc("2022-04-08T13:03:16.000Z"), Some(1_649_422_996));
        assert_eq!(parse_utc("soon"), None);
    }
}
