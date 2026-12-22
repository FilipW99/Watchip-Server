//! OpenSubtitles.com REST API client.
//!
//! Each Watchip build uses one API key (theirs to issue, one per
//! application); the server owner signs in with their own OpenSubtitles
//! account, and downloads count against that account's daily allowance (20
//! for free accounts). Without an account, 5 downloads a day per IP address
//! work. Searching is not limited, apart from 5 requests a second.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Context;
use reqwest::{StatusCode, header};
use serde::Deserialize;
use tokio::sync::Mutex;

use super::{Candidate, OnlineError, Provider, Query};
use crate::media::language;
use crate::util::now;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Tokens last 24 hours; renew a little earlier.
const TOKEN_LIFETIME_SECS: i64 = 23 * 60 * 60;
const DEFAULT_HOST: &str = "api.opensubtitles.com";

/// A signed-in user's token, kept between requests.
#[derive(Debug, Clone)]
pub struct Login {
    username: String,
    password: String,
    token: String,
    /// The API root to use from now on (VIP users get their own host).
    api_url: String,
    expires_at: i64,
    pub allowed_downloads: Option<i64>,
}

/// Remembers the login between requests, and a rejected login so the same
/// wrong password isn't sent again and again.
#[derive(Debug, Default)]
pub struct LoginCache {
    login: Option<Login>,
    rejected: Option<(String, String)>,
}

impl LoginCache {
    /// What the settings page shows about the account.
    pub fn status(&self, username: &str) -> Option<String> {
        if self
            .rejected
            .as_ref()
            .is_some_and(|(user, _)| user == username)
        {
            return Some("OpenSubtitles rejected the username or password".into());
        }
        let login = self.login.as_ref().filter(|l| l.username == username)?;
        Some(match login.allowed_downloads {
            Some(count) => format!("Signed in, {count} downloads a day"),
            None => "Signed in".into(),
        })
    }
}

pub struct Client<'a> {
    pub http: &'a reqwest::Client,
    pub api_url: &'a str,
    pub api_key: &'a str,
    pub credentials: Option<(&'a str, &'a str)>,
    pub cache: &'a Mutex<LoginCache>,
}

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
    base_url: Option<String>,
    user: Option<LoginUser>,
}

#[derive(Deserialize)]
struct LoginUser {
    allowed_downloads: Option<i64>,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    data: Vec<Datum>,
}

#[derive(Deserialize)]
struct Datum {
    attributes: Attributes,
}

#[derive(Deserialize)]
struct Attributes {
    language: Option<String>,
    #[serde(default)]
    hearing_impaired: bool,
    #[serde(default)]
    foreign_parts_only: bool,
    #[serde(default)]
    machine_translated: bool,
    release: Option<String>,
    download_count: Option<i64>,
    #[serde(default)]
    moviehash_match: bool,
    #[serde(default)]
    files: Vec<File>,
    feature_details: Option<FeatureDetails>,
}

/// What a subtitle was made for.
#[derive(Debug, Default, Deserialize)]
struct FeatureDetails {
    imdb_id: Option<i64>,
    tmdb_id: Option<i64>,
    season_number: Option<i64>,
    episode_number: Option<i64>,
    parent_tmdb_id: Option<i64>,
}

/// Whether a result was made for what's searched for, as far as its
/// details tell. Results for another episode or film come back too: those
/// another user tied to this file's hash, for one, which then rank first.
fn made_for(query: &Query, details: &FeatureDetails) -> bool {
    let differs = |wanted: Option<i64>, found: Option<i64>| matches!((wanted, found), (Some(a), Some(b)) if a != b);
    if query.episode {
        !(differs(query.season, details.season_number)
            || differs(query.episode_number, details.episode_number)
            || differs(query.show_tmdb_id, details.parent_tmdb_id))
    } else {
        !(differs(query.imdb_id, details.imdb_id) || differs(query.tmdb_id, details.tmdb_id))
    }
}

#[derive(Deserialize)]
struct File {
    file_id: i64,
}

#[derive(Deserialize)]
struct DownloadResponse {
    link: Option<String>,
    message: Option<String>,
    reset_time_utc: Option<String>,
}

/// The language list OpenSubtitles expects for a language.
fn search_languages(code: &str) -> Option<String> {
    match code {
        "por" => Some("pt-br,pt-pt".into()),
        "chi" => Some("zh-cn,zh-tw".into()),
        other => language::to_short(other).map(str::to_string),
    }
}

impl Client<'_> {
    fn user_agent() -> String {
        format!("Watchip v{}", crate::VERSION)
    }

    fn request(&self, method: reqwest::Method, url: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, url)
            .timeout(REQUEST_TIMEOUT)
            .header("Api-Key", self.api_key)
            .header(header::USER_AGENT, Self::user_agent())
            .header(header::ACCEPT, "application/json")
    }

    /// Signs in (or reuses the token) when credentials are set.
    async fn login(&self) -> Result<Option<Login>, OnlineError> {
        let Some((username, password)) = self.credentials else {
            return Ok(None);
        };
        let mut cache = self.cache.lock().await;
        if let Some(login) = &cache.login
            && login.username == username
            && login.password == password
            && login.expires_at > now()
        {
            return Ok(Some(login.clone()));
        }
        if cache
            .rejected
            .as_ref()
            .is_some_and(|(u, p)| u == username && p == password)
        {
            return Err(OnlineError::Account(
                "OpenSubtitles rejected the username or password".into(),
            ));
        }
        let response = self
            .request(reqwest::Method::POST, &format!("{}/login", self.api_url))
            .json(&serde_json::json!({ "username": username, "password": password }))
            .send()
            .await
            .context("signing in to OpenSubtitles")?;
        if matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            cache.login = None;
            cache.rejected = Some((username.to_string(), password.to_string()));
            return Err(OnlineError::Account(
                "OpenSubtitles rejected the username or password".into(),
            ));
        }
        let response = response
            .error_for_status()
            .context("signing in to OpenSubtitles")?;
        let body: LoginResponse = response
            .json()
            .await
            .context("reading the OpenSubtitles sign-in response")?;
        // VIP accounts are sent to their own host. Tests point the client at
        // a local server, which keeps its address.
        let api_url = match body.base_url.as_deref() {
            Some(host)
                if self.api_url.contains(DEFAULT_HOST)
                    && host != DEFAULT_HOST
                    && host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') =>
            {
                format!("https://{host}/api/v1")
            }
            _ => self.api_url.to_string(),
        };
        let login = Login {
            username: username.to_string(),
            password: password.to_string(),
            token: body.token,
            api_url,
            expires_at: now() + TOKEN_LIFETIME_SECS,
            allowed_downloads: body.user.and_then(|u| u.allowed_downloads),
        };
        cache.login = Some(login.clone());
        cache.rejected = None;
        Ok(Some(login))
    }

    /// Signs in again now, for checking new credentials.
    pub async fn verify(&self) -> Result<Option<i64>, OnlineError> {
        self.cache.lock().await.login = None;
        Ok(self.login().await?.and_then(|l| l.allowed_downloads))
    }

    pub async fn search(&self, query: &Query) -> Result<Vec<Candidate>, OnlineError> {
        let Some(languages) = search_languages(&query.language) else {
            return Ok(Vec::new());
        };
        let login = self.login().await?;
        let api_url = login.as_ref().map_or(self.api_url, |l| l.api_url.as_str());

        // Sorted, lowercase parameters avoid a redirect (their advice).
        let mut params: BTreeMap<&str, String> = BTreeMap::new();
        params.insert("languages", languages);
        if let Some(hash) = &query.moviehash {
            params.insert("moviehash", hash.clone());
        }
        if query.episode {
            params.insert("type", "episode".into());
            if let (Some(season), Some(episode)) = (query.season, query.episode_number) {
                params.insert("season_number", season.to_string());
                params.insert("episode_number", episode.to_string());
            }
            match query.show_tmdb_id {
                Some(id) => {
                    params.insert("parent_tmdb_id", id.to_string());
                }
                None => {
                    params.insert("query", query.title.to_lowercase());
                }
            }
        } else {
            params.insert("type", "movie".into());
            match (query.imdb_id, query.tmdb_id) {
                (Some(id), _) => {
                    params.insert("imdb_id", id.to_string());
                }
                (None, Some(id)) => {
                    params.insert("tmdb_id", id.to_string());
                }
                (None, None) => {
                    params.insert("query", query.title.to_lowercase());
                    if let Some(year) = query.year {
                        params.insert("year", year.to_string());
                    }
                }
            }
        }

        let mut request = self
            .request(reqwest::Method::GET, &format!("{api_url}/subtitles"))
            .query(&params.into_iter().collect::<Vec<_>>());
        if let Some(login) = &login {
            request = request.bearer_auth(&login.token);
        }
        let response = request.send().await.context("searching OpenSubtitles")?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(OnlineError::Busy);
        }
        let body: SearchResponse = response
            .error_for_status()
            .context("searching OpenSubtitles")?
            .json()
            .await
            .context("reading OpenSubtitles results")?;

        Ok(body
            .data
            .into_iter()
            .filter_map(|datum| {
                let a = datum.attributes;
                // Subtitles split over several CDs don't fit one video file.
                let [file] = a.files.as_slice() else {
                    return None;
                };
                if let Some(details) = &a.feature_details
                    && !made_for(query, details)
                {
                    return None;
                }
                let language = a.language.as_deref().and_then(language::normalize)?;
                (language == query.language).then(|| Candidate {
                    provider: Provider::OpenSubtitles,
                    id: file.file_id.to_string(),
                    language,
                    release: a.release.filter(|r| !r.trim().is_empty()),
                    hearing_impaired: a.hearing_impaired,
                    forced: a.foreign_parts_only,
                    hash_match: a.moviehash_match,
                    machine_translated: a.machine_translated,
                    downloads: a.download_count,
                    score: 0,
                })
            })
            .collect())
    }

    /// Downloads a subtitle (always SRT in UTF-8 from this site).
    pub async fn download(&self, file_id: &str) -> Result<Vec<u8>, OnlineError> {
        let file_id: i64 = file_id
            .parse()
            .map_err(|_| OnlineError::Other(anyhow::anyhow!("invalid OpenSubtitles file id")))?;
        let login = self.login().await?;
        let api_url = login.as_ref().map_or(self.api_url, |l| l.api_url.as_str());
        let mut request = self
            .request(reqwest::Method::POST, &format!("{api_url}/download"))
            .json(&serde_json::json!({ "file_id": file_id }));
        if let Some(login) = &login {
            request = request.bearer_auth(&login.token);
        }
        let response = request
            .send()
            .await
            .context("downloading from OpenSubtitles")?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            // An expired token; sign in again next time.
            self.cache.lock().await.login = None;
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(OnlineError::Busy);
        }
        let body: DownloadResponse = response.json().await.unwrap_or(DownloadResponse {
            link: None,
            message: None,
            reset_time_utc: None,
        });
        let link = match (status, body.link) {
            (StatusCode::OK, Some(link)) => link,
            // 406: the daily allowance is used up.
            (StatusCode::NOT_ACCEPTABLE, _) => {
                return Err(OnlineError::Quota {
                    provider: Provider::OpenSubtitles,
                    resets: body.reset_time_utc,
                    signed_in: login.is_some(),
                });
            }
            _ => {
                return Err(OnlineError::Other(anyhow::anyhow!(
                    "OpenSubtitles refused the download ({status}): {}",
                    body.message.unwrap_or_default()
                )));
            }
        };
        let file = self
            .http
            .get(&link)
            .timeout(REQUEST_TIMEOUT)
            .header(header::USER_AGENT, Self::user_agent())
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .context("fetching the subtitle file")?
            .bytes()
            .await
            .context("fetching the subtitle file")?;
        Ok(file.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_results_for_something_else() {
        let episode = Query {
            episode: true,
            title: "House of Cards".into(),
            year: None,
            imdb_id: None,
            tmdb_id: None,
            show_tmdb_id: Some(1425),
            season: Some(1),
            episode_number: Some(1),
            moviehash: None,
            file_name: "House of Cards - S01E01.mkv".into(),
            language: "eng".into(),
        };
        let details = |season, episode, show| FeatureDetails {
            season_number: Some(season),
            episode_number: Some(episode),
            parent_tmdb_id: Some(show),
            ..Default::default()
        };
        assert!(made_for(&episode, &details(1, 1, 1425)));
        assert!(!made_for(&episode, &details(1, 4, 1425)));
        assert!(!made_for(&episode, &details(2, 1, 1425)));
        assert!(!made_for(&episode, &details(1, 1, 999)));
        // Details that aren't given don't count against a result.
        assert!(made_for(&episode, &FeatureDetails::default()));

        let movie = Query {
            episode: false,
            imdb_id: Some(2084970),
            tmdb_id: None,
            show_tmdb_id: None,
            season: None,
            episode_number: None,
            ..episode
        };
        let film = |imdb_id| FeatureDetails {
            imdb_id: Some(imdb_id),
            tmdb_id: Some(205596),
            ..Default::default()
        };
        assert!(made_for(&movie, &film(2084970)));
        assert!(!made_for(&movie, &film(1234567)));
    }

    #[test]
    fn maps_languages() {
        assert_eq!(search_languages("swe").as_deref(), Some("sv"));
        assert_eq!(search_languages("por").as_deref(), Some("pt-br,pt-pt"));
        assert_eq!(search_languages("khm"), None);
    }
}
