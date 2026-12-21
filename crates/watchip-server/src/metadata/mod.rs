//! Matching library items to TMDB and storing their metadata.

pub mod images;
pub mod tmdb;

use futures::StreamExt;

use crate::db::items::{self, Item, ItemKind, ItemMetadata, MetadataStatus};
use crate::db::settings;
use crate::state::AppState;
use tmdb::{TmdbClient, TmdbError, non_empty, year_of};

const MATCH_CONCURRENCY: usize = 4;

/// The configured TMDB client, if an API key is set.
pub async fn client(state: &AppState) -> anyhow::Result<Option<TmdbClient>> {
    let key = match state
        .config
        .metadata
        .tmdb_api_key
        .clone()
        .filter(|k| !k.trim().is_empty())
    {
        Some(key) => Some(key),
        None => settings::get(&state.db, settings::TMDB_API_KEY).await?,
    };
    let Some(key) = key else {
        return Ok(None);
    };
    let language = settings::get(&state.db, settings::METADATA_LANGUAGE)
        .await?
        .unwrap_or_else(|| state.config.metadata.language.clone());
    Ok(Some(TmdbClient::new(
        state.http.clone(),
        &state.config.metadata.tmdb_api_url,
        &key,
        &language,
    )))
}

/// Matches every pending item in a library. Does nothing without an API key.
pub async fn refresh_library(state: &AppState, library_id: i64) -> anyhow::Result<()> {
    let Some(tmdb) = client(state).await? else {
        tracing::info!("no TMDB API key set; skipping metadata for library {library_id}");
        return Ok(());
    };

    let pending = items::pending_metadata(&state.db, library_id).await?;
    if !pending.is_empty() {
        tracing::info!("matching {} items in library {library_id}", pending.len());
    }
    let mut results = futures::stream::iter(pending)
        .map(|item| {
            let tmdb = tmdb.clone();
            async move {
                let outcome = match item.kind {
                    ItemKind::Movie => match_movie(state, &tmdb, &item).await,
                    ItemKind::Show => match_show(state, &tmdb, &item).await,
                    _ => Ok(()),
                };
                (item, outcome)
            }
        })
        .buffer_unordered(MATCH_CONCURRENCY);
    while let Some((item, outcome)) = results.next().await {
        match outcome {
            Ok(()) => {}
            Err(TmdbError::InvalidKey) => {
                tracing::warn!("TMDB rejected the API key; stopping metadata refresh");
                return Ok(());
            }
            Err(err) => {
                tracing::warn!("metadata lookup failed for {:?}: {err:#}", item.title);
                items::set_metadata_status(&state.db, item.id, MetadataStatus::Error).await?;
            }
        }
    }
    drop(results);

    // New seasons or episodes of shows that were already matched.
    for show in items::shows_with_pending_children(&state.db, library_id).await? {
        if let Some(tmdb_id) = show.tmdb_id {
            if let Err(err) = update_seasons(state, &tmdb, &show, tmdb_id).await {
                tracing::warn!("updating seasons of {:?} failed: {err:#}", show.title);
            }
        }
    }
    Ok(())
}

async fn match_movie(state: &AppState, tmdb: &TmdbClient, item: &Item) -> Result<(), TmdbError> {
    let id = match item.tmdb_id {
        Some(id) => Some(id),
        None => {
            let mut results = tmdb.search_movie(&item.title, item.year).await?;
            if results.is_empty() && item.year.is_some() {
                results = tmdb.search_movie(&item.title, None).await?;
            }
            best_movie(&results, item.year)
        }
    };
    let details = match id {
        Some(id) => tmdb.movie(id).await?,
        None => None,
    };
    let Some(details) = details else {
        items::set_metadata_status(&state.db, item.id, MetadataStatus::Unmatched).await?;
        return Ok(());
    };
    let meta = ItemMetadata {
        title: non_empty(details.title),
        original_title: non_empty(details.original_title),
        year: year_of(details.release_date.as_deref()),
        overview: non_empty(details.overview),
        tagline: non_empty(details.tagline),
        genres: details.genres.into_iter().map(|g| g.name).collect(),
        rating: details.vote_average.filter(|r| *r > 0.0),
        runtime_minutes: details.runtime.filter(|r| *r > 0),
        release_date: non_empty(details.release_date),
        poster_path: details.poster_path,
        backdrop_path: details.backdrop_path,
        still_path: None,
        tmdb_id: Some(details.id),
        imdb_id: non_empty(details.imdb_id),
    };
    items::apply_metadata(&state.db, item.id, &meta, MetadataStatus::Matched).await?;
    Ok(())
}

async fn match_show(state: &AppState, tmdb: &TmdbClient, item: &Item) -> Result<(), TmdbError> {
    let id = match item.tmdb_id {
        Some(id) => Some(id),
        None => {
            let mut results = tmdb.search_tv(&item.title, item.year).await?;
            if results.is_empty() && item.year.is_some() {
                results = tmdb.search_tv(&item.title, None).await?;
            }
            best_show(&results, item.year)
        }
    };
    let details = match id {
        Some(id) => tmdb.tv(id).await?,
        None => None,
    };
    let Some(details) = details else {
        items::set_metadata_status(&state.db, item.id, MetadataStatus::Unmatched).await?;
        return Ok(());
    };
    let tmdb_id = details.id;
    let meta = ItemMetadata {
        title: non_empty(details.name),
        original_title: non_empty(details.original_name),
        year: year_of(details.first_air_date.as_deref()),
        overview: non_empty(details.overview),
        tagline: non_empty(details.tagline),
        genres: details.genres.into_iter().map(|g| g.name).collect(),
        rating: details.vote_average.filter(|r| *r > 0.0),
        runtime_minutes: details.episode_run_time.first().copied().filter(|r| *r > 0),
        release_date: non_empty(details.first_air_date),
        poster_path: details.poster_path,
        backdrop_path: details.backdrop_path,
        still_path: None,
        tmdb_id: Some(tmdb_id),
        imdb_id: None,
    };
    items::apply_metadata(&state.db, item.id, &meta, MetadataStatus::Matched).await?;
    update_seasons(state, tmdb, item, tmdb_id).await
}

/// Fetches every local season of a show and fills in seasons and episodes.
async fn update_seasons(
    state: &AppState,
    tmdb: &TmdbClient,
    show: &Item,
    tmdb_id: i64,
) -> Result<(), TmdbError> {
    for season in items::children(&state.db, show.id).await? {
        let Some(number) = season.season_number else {
            continue;
        };
        let episodes = items::children(&state.db, season.id).await?;
        let Some(details) = tmdb.season(tmdb_id, number).await? else {
            items::set_metadata_status(&state.db, season.id, MetadataStatus::Unmatched).await?;
            for episode in &episodes {
                items::set_metadata_status(&state.db, episode.id, MetadataStatus::Unmatched)
                    .await?;
            }
            continue;
        };
        let season_meta = ItemMetadata {
            title: non_empty(details.name.clone()),
            year: year_of(details.air_date.as_deref()),
            overview: non_empty(details.overview.clone()),
            release_date: non_empty(details.air_date.clone()),
            poster_path: details.poster_path.clone(),
            ..Default::default()
        };
        if season.metadata_status != MetadataStatus::Locked {
            items::apply_metadata(&state.db, season.id, &season_meta, MetadataStatus::Matched)
                .await?;
        }
        for episode in episodes {
            if episode.metadata_status == MetadataStatus::Locked {
                continue;
            }
            let found = details
                .episodes
                .iter()
                .find(|e| Some(e.episode_number) == episode.episode_number);
            match found {
                Some(e) => {
                    let meta = ItemMetadata {
                        title: non_empty(e.name.clone()),
                        year: year_of(e.air_date.as_deref()),
                        overview: non_empty(e.overview.clone()),
                        rating: e.vote_average.filter(|r| *r > 0.0),
                        runtime_minutes: e.runtime.filter(|r| *r > 0),
                        release_date: non_empty(e.air_date.clone()),
                        still_path: e.still_path.clone(),
                        ..Default::default()
                    };
                    items::apply_metadata(&state.db, episode.id, &meta, MetadataStatus::Matched)
                        .await?;
                }
                None => {
                    items::set_metadata_status(&state.db, episode.id, MetadataStatus::Unmatched)
                        .await?;
                }
            }
        }
    }
    Ok(())
}

/// Picks the search result whose year matches, else the first result.
fn best_movie(results: &[tmdb::MovieResult], year: Option<i64>) -> Option<i64> {
    pick_by_year(
        results
            .iter()
            .map(|r| (r.id, year_of(r.release_date.as_deref()))),
        year,
    )
}

fn best_show(results: &[tmdb::TvResult], year: Option<i64>) -> Option<i64> {
    pick_by_year(
        results
            .iter()
            .map(|r| (r.id, year_of(r.first_air_date.as_deref()))),
        year,
    )
}

fn pick_by_year(
    candidates: impl Iterator<Item = (i64, Option<i64>)>,
    year: Option<i64>,
) -> Option<i64> {
    let candidates: Vec<(i64, Option<i64>)> = candidates.collect();
    if let Some(year) = year {
        for tolerance in [0, 1] {
            if let Some((id, _)) = candidates
                .iter()
                .find(|(_, y)| y.is_some_and(|y| (y - year).abs() <= tolerance))
            {
                return Some(*id);
            }
        }
    }
    candidates.first().map(|(id, _)| *id)
}

impl From<sqlx::Error> for TmdbError {
    fn from(err: sqlx::Error) -> Self {
        TmdbError::Other(err.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_results_from_the_right_year() {
        let candidates = vec![(1, Some(2019)), (2, Some(1982)), (3, Some(1983))];
        assert_eq!(
            pick_by_year(candidates.clone().into_iter(), Some(1982)),
            Some(2)
        );
        assert_eq!(
            pick_by_year(candidates.clone().into_iter(), Some(1984)),
            Some(3)
        );
        assert_eq!(
            pick_by_year(candidates.clone().into_iter(), Some(2000)),
            Some(1)
        );
        assert_eq!(pick_by_year(candidates.into_iter(), None), Some(1));
        assert_eq!(pick_by_year(std::iter::empty(), Some(1)), None);
    }
}
