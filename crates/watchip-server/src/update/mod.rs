//! Updates from GitHub releases.
//!
//! Watchip asks GitHub twice a day for the newest release and shows it to
//! admins under Settings → Updates. What happens next depends on how it was
//! installed ([`Installation`]):
//!
//! - **Unpacked from a release archive**: Watchip downloads the new archive,
//!   checks it against the release's `SHA256SUMS.txt`, whose signature must
//!   match a key built into Watchip ([`verify`]), checks that the new program
//!   runs, backs up the database, swaps its own files (keeping the old ones
//!   as `watchip-previous` and `web-previous`) and restarts. Admins start
//!   this with a button, or let it happen by itself: a day after the release
//!   is published, when nobody is watching.
//! - **The Docker image**: a container can't replace its own image, so admins
//!   are shown the commands that pull the new one.
//! - **Built from source**, or **installed by a package manager**: a notice
//!   only.

mod github;
mod install;
pub mod restart;
mod verify;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use minisign_verify::PublicKey;
use semver::Version;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::config::UpdatesConfig;
use crate::db::settings::{
    self as store, UPDATE_AUTOMATIC, UPDATE_CHECK, UPDATE_LAST, UPDATE_PRERELEASES,
};
use crate::shutdown::Outcome;
use crate::state::AppState;
use crate::util::now;

pub use github::{Asset, Release};
pub use install::{
    ArchiveLayout, Install, Installation, InstallationKind, install, release_target, unpack,
};
pub use verify::{release_keys, trusted_comment};

/// How often GitHub is asked for new releases.
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);
/// Automatic installs wait this long after a release is published, so a
/// broken release can be withdrawn before most servers have installed it.
pub const AUTOMATIC_DELAY_SECS: i64 = 24 * 60 * 60;
/// Nobody counts as watching once no stream has been used for this long.
const IDLE_SECS: i64 = 30 * 60;

/// Update checks and installs for this server.
pub struct Updater {
    current: Version,
    installation: Installation,
    keys: Vec<PublicKey>,
    api_url: String,
    /// False when the config file turns checks off.
    check_allowed: bool,
    state: Mutex<UpdaterState>,
    check_lock: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct UpdaterState {
    checking: bool,
    last_checked: Option<i64>,
    check_error: Option<String>,
    latest: Option<Release>,
    install: InstallState,
    /// An automatic install of this version failed; it isn't retried by
    /// itself.
    failed_automatic: Option<Version>,
}

/// Progress of an install.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum InstallState {
    #[default]
    Idle,
    Downloading {
        version: String,
        downloaded: u64,
        total: u64,
    },
    Installing {
        version: String,
    },
    Restarting {
        version: String,
    },
    Failed {
        version: String,
        error: String,
    },
}

impl InstallState {
    fn busy(&self) -> bool {
        matches!(
            self,
            Self::Downloading { .. } | Self::Installing { .. } | Self::Restarting { .. }
        )
    }
}

/// Update settings chosen in the web client.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateSettings {
    /// Ask GitHub for new releases.
    pub check: bool,
    /// Install new releases without asking (release downloads only).
    pub automatic: bool,
    /// Offer pre-releases too.
    pub prereleases: bool,
}

impl UpdateSettings {
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Self> {
        let flag = |value: Option<String>, default: bool| match value.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        };
        Ok(Self {
            check: flag(store::get(db, UPDATE_CHECK).await?, true),
            automatic: flag(store::get(db, UPDATE_AUTOMATIC).await?, true),
            prereleases: flag(store::get(db, UPDATE_PRERELEASES).await?, false),
        })
    }

    pub async fn save(&self, db: &SqlitePool) -> sqlx::Result<()> {
        let text = |b: bool| if b { "true" } else { "false" };
        store::set(db, UPDATE_CHECK, Some(text(self.check))).await?;
        store::set(db, UPDATE_AUTOMATIC, Some(text(self.automatic))).await?;
        store::set(db, UPDATE_PRERELEASES, Some(text(self.prereleases))).await
    }
}

/// The last update Watchip installed itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastUpdate {
    pub from: String,
    pub to: String,
    /// Unix seconds.
    pub at: i64,
}

impl LastUpdate {
    pub async fn load(db: &SqlitePool) -> sqlx::Result<Option<Self>> {
        Ok(store::get(db, UPDATE_LAST)
            .await?
            .and_then(|text| serde_json::from_str(&text).ok()))
    }
}

/// What the web client shows under Settings → Updates.
#[derive(Debug, Serialize)]
pub struct UpdateStatus {
    pub current_version: String,
    pub installation: InstallationKind,
    /// The package manager, for `package` installations.
    pub package: Option<String>,
    /// The image to pull, for the Docker image.
    pub docker_image: Option<String>,
    /// Whether Watchip can install updates itself.
    pub can_install: bool,
    /// Why a release download can't update itself here.
    pub cannot_install: Option<String>,
    pub settings: UpdateSettings,
    /// The config file turns checks off.
    pub check_disabled: bool,
    pub checking: bool,
    pub last_checked: Option<i64>,
    pub check_error: Option<String>,
    /// The newest release, even when it's the running version.
    pub latest: Option<ReleaseInfo>,
    pub update_available: bool,
    /// When an automatic install of `latest` may start (Unix seconds); it
    /// then waits until nobody is watching.
    pub automatic_after: Option<i64>,
    pub install: InstallState,
    /// Set right after Watchip updated itself to the running version.
    pub last_update: Option<LastUpdate>,
}

#[derive(Debug, Serialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub name: String,
    pub notes: String,
    pub url: String,
    pub published_at: Option<i64>,
    pub prerelease: bool,
}

impl Updater {
    /// The updater for the running program.
    pub fn detect(config: &UpdatesConfig, web_dir: Option<&std::path::Path>) -> Self {
        Self::new(
            config,
            Installation::detect(web_dir),
            release_keys(),
            Version::parse(crate::VERSION).expect("the package version is semver"),
        )
    }

    pub fn new(
        config: &UpdatesConfig,
        installation: Installation,
        keys: Vec<PublicKey>,
        current: Version,
    ) -> Self {
        Self {
            current,
            installation,
            keys,
            api_url: config.github_api_url.clone(),
            check_allowed: config.check,
            state: Mutex::default(),
            check_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn installation(&self) -> &Installation {
        &self.installation
    }

    /// The layout to install into, or why Watchip can't install updates.
    fn layout(&self) -> Result<&ArchiveLayout, Option<String>> {
        match &self.installation {
            Installation::Archive(Ok(_)) if self.keys.is_empty() => Err(Some(
                "this copy of Watchip was built without the key that proves a release is \
                 genuine"
                    .into(),
            )),
            Installation::Archive(Ok(layout)) => Ok(layout),
            Installation::Archive(Err(reason)) => Err(Some(reason.clone())),
            _ => Err(None),
        }
    }

    pub fn can_install(&self) -> bool {
        self.layout().is_ok()
    }

    pub fn check_allowed(&self) -> bool {
        self.check_allowed
    }

    /// Asks GitHub for the newest release. Errors are kept for the status.
    pub async fn check(&self, http: &reqwest::Client, include_prereleases: bool) {
        let _one_at_a_time = self.check_lock.lock().await;
        self.state.lock().unwrap().checking = true;
        let result = github::newest_release(http, &self.api_url, include_prereleases).await;
        let mut state = self.state.lock().unwrap();
        state.checking = false;
        state.last_checked = Some(now());
        match result {
            Ok(latest) => {
                if let Some(release) = &latest
                    && release.version > self.current
                    && state.latest.as_ref().map(|r| &r.version) != Some(&release.version)
                {
                    tracing::info!(
                        "Watchip {} is available (running {})",
                        release.version,
                        self.current
                    );
                }
                state.latest = latest;
                state.check_error = None;
            }
            Err(err) => {
                tracing::warn!("couldn't check for updates: {err}");
                state.check_error = Some(err);
            }
        }
    }

    /// The newest release, if it's newer than the running version.
    pub fn available(&self) -> Option<Release> {
        let state = self.state.lock().unwrap();
        state
            .latest
            .clone()
            .filter(|release| release.version > self.current)
    }

    pub fn status(
        &self,
        settings: UpdateSettings,
        last_update: Option<LastUpdate>,
    ) -> UpdateStatus {
        let state = self.state.lock().unwrap();
        let layout = self.layout();
        let update_available = state
            .latest
            .as_ref()
            .is_some_and(|r| r.version > self.current);
        let automatic_after = state
            .latest
            .as_ref()
            .filter(|_| update_available && settings.automatic && layout.is_ok())
            .and_then(|r| r.published_at)
            .map(|at| at + AUTOMATIC_DELAY_SECS);
        UpdateStatus {
            current_version: self.current.to_string(),
            installation: self.installation.kind(),
            package: match &self.installation {
                Installation::Package(name) => Some(name.clone()),
                _ => None,
            },
            docker_image: matches!(self.installation, Installation::Docker)
                .then(|| format!("ghcr.io/{}", github::repository().to_lowercase())),
            can_install: layout.is_ok(),
            cannot_install: layout.err().flatten(),
            settings,
            check_disabled: !self.check_allowed,
            checking: state.checking,
            last_checked: state.last_checked,
            check_error: state.check_error.clone(),
            latest: state.latest.as_ref().map(|r| ReleaseInfo {
                version: r.version.to_string(),
                name: r.name.clone(),
                notes: r.notes.clone(),
                url: r.url.clone(),
                published_at: r.published_at,
                prerelease: r.prerelease,
            }),
            update_available,
            automatic_after,
            install: state.install.clone(),
            last_update: last_update.filter(|u| u.to == self.current.to_string()),
        }
    }

    fn set_install(&self, install: InstallState) {
        self.state.lock().unwrap().install = install;
    }
}

/// The status, with the saved settings.
pub async fn status(app: &AppState) -> sqlx::Result<UpdateStatus> {
    let settings = UpdateSettings::load(&app.db).await?;
    let last_update = LastUpdate::load(&app.db).await?;
    Ok(app.updater.status(settings, last_update))
}

/// Checks for a new release, unless checks are turned off.
pub async fn check_if_enabled(app: &AppState) {
    if !app.updater.check_allowed {
        return;
    }
    match UpdateSettings::load(&app.db).await {
        Ok(settings) if settings.check => app.updater.check(&app.http, settings.prereleases).await,
        Ok(_) => {}
        Err(err) => tracing::warn!("couldn't read the update settings: {err}"),
    }
}

/// Starts installing `version` in the background; Watchip restarts when it's
/// done. `version` must be the newest release, as last checked.
pub fn start_install(app: &AppState, version: &Version, automatic: bool) -> Result<(), String> {
    let updater = &app.updater;
    let layout = match updater.layout() {
        Ok(layout) => layout.clone(),
        Err(reason) => {
            return Err(reason.unwrap_or_else(|| {
                "this copy of Watchip can't install updates itself".to_string()
            }));
        }
    };
    let release = {
        let mut state = updater.state.lock().unwrap();
        if state.install.busy() {
            return Err("an update is already being installed".into());
        }
        let release = state
            .latest
            .clone()
            .filter(|r| &r.version == version && r.version > updater.current)
            .ok_or_else(|| {
                format!("{version} isn't the newest release; check for updates again")
            })?;
        state.install = InstallState::Downloading {
            version: version.to_string(),
            downloaded: 0,
            total: 0,
        };
        release
    };

    let app = app.clone();
    tokio::spawn(async move {
        let updater = &app.updater;
        let version = release.version.to_string();
        tracing::info!(
            "installing Watchip {version}{}",
            if automatic { " automatically" } else { "" }
        );
        let on_progress = |downloaded, total| {
            updater.set_install(InstallState::Downloading {
                version: version.clone(),
                downloaded,
                total,
            })
        };
        let on_installing = || {
            updater.set_install(InstallState::Installing {
                version: version.clone(),
            })
        };
        let result = install(Install {
            http: &app.http,
            layout: &layout,
            release: &release,
            keys: &updater.keys,
            db: &app.db,
            backups: &app.paths.backups,
            current: &updater.current,
            on_progress: &on_progress,
            on_installing: &on_installing,
        })
        .await;
        match result {
            Ok(()) => {
                let record = LastUpdate {
                    from: updater.current.to_string(),
                    to: version.clone(),
                    at: now(),
                };
                if let Err(err) = store::set(
                    &app.db,
                    UPDATE_LAST,
                    Some(&serde_json::to_string(&record).unwrap_or_default()),
                )
                .await
                {
                    tracing::warn!("couldn't record the update: {err}");
                }
                tracing::info!("installed Watchip {version}; restarting");
                updater.set_install(InstallState::Restarting {
                    version: version.clone(),
                });
                app.shutdown
                    .request(Outcome::Restart(layout.program.clone()));
            }
            Err(err) => {
                let error = format!("{err:#}");
                tracing::warn!("couldn't install Watchip {version}: {error}");
                let mut state = updater.state.lock().unwrap();
                state.install = InstallState::Failed { version, error };
                if automatic {
                    state.failed_automatic = Some(release.version.clone());
                }
            }
        }
    });
    Ok(())
}

/// Installs the newest release by itself when that's turned on, the release
/// has been out for a day, and nobody is watching or scanning.
async fn install_automatically(app: &AppState) {
    let updater = &app.updater;
    if !updater.can_install() {
        return;
    }
    match UpdateSettings::load(&app.db).await {
        Ok(settings) if settings.automatic => {}
        _ => return,
    }
    let release = {
        let state = updater.state.lock().unwrap();
        if state.install.busy() {
            return;
        }
        match &state.latest {
            Some(r)
                if r.version > updater.current
                    && state.failed_automatic.as_ref() != Some(&r.version) =>
            {
                r.clone()
            }
            _ => return,
        }
    };
    if release
        .published_at
        .is_some_and(|at| now() < at + AUTOMATIC_DELAY_SECS)
    {
        return;
    }
    let recent = now() - IDLE_SECS;
    if app.playback.list().iter().any(|s| s.last_access > recent) || !app.tasks.all().is_empty() {
        return;
    }
    if let Err(err) = start_install(app, &release.version, true) {
        tracing::warn!("couldn't start installing {}: {err}", release.version);
    }
}

/// Checks for updates twice a day, and installs them when that's turned on.
pub fn spawn_periodic(app: &AppState) {
    let app = app.clone();
    tokio::spawn(async move {
        // Let the server settle first.
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut next_check = Instant::now();
        loop {
            if Instant::now() >= next_check {
                next_check = Instant::now() + CHECK_INTERVAL;
                check_if_enabled(&app).await;
            }
            install_automatically(&app).await;
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        }
    });
}
