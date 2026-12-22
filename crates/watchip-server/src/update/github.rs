//! Finding the newest release on GitHub.

use std::time::Duration;

use semver::Version;
use serde::Deserialize;

/// Release notes longer than this are cut; the full notes are on GitHub.
const MAX_NOTES: usize = 20_000;

/// A published release of Watchip.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: Version,
    pub name: String,
    pub notes: String,
    /// The release's page on GitHub.
    pub url: String,
    /// Unix seconds.
    pub published_at: Option<i64>,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    html_url: String,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// The repository that releases come from, e.g. `FilipW99/Watchip-Server`,
/// taken from the `repository` field in Cargo.toml so forks follow their
/// own releases.
pub fn repository() -> &'static str {
    env!("CARGO_PKG_REPOSITORY")
        .trim_end_matches('/')
        .trim_start_matches("https://github.com/")
}

/// The newest release, including pre-releases when asked. Drafts and tags
/// that aren't `v` followed by a version are ignored.
pub async fn newest_release(
    http: &reqwest::Client,
    api_url: &str,
    include_prereleases: bool,
) -> Result<Option<Release>, String> {
    let url = format!(
        "{}/repos/{}/releases?per_page=30",
        api_url.trim_end_matches('/'),
        repository()
    );
    let response = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|err| format!("couldn't reach GitHub: {}", without_url(&err)))?;
    let status = response.status();
    if status.as_u16() == 429
        || (status.as_u16() == 403
            && response
                .headers()
                .get("x-ratelimit-remaining")
                .is_some_and(|v| v == "0"))
    {
        return Err(
            "GitHub is limiting how often this address can check for updates; Watchip tries \
             again later"
                .into(),
        );
    }
    if !status.is_success() {
        return Err(format!("GitHub answered {status} when asked for releases"));
    }
    let releases: Vec<ApiRelease> = response
        .json()
        .await
        .map_err(|err| format!("couldn't read GitHub's list of releases: {err}"))?;
    Ok(pick_newest(releases, include_prereleases))
}

fn pick_newest(releases: Vec<ApiRelease>, include_prereleases: bool) -> Option<Release> {
    releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            let prerelease = r.prerelease || !version.pre.is_empty();
            if prerelease && !include_prereleases {
                return None;
            }
            let mut notes = r.body.unwrap_or_default().replace("\r\n", "\n");
            if notes.len() > MAX_NOTES {
                let mut end = MAX_NOTES;
                while !notes.is_char_boundary(end) {
                    end -= 1;
                }
                notes.truncate(end);
                notes.push_str("\n…");
            }
            Some(Release {
                name: r
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("Watchip {version}")),
                notes,
                url: r.html_url,
                published_at: r
                    .published_at
                    .and_then(|t| humantime::parse_rfc3339(&t).ok())
                    .map(crate::util::unix_secs),
                prerelease,
                assets: r.assets,
                version,
            })
        })
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// reqwest errors name the URL, which only repeats what the user can't act on.
fn without_url(err: &reqwest::Error) -> String {
    let mut message = err.to_string();
    if let Some(url) = err.url() {
        message = message.replace(&format!(" for url ({url})"), "");
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool, draft: bool) -> ApiRelease {
        ApiRelease {
            tag_name: tag.into(),
            name: None,
            body: Some("### Added\r\n- Things".into()),
            draft,
            prerelease,
            html_url: format!("https://github.com/x/y/releases/tag/{tag}"),
            published_at: Some("2026-12-22T19:05:31Z".into()),
            assets: vec![],
        }
    }

    fn releases() -> Vec<ApiRelease> {
        vec![
            release("v0.3.0", false, true),
            release("v0.2.0-beta.1", true, false),
            release("v0.1.10", false, false),
            release("v0.1.9", false, false),
            release("nightly", true, false),
        ]
    }

    #[test]
    fn picks_the_newest_stable_release() {
        let newest = pick_newest(releases(), false).unwrap();
        assert_eq!(newest.version, Version::new(0, 1, 10));
        assert_eq!(newest.name, "Watchip 0.1.10");
        assert_eq!(newest.notes, "### Added\n- Things");
        assert_eq!(newest.published_at, Some(1_797_966_331));
        assert!(!newest.prerelease);
    }

    #[test]
    fn picks_prereleases_when_asked() {
        let newest = pick_newest(releases(), true).unwrap();
        assert_eq!(newest.version.to_string(), "0.2.0-beta.1");
        assert!(newest.prerelease);
        assert!(pick_newest(vec![release("v1.0.0", true, true)], true).is_none());
    }

    #[test]
    fn repository_comes_from_cargo_toml() {
        let repo = repository();
        assert_eq!(repo.split('/').count(), 2, "{repo}");
    }
}
