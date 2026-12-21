//! A local cache of TMDB artwork, so clients load images from Watchip
//! instead of the internet and posters keep working offline.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};

use crate::state::AppState;

/// TMDB image sizes clients may request.
pub const ALLOWED_SIZES: &[&str] = &[
    "w92", "w154", "w185", "w300", "w342", "w500", "w780", "w1280", "original",
];

/// Checks that a requested image name is a plain TMDB file name, so it can
/// never reach outside the cache directory.
pub fn valid_file_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 64
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && matches!(ext, "jpg" | "jpeg" | "png" | "svg" | "webp")
}

/// Returns the cached image file, downloading it first if needed.
pub async fn cached_image(state: &AppState, size: &str, file: &str) -> anyhow::Result<PathBuf> {
    if !ALLOWED_SIZES.contains(&size) || !valid_file_name(file) {
        bail!("invalid image request");
    }
    let dir = state.paths.image_cache.join(size);
    let path = dir.join(file);
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(path);
    }

    let url = format!(
        "{}/{size}/{file}",
        state.config.metadata.tmdb_image_url.trim_end_matches('/')
    );
    let response = state
        .http
        .get(&url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .context("downloading image")?
        .error_for_status()
        .context("downloading image")?;
    let bytes = response.bytes().await.context("downloading image")?;

    tokio::fs::create_dir_all(&dir).await?;
    // Write to a temporary name first so a half-written file is never served.
    let tmp = dir.join(format!(".{file}.{}.tmp", crate::util::random_id(4)));
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, &path).await?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_image_names() {
        assert!(valid_file_name("kqjL17yufvn9OVLyXYpvtyrFfak.jpg"));
        assert!(valid_file_name("a-b_c.png"));
        assert!(!valid_file_name("../etc/passwd"));
        assert!(!valid_file_name("a/b.jpg"));
        assert!(!valid_file_name("noext"));
        assert!(!valid_file_name(".jpg"));
        assert!(!valid_file_name("x.exe"));
    }
}
