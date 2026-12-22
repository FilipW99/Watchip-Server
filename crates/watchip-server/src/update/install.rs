//! How Watchip was installed, and replacing an unpacked release archive with
//! a newer one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use minisign_verify::PublicKey;
use semver::Version;
use serde::Serialize;
use sqlx::SqlitePool;

use super::github::Release;
use super::verify::{self, Hasher};

/// The files of a release archive that are replaced besides the program and
/// the web client. Anything else in the folder (a config file, say) is left
/// alone.
const DOCS: &[&str] = &[
    "README.md",
    "LICENSE",
    "CHANGELOG.md",
    "watchip.example.toml",
];
/// Downloads and unpacks happen in this folder next to the program, so the
/// new files can be moved into place without copying.
const STAGING: &str = ".watchip-update";
/// Database copies kept in `<data dir>/backups`.
const KEEP_BACKUPS: usize = 3;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SMALL_FILE_BYTES: u64 = 256 * 1024;

/// How this copy of Watchip was installed, which decides how it's updated.
#[derive(Debug, Clone)]
pub enum Installation {
    /// A release build run from its unpacked archive: it replaces its own
    /// files. `Err` says why it can't here.
    Archive(Result<ArchiveLayout, String>),
    /// The release Docker image: the admin pulls a new image.
    Docker,
    /// Built from source; `docker` when built with the repository's
    /// Dockerfile.
    Source { docker: bool },
    /// Installed by a package manager (named in `WATCHIP_PACKAGE`), which
    /// takes care of updates.
    Package(String),
}

/// The kind of installation, as the web client sees it.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallationKind {
    Archive,
    Docker,
    DockerSource,
    Source,
    Package,
}

impl Installation {
    /// Works out how the running program was installed. Release builds have
    /// `WATCHIP_RELEASE_BUILD=true` set when compiled; Docker images and
    /// packages set `WATCHIP_PACKAGE` when run.
    pub fn detect(web_dir: Option<&Path>) -> Self {
        let package = std::env::var("WATCHIP_PACKAGE")
            .ok()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        let release_build = option_env!("WATCHIP_RELEASE_BUILD") == Some("true");
        match (package, release_build) {
            (Some(p), true) if p == "docker" => Self::Docker,
            (Some(p), false) if p == "docker" => Self::Source { docker: true },
            (Some(p), _) => Self::Package(p),
            (None, false) => Self::Source { docker: false },
            (None, true) => Self::Archive(ArchiveLayout::detect(web_dir)),
        }
    }

    pub fn kind(&self) -> InstallationKind {
        match self {
            Self::Archive(_) => InstallationKind::Archive,
            Self::Docker => InstallationKind::Docker,
            Self::Source { docker: true } => InstallationKind::DockerSource,
            Self::Source { docker: false } => InstallationKind::Source,
            Self::Package(_) => InstallationKind::Package,
        }
    }
}

/// Where an unpacked release archive lives: the program, with `web/` and
/// the docs next to it.
#[derive(Debug, Clone)]
pub struct ArchiveLayout {
    /// The running program, e.g. `/opt/watchip/watchip`.
    pub program: PathBuf,
    /// The folder it's in.
    pub dir: PathBuf,
    /// The release target, e.g. `x86_64-unknown-linux-gnu`.
    pub target: &'static str,
}

impl ArchiveLayout {
    fn detect(web_dir: Option<&Path>) -> Result<Self, String> {
        let target = release_target()
            .ok_or("Watchip doesn't publish downloads for this kind of computer")?;
        let program = std::env::current_exe()
            .and_then(dunce::canonicalize)
            .map_err(|err| format!("can't tell where the Watchip program is: {err}"))?;
        let dir = program
            .parent()
            .ok_or("can't tell which folder Watchip is in")?
            .to_path_buf();
        let web = dir.join("web");
        let serving = web_dir.and_then(|w| dunce::canonicalize(w).ok());
        if serving.is_none() || serving != dunce::canonicalize(&web).ok() {
            return Err(format!(
                "the web client isn't the one in {}, next to the program",
                web.display()
            ));
        }
        let layout = Self {
            program,
            dir,
            target,
        };
        layout.check_writable()?;
        Ok(layout)
    }

    /// Used by tests: a layout around any program and folder.
    pub fn new(program: PathBuf, target: &'static str) -> Self {
        let dir = program
            .parent()
            .expect("program has a folder")
            .to_path_buf();
        Self {
            program,
            dir,
            target,
        }
    }

    fn check_writable(&self) -> Result<(), String> {
        let probe = self
            .dir
            .join(format!(".watchip-write-test-{}", crate::util::random_id(4)));
        match fs::File::create(&probe) {
            Ok(_) => {
                let _ = fs::remove_file(&probe);
                Ok(())
            }
            Err(err) => Err(format!(
                "Watchip can't change the files in {}, the folder it's installed in ({err})",
                self.dir.display()
            )),
        }
    }

    /// The archive for `version` on this system.
    pub fn archive_name(&self, version: &Version) -> String {
        let extension = if self.target.contains("windows") {
            "zip"
        } else {
            "tar.gz"
        };
        format!("watchip-{version}-{}.{extension}", self.target)
    }

    /// Where the replaced program is kept: `watchip-previous` (or
    /// `watchip-previous.exe`), so it can be started again by hand.
    pub fn previous_program(&self) -> PathBuf {
        let stem = self
            .program
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "watchip".into());
        let name = match self.program.extension() {
            Some(ext) => format!("{stem}-previous.{}", ext.to_string_lossy()),
            None => format!("{stem}-previous"),
        };
        self.dir.join(name)
    }

    pub fn previous_web(&self) -> PathBuf {
        self.dir.join("web-previous")
    }
}

/// The release target this build was made for, if releases include it.
pub fn release_target() -> Option<&'static str> {
    if cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu"
    )) {
        Some("x86_64-unknown-linux-gnu")
    } else if cfg!(all(
        target_os = "linux",
        target_arch = "aarch64",
        target_env = "gnu"
    )) {
        Some("aarch64-unknown-linux-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("x86_64-apple-darwin")
    } else if cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc"
    )) {
        Some("x86_64-pc-windows-msvc")
    } else {
        None
    }
}

/// Everything an install needs.
pub struct Install<'a> {
    pub http: &'a reqwest::Client,
    pub layout: &'a ArchiveLayout,
    pub release: &'a Release,
    pub keys: &'a [PublicKey],
    pub db: &'a SqlitePool,
    /// `<data dir>/backups`.
    pub backups: &'a Path,
    pub current: &'a Version,
    /// Called with bytes downloaded and the archive's size.
    pub on_progress: &'a (dyn Fn(u64, u64) + Send + Sync),
    /// Called once the download has been checked, before files change.
    pub on_installing: &'a (dyn Fn() + Send + Sync),
}

/// Downloads, checks and installs a release. On success the new files are in
/// place and the old program and web client are kept as `watchip-previous`
/// and `web-previous`; the caller restarts Watchip. On failure nothing has
/// changed.
pub async fn install(install: Install<'_>) -> anyhow::Result<()> {
    let staging = install.layout.dir.join(STAGING);
    remove_dir(&staging)?;
    fs::create_dir(&staging).with_context(|| {
        format!(
            "Watchip can't change the files in {}, the folder it's installed in",
            install.layout.dir.display()
        )
    })?;
    let result = install_from(&install, &staging).await;
    if let Err(err) = remove_dir(&staging) {
        tracing::warn!("couldn't remove {}: {err:#}", staging.display());
    }
    result
}

async fn install_from(install: &Install<'_>, staging: &Path) -> anyhow::Result<()> {
    let release = install.release;
    let version = &release.version;
    if version <= install.current {
        bail!("{version} isn't newer than the running version");
    }

    // 1. The signed list of checksums.
    let sums_asset = release
        .asset("SHA256SUMS.txt")
        .context("the release has no SHA256SUMS.txt")?;
    let signature_asset = release.asset("SHA256SUMS.txt.minisig").context(
        "the release isn't signed, so Watchip won't install it by itself. Download it from \
         GitHub instead",
    )?;
    let sums = download_small(install.http, &sums_asset.browser_download_url).await?;
    let signature = download_small(install.http, &signature_asset.browser_download_url).await?;
    let signature = String::from_utf8(signature).context("the signature file is damaged")?;
    verify::verify_checksums(&sums, &signature, install.keys, version)
        .map_err(anyhow::Error::msg)?;
    let sums = String::from_utf8(sums).context("SHA256SUMS.txt is damaged")?;

    // 2. The archive for this system.
    let archive_name = install.layout.archive_name(version);
    let not_ready = || {
        anyhow::anyhow!(
            "the release has no download for this system ({}) yet. If it was published in the \
             last hour, try again later",
            install.layout.target
        )
    };
    let expected = verify::checksum_for(&sums, &archive_name).ok_or_else(not_ready)?;
    let asset = release.asset(&archive_name).ok_or_else(not_ready)?;
    let archive = staging.join(&archive_name);
    let digest = download_archive(install, &asset.browser_download_url, &archive).await?;
    if digest != expected {
        bail!("the download doesn't match its checksum; it may have been damaged on the way");
    }
    (install.on_installing)();

    // 3. Unpack it and check that the new program runs here.
    let unpacked = staging.join("unpacked");
    let root = {
        let archive = archive.clone();
        let unpacked = unpacked.clone();
        let folder = archive_name
            .trim_end_matches(".tar.gz")
            .trim_end_matches(".zip")
            .to_string();
        tokio::task::spawn_blocking(move || unpack(&archive, &unpacked, &folder))
            .await
            .context("unpacking the update")??
    };
    let new_program = root.join(if cfg!(windows) {
        "watchip.exe"
    } else {
        "watchip"
    });
    check_program(&new_program, version).await?;

    // 4. A copy of the database, in case the new version's changes to it
    //    need undoing.
    backup_database(install.db, install.backups, install.current).await?;

    // 5. Swap the files.
    let layout = install.layout.clone();
    tokio::task::spawn_blocking(move || swap(&layout, &root, &new_program))
        .await
        .context("installing the update")??;
    Ok(())
}

async fn download_small(http: &reqwest::Client, url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = http
        .get(url)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .context("downloading from GitHub")?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.context("downloading from GitHub")? {
        data.extend_from_slice(&chunk);
        if data.len() as u64 > MAX_SMALL_FILE_BYTES {
            bail!("a file in the release is far larger than expected");
        }
    }
    Ok(data)
}

/// Streams the archive to `path`, returning its SHA-256.
async fn download_archive(
    install: &Install<'_>,
    url: &str,
    path: &Path,
) -> anyhow::Result<[u8; 32]> {
    let mut response = install
        .http
        .get(url)
        .timeout(Duration::from_secs(30 * 60))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .context("downloading the update from GitHub")?;
    let total = response.content_length().unwrap_or(0);
    if total > MAX_ARCHIVE_BYTES {
        bail!("the download is far larger than expected");
    }
    let mut file = tokio::fs::File::create(path)
        .await
        .with_context(|| format!("creating {}", path.display()))?;
    let mut hasher = Hasher::default();
    let mut done = 0u64;
    (install.on_progress)(0, total);
    while let Some(chunk) = response
        .chunk()
        .await
        .context("downloading the update from GitHub")?
    {
        done += chunk.len() as u64;
        if done > MAX_ARCHIVE_BYTES {
            bail!("the download is far larger than expected");
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .with_context(|| format!("writing {}", path.display()))?;
        (install.on_progress)(done, total.max(done));
    }
    tokio::io::AsyncWriteExt::flush(&mut file).await?;
    Ok(hasher.finish())
}

/// Unpacks a release archive into `dest` and returns its top folder
/// (`watchip-<version>-<target>`), after checking it has the program and the
/// web client.
pub fn unpack(archive: &Path, dest: &Path, folder: &str) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dest)?;
    let name = archive.to_string_lossy();
    if name.ends_with(".zip") {
        let file = fs::File::open(archive)?;
        let mut zip = zip::ZipArchive::new(io::BufReader::new(file)).context("reading the zip")?;
        zip.extract(dest).context("unpacking the zip")?;
    } else {
        let file = fs::File::open(archive)?;
        let gz = flate2::read::GzDecoder::new(io::BufReader::new(file));
        let mut tar = tar::Archive::new(gz);
        for entry in tar.entries().context("reading the archive")? {
            let mut entry = entry.context("reading the archive")?;
            let kind = entry.header().entry_type();
            // Release archives hold only files and folders; skip anything
            // else (links, or metadata some tar programs add).
            if !kind.is_file() && !kind.is_dir() {
                continue;
            }
            if !entry.unpack_in(dest).context("unpacking the archive")? {
                bail!("the archive has a file outside its folder");
            }
        }
    }
    let root = dest.join(folder);
    let program = root.join(if cfg!(windows) {
        "watchip.exe"
    } else {
        "watchip"
    });
    if !program.is_file() || !root.join("web").join("index.html").is_file() {
        bail!("the download doesn't contain the Watchip program and web client");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    }
    Ok(root)
}

/// Runs `program --version` to make sure it starts on this computer (not the
/// wrong processor type, or too old a system) and is the expected version.
pub async fn check_program(program: &Path, version: &Version) -> anyhow::Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(program)
            .arg("--version")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("the new version didn't start in time")?
    .context("the new version doesn't start on this computer")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let reported = stdout.split_whitespace().last().unwrap_or_default();
    if !output.status.success() || reported != version.to_string() {
        bail!(
            "the new version doesn't run properly on this computer (it said {:?})",
            format!(
                "{}{}",
                stdout.trim(),
                String::from_utf8_lossy(&output.stderr).trim()
            )
        );
    }
    Ok(())
}

/// Copies the database to `<backups>/watchip-<version>-<time>.db` and keeps
/// only the newest few copies.
pub async fn backup_database(
    db: &SqlitePool,
    backups: &Path,
    current: &Version,
) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(backups).with_context(|| format!("creating {}", backups.display()))?;
    let path = backups.join(format!("watchip-{current}-{}.db", crate::util::now()));
    let _ = fs::remove_file(&path);
    sqlx::query("VACUUM INTO ?")
        .bind(path.to_string_lossy().into_owned())
        .execute(db)
        .await
        .with_context(|| format!("backing up the database to {}", path.display()))?;
    tracing::info!("backed up the database to {}", path.display());

    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(backups)?
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("watchip-") && name.ends_with(".db")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    copies.sort();
    let excess = copies.len().saturating_sub(KEEP_BACKUPS);
    for (_, old) in copies.into_iter().take(excess) {
        if let Err(err) = fs::remove_file(&old) {
            tracing::warn!("couldn't remove old backup {}: {err}", old.display());
        }
    }
    Ok(path)
}

/// Moves the new files into place, keeping the old program and web client.
/// Undoes what it did if a step fails.
fn swap(layout: &ArchiveLayout, root: &Path, new_program: &Path) -> anyhow::Result<()> {
    let web = layout.dir.join("web");
    let old_web = layout.previous_web();
    let old_program = layout.previous_program();
    remove_dir(&old_web)?;
    remove_file(&old_program)?;

    rename(&web, &old_web).with_context(|| format!("moving {} aside", web.display()))?;
    if let Err(err) = rename(root.join("web"), &web) {
        let _ = rename(&old_web, &web);
        return Err(err).context("moving the new web client into place");
    }
    if let Err(err) = replace_program(&layout.program, &old_program, new_program) {
        let _ = fs::remove_dir_all(&web);
        let _ = rename(&old_web, &web);
        return Err(err).context("moving the new program into place");
    }
    for doc in DOCS {
        let new = root.join(doc);
        if new.is_file()
            && let Err(err) = rename(&new, layout.dir.join(doc))
        {
            tracing::warn!("couldn't update {doc}: {err}");
        }
    }
    Ok(())
}

fn replace_program(program: &Path, old: &Path, new: &Path) -> io::Result<()> {
    if cfg!(windows) {
        // Windows lets a running program be renamed but not replaced.
        rename(program, old)?;
        if let Err(err) = rename(new, program) {
            let _ = rename(old, program);
            return Err(err);
        }
    } else {
        // Keep the old program under another name, then replace it in one
        // step. The running process is unaffected: it keeps the old file
        // open until it restarts.
        if fs::hard_link(program, old).is_err() {
            fs::copy(program, old)?;
        }
        rename(new, program)?;
    }
    Ok(())
}

/// `fs::rename`, retried for a few seconds on Windows, where a virus
/// scanner often holds a new program open for a moment.
fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::rename(&from, &to) {
            Err(err)
                if cfg!(windows)
                    && err.kind() == io::ErrorKind::PermissionDenied
                    && attempts < 20 =>
            {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            result => return result,
        }
    }
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_previous_files() {
        let layout = ArchiveLayout::new(
            PathBuf::from("/opt/watchip/watchip"),
            "x86_64-unknown-linux-gnu",
        );
        assert_eq!(
            layout.previous_program(),
            PathBuf::from("/opt/watchip/watchip-previous")
        );
        assert_eq!(
            layout.archive_name(&Version::new(0, 2, 0)),
            "watchip-0.2.0-x86_64-unknown-linux-gnu.tar.gz"
        );
        let windows = ArchiveLayout::new(
            PathBuf::from("C:/Watchip/watchip.exe"),
            "x86_64-pc-windows-msvc",
        );
        assert_eq!(
            windows.previous_program(),
            PathBuf::from("C:/Watchip/watchip-previous.exe")
        );
        assert_eq!(
            windows.archive_name(&Version::parse("0.3.0-beta.1").unwrap()),
            "watchip-0.3.0-beta.1-x86_64-pc-windows-msvc.zip"
        );
    }
}
