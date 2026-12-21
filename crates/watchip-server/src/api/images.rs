//! Artwork served from the local TMDB image cache.
//!
//! Images aren't behind auth: `<img>` tags can't send tokens, and TMDB
//! artwork is public anyway. Requests are limited to valid TMDB names.

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::error::{ApiError, ApiResult};
use crate::metadata::images::{self, ALLOWED_SIZES, valid_file_name};
use crate::state::AppState;

pub async fn get(
    State(state): State<AppState>,
    Path((size, file)): Path<(String, String)>,
    request: Request,
) -> ApiResult<Response> {
    if !ALLOWED_SIZES.contains(&size.as_str()) || !valid_file_name(&file) {
        return Err(ApiError::NotFound);
    }
    let path = images::cached_image(&state, &size, &file)
        .await
        .map_err(|err| {
            tracing::debug!("image {size}/{file} unavailable: {err:#}");
            ApiError::NotFound
        })?;
    let mut response = ServeFile::new(path)
        .oneshot(request)
        .await
        .map_err(|err| anyhow::anyhow!("serving image: {err}"))?
        .map(Body::new);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    Ok(response)
}
