//! SubDL API client. A free SubDL API key allows 2,000 searches a day;
//! downloads need the key too. Release builds include one, and the server
//! owner can use their own instead.

use std::time::Duration;

use anyhow::Context;
use reqwest::{StatusCode, header};
use serde::Deserialize;

use super::{Candidate, OnlineError, Provider, Query, archive};
use crate::media::language;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Subtitle formats taken out of downloaded archives, best first.
const EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "smi", "sub"];

pub struct Client<'a> {
    pub http: &'a reqwest::Client,
    pub api_url: &'a str,
    pub download_url: &'a str,
    pub api_key: &'a str,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    status: bool,
    error: Option<String>,
    #[serde(default)]
    subtitles: Vec<Subtitle>,
}

#[derive(Deserialize)]
struct Subtitle {
    release_name: Option<String>,
    name: Option<String>,
    url: Option<String>,
    language: Option<String>,
    season: Option<i64>,
    episode: Option<i64>,
    episode_from: Option<i64>,
    episode_end: Option<i64>,
    #[serde(default)]
    hi: bool,
    #[serde(default)]
    full_season: bool,
    #[serde(default)]
    unpack_files: Vec<PackedFile>,
}

#[derive(Deserialize)]
struct PackedFile {
    release_name: Option<String>,
    name: Option<String>,
    url: Option<String>,
    season: Option<i64>,
    episode: Option<i64>,
    #[serde(default)]
    hi: bool,
}

/// The download path of a result. SubDL adds the API key as a query
/// string, which must not reach clients; it's sent as a header instead.
fn download_path(url: Option<&str>) -> Option<String> {
    let path = url?.split('?').next()?;
    valid_id(path).then(|| path.to_string())
}

/// Download paths are only ever "/subtitle/..." on SubDL's own host.
pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("/subtitle/").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.contains("..")
            && rest.split('/').count() <= 2
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    })
}

impl Client<'_> {
    pub async fn search(&self, query: &Query) -> Result<Vec<Candidate>, OnlineError> {
        let Some(code) = language::to_short(&query.language) else {
            return Ok(Vec::new());
        };
        let mut params: Vec<(&str, String)> = vec![
            ("api_key", self.api_key.to_string()),
            ("languages", code.to_uppercase()),
            ("subs_per_page", "30".into()),
            ("unpack", "1".into()),
            ("client", "custom_integration".into()),
        ];
        if query.episode {
            params.push(("type", "tv".into()));
            if let (Some(season), Some(episode)) = (query.season, query.episode_number) {
                params.push(("season_number", season.to_string()));
                params.push(("episode_number", episode.to_string()));
            }
            match query.show_tmdb_id {
                Some(id) => params.push(("tmdb_id", id.to_string())),
                None => params.push(("film_name", query.title.clone())),
            }
        } else {
            params.push(("type", "movie".into()));
            match (query.imdb_id, query.tmdb_id) {
                (Some(id), _) => params.push(("imdb_id", format!("tt{id:07}"))),
                (None, Some(id)) => params.push(("tmdb_id", id.to_string())),
                (None, None) => {
                    params.push(("film_name", query.title.clone()));
                    if let Some(year) = query.year {
                        params.push(("year", year.to_string()));
                    }
                }
            }
        }
        let response = self
            .http
            .get(format!("{}/subtitles", self.api_url))
            .timeout(REQUEST_TIMEOUT)
            .header(header::ACCEPT, "application/json")
            .query(&params)
            .send()
            .await
            // The address holds the API key, which mustn't reach the log.
            .map_err(reqwest::Error::without_url)
            .context("searching SubDL")?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err(OnlineError::Busy),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(OnlineError::Account("SubDL rejected the API key".into()));
            }
            _ => {}
        }
        let body: SearchResponse = response
            .json()
            .await
            .map_err(reqwest::Error::without_url)
            .context("reading SubDL results")?;
        if !body.status {
            let message = body.error.unwrap_or_default();
            // "Not found" comes back as an error, too.
            if message.to_lowercase().contains("api key") {
                return Err(OnlineError::Account(format!("SubDL: {message}")));
            }
            return Ok(Vec::new());
        }

        let mut candidates = Vec::new();
        for subtitle in body.subtitles {
            let subtitle_language = subtitle
                .language
                .as_deref()
                .and_then(|l| language::normalize(&l.replace('_', "-")));
            if subtitle_language
                .as_deref()
                .is_some_and(|l| l != query.language)
            {
                continue;
            }
            let candidate = |id: String, release: Option<String>, hi: bool| Candidate {
                provider: Provider::Subdl,
                id,
                language: query.language.clone(),
                release,
                hearing_impaired: hi,
                forced: false,
                hash_match: false,
                machine_translated: false,
                downloads: None,
                score: 0,
            };
            if query.episode {
                // Season packs: take this episode's file out of the pack.
                if !subtitle.unpack_files.is_empty() {
                    let file = subtitle
                        .unpack_files
                        .iter()
                        .find(|f| f.season == query.season && f.episode == query.episode_number);
                    if let Some(file) = file
                        && let Some(url) = download_path(file.url.as_deref())
                    {
                        let release = file.release_name.clone().or(file.name.clone());
                        candidates.push(candidate(url, release, file.hi));
                    }
                    continue;
                }
                let covers = match (subtitle.episode_from, subtitle.episode_end) {
                    (Some(from), Some(end)) => query
                        .episode_number
                        .is_some_and(|e| (from..=end).contains(&e)),
                    _ => subtitle.episode.is_none() || subtitle.episode == query.episode_number,
                };
                if subtitle.full_season
                    || !covers
                    || subtitle.season.is_some_and(|s| Some(s) != query.season)
                {
                    continue;
                }
            }
            if let Some(url) = download_path(subtitle.url.as_deref()) {
                let release = subtitle.release_name.or(subtitle.name);
                candidates.push(candidate(url, release, subtitle.hi));
            }
        }
        Ok(candidates)
    }

    /// Downloads a subtitle; archives are unpacked. Returns the file and its
    /// extension.
    pub async fn download(
        &self,
        id: &str,
        query: &Query,
    ) -> Result<(Vec<u8>, String), OnlineError> {
        if !valid_id(id) {
            return Err(OnlineError::Other(anyhow::anyhow!("invalid SubDL id")));
        }
        let response = self
            .http
            .get(format!("{}{id}", self.download_url))
            .timeout(REQUEST_TIMEOUT)
            .header("x-api-key", self.api_key)
            .send()
            .await
            .context("downloading from SubDL")?;
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(OnlineError::Quota {
                provider: Provider::Subdl,
                resets: None,
                signed_in: false,
            });
        }
        if !status.is_success() {
            // Errors come as {"error": "...", "message": "..."}.
            let body: serde_json::Value = response.json().await.unwrap_or_default();
            let code = body["error"].as_str().unwrap_or_default();
            if code.contains("limit") || code.contains("quota") {
                return Err(OnlineError::Quota {
                    provider: Provider::Subdl,
                    resets: None,
                    signed_in: false,
                });
            }
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(OnlineError::Account(format!(
                    "SubDL refused the download ({}); check the API key",
                    if code.is_empty() {
                        status.as_str()
                    } else {
                        code
                    }
                )));
            }
            return Err(OnlineError::Other(anyhow::anyhow!(
                "SubDL download failed ({status}): {code}"
            )));
        }
        // Single files say their name, and so their format.
        let named_extension = response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit_once('.'))
            .map(|(_, ext)| {
                ext.trim_matches(|c: char| !c.is_ascii_alphanumeric())
                    .to_ascii_lowercase()
            })
            .filter(|ext| EXTENSIONS.contains(&ext.as_str()));
        let data = response.bytes().await.context("downloading from SubDL")?;
        if !archive::is_zip(&data) {
            return Ok((
                data.to_vec(),
                named_extension.unwrap_or_else(|| "srt".into()),
            ));
        }
        let entries = archive::entries(&data)?;
        let extension = |name: &str| {
            name.rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .filter(|ext| EXTENSIONS.contains(&ext.as_str()))
        };
        let episode_tag = match (query.season, query.episode_number) {
            (Some(s), Some(e)) if query.episode => Some(format!("s{s:02}e{e:02}")),
            _ => None,
        };
        let entry = entries
            .iter()
            .filter(|e| !e.name.ends_with('/') && extension(&e.name).is_some())
            .min_by_key(|e| {
                let lower = e.name.to_lowercase();
                let wrong_episode = episode_tag.as_ref().is_some_and(|tag| !lower.contains(tag));
                let rank = EXTENSIONS
                    .iter()
                    .position(|ext| extension(&e.name).as_deref() == Some(ext));
                (wrong_episode, rank)
            })
            .ok_or_else(|| OnlineError::Other(anyhow::anyhow!("no subtitle in the archive")))?;
        let bytes = archive::read(&data, entry)?;
        Ok((
            bytes,
            extension(&entry.name).unwrap_or_else(|| "srt".into()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_http;

    async fn search_error(api_url: &str) -> String {
        let http = reqwest::Client::new();
        let client = Client {
            http: &http,
            api_url,
            download_url: api_url,
            api_key: "subdl-secret-key",
        };
        let query = Query {
            title: "Made Up Film".into(),
            language: "eng".into(),
            ..Default::default()
        };
        let err = client.search(&query).await.unwrap_err();
        format!("{err:#}")
    }

    #[tokio::test]
    async fn keeps_the_api_key_out_of_errors() {
        let unreachable = search_error(&test_http::unreachable().await).await;
        assert!(unreachable.contains("searching SubDL"), "{unreachable}");
        let garbled = search_error(&test_http::garbled().await).await;
        assert!(garbled.contains("reading SubDL results"), "{garbled}");
        for message in [unreachable, garbled] {
            assert!(!message.contains("subdl-secret-key"), "{message}");
        }
    }

    #[test]
    fn keeps_the_api_key_out_of_ids() {
        assert_eq!(
            download_path(Some("/subtitle/1136761-2468929.zip?api_key=subdl_secret")).as_deref(),
            Some("/subtitle/1136761-2468929.zip")
        );
        assert_eq!(
            download_path(Some("/subtitle/ygRWjdUw8Q/8d1hKnnf7O?api_key=x")).as_deref(),
            Some("/subtitle/ygRWjdUw8Q/8d1hKnnf7O")
        );
        assert_eq!(download_path(Some("https://evil.example/x")), None);
        assert_eq!(download_path(None), None);
    }

    #[test]
    fn accepts_only_subtitle_paths() {
        assert!(valid_id("/subtitle/3197651-3213944.zip"));
        assert!(valid_id("/subtitle/parent_n_id/file123"));
        assert!(!valid_id("/subtitle/../etc/passwd"));
        assert!(!valid_id("https://evil.example/subtitle/1.zip"));
        assert!(!valid_id("/subtitle/a/b/c"));
        assert!(!valid_id("/subtitle/"));
    }
}
