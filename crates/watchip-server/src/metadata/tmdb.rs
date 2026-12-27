//! A small client for The Movie Database (TMDB) API v3.
//!
//! Watchip uses the TMDB API but is not endorsed or certified by TMDB.

use std::time::Duration;

use anyhow::{Context, bail};
use reqwest::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;

#[derive(Clone)]
pub struct TmdbClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    language: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TmdbError {
    #[error("the TMDB API key was rejected")]
    InvalidKey,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchResults<T> {
    #[serde(default = "Vec::new")]
    pub results: Vec<T>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MovieResult {
    pub id: i64,
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub release_date: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub popularity: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TvResult {
    pub id: i64,
    pub name: Option<String>,
    pub original_name: Option<String>,
    pub first_air_date: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub popularity: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Genre {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MovieDetails {
    pub id: i64,
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    #[serde(default)]
    pub genres: Vec<Genre>,
    pub vote_average: Option<f64>,
    pub runtime: Option<i64>,
    pub release_date: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub imdb_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TvDetails {
    pub id: i64,
    pub name: Option<String>,
    pub original_name: Option<String>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    #[serde(default)]
    pub genres: Vec<Genre>,
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub episode_run_time: Vec<i64>,
    pub first_air_date: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub seasons: Vec<TvSeasonSummary>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TvSeasonSummary {
    pub season_number: i64,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub air_date: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SeasonDetails {
    pub season_number: i64,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub air_date: Option<String>,
    #[serde(default)]
    pub episodes: Vec<EpisodeDetails>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EpisodeDetails {
    pub episode_number: i64,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub still_path: Option<String>,
    pub air_date: Option<String>,
    pub runtime: Option<i64>,
    pub vote_average: Option<f64>,
}

impl TmdbClient {
    pub fn new(http: reqwest::Client, base_url: &str, api_key: &str, language: &str) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.trim().to_string(),
            language: language.to_string(),
        }
    }

    pub async fn search_movie(
        &self,
        query: &str,
        year: Option<i64>,
    ) -> Result<Vec<MovieResult>, TmdbError> {
        let mut params = vec![
            ("query", query.to_string()),
            ("include_adult", "false".into()),
        ];
        if let Some(year) = year {
            params.push(("year", year.to_string()));
        }
        let results: SearchResults<MovieResult> = self
            .get("/search/movie", &params)
            .await?
            .context("search returned not found")?;
        Ok(results.results)
    }

    pub async fn search_tv(
        &self,
        query: &str,
        year: Option<i64>,
    ) -> Result<Vec<TvResult>, TmdbError> {
        let mut params = vec![
            ("query", query.to_string()),
            ("include_adult", "false".into()),
        ];
        if let Some(year) = year {
            params.push(("first_air_date_year", year.to_string()));
        }
        let results: SearchResults<TvResult> = self
            .get("/search/tv", &params)
            .await?
            .context("search returned not found")?;
        Ok(results.results)
    }

    pub async fn movie(&self, id: i64) -> Result<Option<MovieDetails>, TmdbError> {
        self.get(&format!("/movie/{id}"), &[]).await
    }

    pub async fn tv(&self, id: i64) -> Result<Option<TvDetails>, TmdbError> {
        self.get(&format!("/tv/{id}"), &[]).await
    }

    pub async fn season(
        &self,
        tv_id: i64,
        season: i64,
    ) -> Result<Option<SeasonDetails>, TmdbError> {
        self.get(&format!("/tv/{tv_id}/season/{season}"), &[]).await
    }

    /// Checks that the key works.
    pub async fn verify(&self) -> Result<(), TmdbError> {
        let _: Option<serde_json::Value> = self.get("/configuration", &[]).await?;
        Ok(())
    }

    /// GETs a TMDB endpoint. `Ok(None)` means 404. Retries when rate limited.
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<Option<T>, TmdbError> {
        let url = format!("{}{}", self.base_url, path);
        // v4 "Read Access Tokens" are JWTs; v3 keys are short hex strings.
        let bearer = self.api_key.starts_with("eyJ");
        for attempt in 0..4 {
            let mut request = self
                .http
                .get(&url)
                .query(params)
                .query(&[("language", self.language.as_str())])
                .timeout(Duration::from_secs(20));
            request = if bearer {
                request.bearer_auth(&self.api_key)
            } else {
                request.query(&[("api_key", self.api_key.as_str())])
            };
            // v3 keys are in the address, which mustn't reach the log.
            let response = request
                .send()
                .await
                .map_err(reqwest::Error::without_url)
                .context("requesting TMDB")?;
            match response.status() {
                StatusCode::OK => {
                    let body = response
                        .json::<T>()
                        .await
                        .map_err(reqwest::Error::without_url)
                        .context("parsing TMDB response")?;
                    return Ok(Some(body));
                }
                StatusCode::NOT_FOUND => return Ok(None),
                StatusCode::UNAUTHORIZED => return Err(TmdbError::InvalidKey),
                StatusCode::TOO_MANY_REQUESTS => {
                    let wait = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(1 + attempt)
                        .min(10);
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                status if status.is_server_error() && attempt < 3 => {
                    tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))).await;
                }
                status => {
                    return Err(anyhow::anyhow!("TMDB returned {status} for {path}").into());
                }
            }
        }
        Err(anyhow::anyhow!("TMDB kept rate limiting requests for {path}").into())
    }
}

/// The year part of a TMDB date ("2021-10-22").
pub fn year_of(date: Option<&str>) -> Option<i64> {
    date.and_then(|d| d.get(..4)).and_then(|y| y.parse().ok())
}

/// Empty strings from TMDB become `None`.
pub fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

pub fn ensure_valid_key(key: &str) -> anyhow::Result<()> {
    if key.trim().is_empty() {
        bail!("the TMDB API key is empty");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_http;

    async fn search_error(base_url: &str) -> String {
        let client = TmdbClient::new(reqwest::Client::new(), base_url, "0123abcdkey", "en-US");
        let err = client.search_movie("Made Up Film", None).await.unwrap_err();
        format!("{err:#}")
    }

    #[tokio::test]
    async fn keeps_the_api_key_out_of_errors() {
        let unreachable = search_error(&test_http::unreachable().await).await;
        assert!(unreachable.contains("requesting TMDB"), "{unreachable}");
        let garbled = search_error(&test_http::garbled().await).await;
        assert!(garbled.contains("parsing TMDB response"), "{garbled}");
        for message in [unreachable, garbled] {
            assert!(!message.contains("0123abcdkey"), "{message}");
        }
    }
}
