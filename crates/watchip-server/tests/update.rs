//! Updates from GitHub releases, against a fake GitHub: checking, and
//! installing a signed release over an unpacked archive in a temporary
//! folder. The "new version" is this build's own program, so the check that
//! it starts is real.

use std::collections::HashMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use base64::Engine as _;
use blake2::Digest as _;
use ed25519_dalek::Signer as _;
use minisign_verify::PublicKey;
use semver::Version;
use serde_json::{Value, json};

use watchip_server::config::Config;
use watchip_server::shutdown::Outcome;
use watchip_server::update::{
    self, ArchiveLayout, Install, Installation, Release, Updater, trusted_comment,
};

/// The version of the program under test, which plays the new release.
const NEW: &str = env!("CARGO_PKG_VERSION");
const PROGRAM: &str = if cfg!(windows) {
    "watchip.exe"
} else {
    "watchip"
};

/// Signs like `minisign -S` (pre-hashed Ed25519).
struct TestKey {
    key: ed25519_dalek::SigningKey,
    id: [u8; 8],
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

impl TestKey {
    fn new(seed: u8) -> Self {
        Self {
            key: ed25519_dalek::SigningKey::from_bytes(&[seed; 32]),
            id: [seed; 8],
        }
    }

    fn public(&self) -> PublicKey {
        let mut bin = b"Ed".to_vec();
        bin.extend_from_slice(&self.id);
        bin.extend_from_slice(&self.key.verifying_key().to_bytes());
        PublicKey::from_base64(&b64(&bin)).unwrap()
    }

    fn sign(&self, data: &[u8], comment: &str) -> String {
        let hash = blake2::Blake2b512::digest(data);
        let signature = self.key.sign(&hash).to_bytes();
        let mut bin = b"ED".to_vec();
        bin.extend_from_slice(&self.id);
        bin.extend_from_slice(&signature);
        let global = self
            .key
            .sign(&[&signature[..], comment.as_bytes()].concat())
            .to_bytes();
        format!(
            "untrusted comment: test signature\n{}\ntrusted comment: {comment}\n{}\n",
            b64(&bin),
            b64(&global)
        )
    }
}

/// A release archive like package.sh makes: `<folder>/watchip`, `web/` and
/// docs. `program` is the program's contents. Large files are stored
/// without compression, which takes far too long in a debug build.
fn make_archive(path: &Path, folder: &str, program: &[u8]) {
    let files: Vec<(String, Vec<u8>)> = vec![
        (format!("{folder}/{PROGRAM}"), program.to_vec()),
        (format!("{folder}/web/index.html"), b"new web".to_vec()),
        (format!("{folder}/web/assets/app.js"), b"new js".to_vec()),
        (format!("{folder}/README.md"), b"new readme".to_vec()),
    ];
    let file = std::fs::File::create(path).unwrap();
    if path.to_string_lossy().ends_with(".zip") {
        let mut zip = zip::ZipWriter::new(file);
        for (name, data) in files {
            let mut options = zip::write::SimpleFileOptions::default();
            if data.len() > 1_000_000 {
                options = options.compression_method(zip::CompressionMethod::Stored);
            }
            zip.start_file(name, options).unwrap();
            zip.write_all(&data).unwrap();
        }
        zip.finish().unwrap();
    } else {
        let level = if program.len() > 1_000_000 {
            flate2::Compression::none()
        } else {
            flate2::Compression::default()
        };
        let gz = flate2::write::GzEncoder::new(file, level);
        let mut tar = tar::Builder::new(gz);
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, name, &data[..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }
}

/// A fake GitHub: the releases API and downloads.
#[derive(Clone, Default)]
struct FakeGitHub {
    releases: Arc<Mutex<Value>>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl FakeGitHub {
    async fn spawn(&self) -> SocketAddr {
        let app = Router::new()
            .route(
                "/repos/{owner}/{repo}/releases",
                get(|State(gh): State<FakeGitHub>| async move {
                    Json(gh.releases.lock().unwrap().clone())
                }),
            )
            .route(
                "/download/{name}",
                get(
                    |State(gh): State<FakeGitHub>, UrlPath(name): UrlPath<String>| async move {
                        match gh.files.lock().unwrap().get(&name) {
                            Some(data) => data.clone().into_response(),
                            None => StatusCode::NOT_FOUND.into_response(),
                        }
                    },
                ),
            )
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    /// Publishes `version` with these files, listed as assets.
    fn publish(&self, addr: SocketAddr, version: &str, files: Vec<(String, Vec<u8>)>) {
        let assets: Vec<Value> = files
            .iter()
            .map(|(name, data)| {
                json!({
                    "name": name,
                    "size": data.len(),
                    "browser_download_url": format!("http://{addr}/download/{name}"),
                })
            })
            .collect();
        *self.releases.lock().unwrap() = json!([
            {
                "tag_name": format!("v{version}"),
                "name": format!("Watchip {version}"),
                "body": "### Added\n- Updates",
                "draft": false,
                "prerelease": false,
                "html_url": format!("https://github.com/FilipW99/Watchip-Server/releases/tag/v{version}"),
                "published_at": "2026-12-01T12:00:00Z",
                "assets": assets,
            },
            {
                "tag_name": "v99.0.0-beta.1", "draft": false, "prerelease": true,
                "html_url": "https://example.com", "assets": []
            }
        ]);
        *self.files.lock().unwrap() = files.into_iter().collect();
    }
}

/// An unpacked "old version" in a temporary folder.
struct OldInstall {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl OldInstall {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("watchip");
        std::fs::create_dir_all(root.join("web")).unwrap();
        std::fs::write(root.join(PROGRAM), b"old program").unwrap();
        std::fs::write(root.join("web/index.html"), b"old web").unwrap();
        std::fs::write(root.join("README.md"), b"old readme").unwrap();
        std::fs::write(root.join("watchip.toml"), b"# the user's settings").unwrap();
        Self { _dir: dir, root }
    }

    fn layout(&self) -> ArchiveLayout {
        ArchiveLayout::new(self.root.join(PROGRAM), update::release_target().unwrap())
    }

    fn read(&self, file: &str) -> Vec<u8> {
        std::fs::read(self.root.join(file)).unwrap_or_default()
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// A release of the program under test: the archive, `SHA256SUMS.txt` and
/// its signature.
fn release_files(layout: &ArchiveLayout, key: &TestKey, program: &[u8]) -> Vec<(String, Vec<u8>)> {
    let version = Version::parse(NEW).unwrap();
    let name = layout.archive_name(&version);
    let folder = name
        .trim_end_matches(".tar.gz")
        .trim_end_matches(".zip")
        .to_string();
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join(&name);
    make_archive(&path, &folder, program);
    let archive = std::fs::read(&path).unwrap();
    let digest = sha2::Sha256::digest(&archive);
    let sums = format!(
        "{}  {name}\n{}  watchip-{NEW}-some-other-target.tar.gz\n",
        hex::encode(digest),
        "ab".repeat(32)
    );
    let signature = key.sign(sums.as_bytes(), &trusted_comment(&version));
    vec![
        (name, archive),
        ("SHA256SUMS.txt".into(), sums.into_bytes()),
        ("SHA256SUMS.txt.minisig".into(), signature.into_bytes()),
    ]
}

fn this_program() -> Vec<u8> {
    std::fs::read(env!("CARGO_BIN_EXE_watchip")).unwrap()
}

fn old_version() -> Version {
    Version::new(0, 0, 1)
}

#[tokio::test]
async fn installs_a_signed_release_from_the_api() {
    let github = FakeGitHub::default();
    let addr = github.spawn().await;
    let old = OldInstall::new();
    let key = TestKey::new(1);
    let program = this_program();
    github.publish(addr, NEW, release_files(&old.layout(), &key, &program));

    let data = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.scanner.interval_minutes = 0;
    config.transcode.ffmpeg_path = Some("/nonexistent/ffmpeg".into());
    config.updates.github_api_url = format!("http://{addr}");
    let updater = Updater::new(
        &config.updates,
        Installation::Archive(Ok(old.layout())),
        vec![key.public()],
        old_version(),
    );
    let state = watchip_server::build_state(config)
        .await
        .unwrap()
        .with_updater(updater);
    let shutdown = state.shutdown.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, watchip_server::app(state))
            .await
            .unwrap()
    });

    let http = reqwest::Client::new();
    let base = format!("http://{server}");
    let login: Value = http
        .post(format!("{base}/api/setup"))
        .json(&json!({"username": "admin", "password": "secret123"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = login["token"].as_str().unwrap().to_string();
    let call = |method: reqwest::Method, path: &str, body: Option<Value>| {
        let mut request = http
            .request(method, format!("{base}{path}"))
            .bearer_auth(&token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        async move {
            let response = request.send().await.unwrap();
            let status = response.status().as_u16();
            (
                status,
                response.json::<Value>().await.unwrap_or(Value::Null),
            )
        }
    };

    let (status, before) = call(reqwest::Method::GET, "/api/system/update", None).await;
    assert_eq!(status, 200, "{before}");
    assert_eq!(before["installation"], "archive");
    assert_eq!(before["can_install"], true);
    assert_eq!(before["latest"], Value::Null, "nothing checked yet");
    assert_eq!(
        before["settings"],
        json!({"check": true, "automatic": true, "prereleases": false})
    );

    let (_, checked) = call(reqwest::Method::POST, "/api/system/update/check", None).await;
    assert_eq!(checked["check_error"], Value::Null, "{checked}");
    assert_eq!(
        checked["latest"]["version"], NEW,
        "pre-releases are left out"
    );
    assert_eq!(checked["update_available"], true);
    assert_eq!(checked["latest"]["notes"], "### Added\n- Updates");
    // A day after publication.
    assert_eq!(checked["automatic_after"], 1_796_126_400 + 24 * 60 * 60);

    // Turning pre-releases on checks again.
    let (_, with_beta) = call(
        reqwest::Method::PUT,
        "/api/system/update",
        Some(json!({"prereleases": true})),
    )
    .await;
    assert_eq!(with_beta["latest"]["version"], "99.0.0-beta.1");
    let (status, _) = call(
        reqwest::Method::POST,
        "/api/system/update/install",
        Some(json!({"version": NEW})),
    )
    .await;
    assert_eq!(status, 409, "only the newest release can be installed");
    let (_, stable) = call(
        reqwest::Method::PUT,
        "/api/system/update",
        Some(json!({"prereleases": false})),
    )
    .await;
    assert_eq!(stable["latest"]["version"], NEW);

    let (status, started) = call(
        reqwest::Method::POST,
        "/api/system/update/install",
        Some(json!({"version": NEW})),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    let mut last = Value::Null;
    for _ in 0..300 {
        let (_, status) = call(reqwest::Method::GET, "/api/system/update", None).await;
        last = status;
        let phase = last["install"]["phase"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if phase == "restarting" || phase == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(last["install"]["phase"], "restarting", "{last}");
    assert_eq!(
        shutdown.requested(),
        Some(Outcome::Restart(old.root.join(PROGRAM))),
        "Watchip restarts into the new program"
    );

    // The new files are in place, the old ones kept, the user's left alone.
    assert!(old.read(PROGRAM) == program, "the program was replaced");
    let previous = if cfg!(windows) {
        "watchip-previous.exe"
    } else {
        "watchip-previous"
    };
    assert_eq!(old.read(previous), b"old program");
    assert_eq!(old.read("web/index.html"), b"new web");
    assert_eq!(old.read("web/assets/app.js"), b"new js");
    assert_eq!(old.read("web-previous/index.html"), b"old web");
    assert_eq!(old.read("README.md"), b"new readme");
    assert_eq!(old.read("watchip.toml"), b"# the user's settings");
    let mut expected = vec![
        "README.md".to_string(),
        PROGRAM.to_string(),
        previous.to_string(),
        "watchip.toml".to_string(),
        "web".to_string(),
        "web-previous".to_string(),
    ];
    expected.sort();
    assert_eq!(old.files(), expected, "nothing left over");

    // The database was backed up first.
    let backups: Vec<_> = std::fs::read_dir(data.path().join("backups"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(backups[0].starts_with("watchip-0.0.1-"), "{backups:?}");
}

/// Runs an install directly, returning its error.
async fn try_install(
    old: &OldInstall,
    github: SocketAddr,
    keys: &[PublicKey],
) -> Result<(), String> {
    let http = reqwest::Client::new();
    let release: Release = {
        let mut config = Config::default();
        config.updates.github_api_url = format!("http://{github}");
        let updater = Updater::new(
            &config.updates,
            Installation::Archive(Ok(old.layout())),
            keys.to_vec(),
            old_version(),
        );
        updater.check(&http, false).await;
        updater.available().expect("the fake release is found")
    };
    let data = tempfile::tempdir().unwrap();
    let db = watchip_server::db::connect(&data.path().join("watchip.db"))
        .await
        .unwrap();
    let layout = old.layout();
    let result = update::install(Install {
        http: &http,
        layout: &layout,
        release: &release,
        keys,
        db: &db,
        backups: &data.path().join("backups"),
        current: &old_version(),
        on_progress: &|_, _| {},
        on_installing: &|| {},
    })
    .await;
    result.map_err(|err| format!("{err:#}"))
}

fn assert_untouched(old: &OldInstall) {
    assert_eq!(old.read(PROGRAM), b"old program");
    assert_eq!(old.read("web/index.html"), b"old web");
    assert_eq!(old.read("README.md"), b"old readme");
    let mut expected = vec![
        "README.md".to_string(),
        PROGRAM.to_string(),
        "watchip.toml".to_string(),
        "web".to_string(),
    ];
    expected.sort();
    assert_eq!(old.files(), expected);
}

#[tokio::test]
async fn refuses_releases_that_fail_checks() {
    let github = FakeGitHub::default();
    let addr = github.spawn().await;
    let old = OldInstall::new();
    let key = TestKey::new(1);
    // These all fail before the program is run, so a small stand-in does.
    let good = release_files(&old.layout(), &key, b"program");
    let replace = |files: &[(String, Vec<u8>)], name: &str, data: Option<Vec<u8>>| {
        let mut files: Vec<(String, Vec<u8>)> =
            files.iter().filter(|(n, _)| n != name).cloned().collect();
        if let Some(data) = data {
            files.push((name.to_string(), data));
        }
        files
    };
    let archive_name = good[0].0.clone();

    // Not signed at all.
    github.publish(addr, NEW, replace(&good, "SHA256SUMS.txt.minisig", None));
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(err.contains("isn't signed"), "{err}");
    assert_untouched(&old);

    // Signed with a key Watchip doesn't trust.
    let stranger = TestKey::new(2);
    let sums = good[1].1.clone();
    let forged = stranger.sign(&sums, &trusted_comment(&Version::parse(NEW).unwrap()));
    github.publish(
        addr,
        NEW,
        replace(&good, "SHA256SUMS.txt.minisig", Some(forged.into_bytes())),
    );
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(
        err.contains("aren't signed with Watchip's release key"),
        "{err}"
    );
    assert_untouched(&old);

    // A genuine signature from another release.
    let replayed = key.sign(&sums, "watchip 0.0.9");
    github.publish(
        addr,
        NEW,
        replace(&good, "SHA256SUMS.txt.minisig", Some(replayed.into_bytes())),
    );
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(err.contains("is for \"watchip 0.0.9\""), "{err}");
    assert_untouched(&old);

    // The archive was changed after signing.
    let mut changed = good[0].1.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    github.publish(addr, NEW, replace(&good, &archive_name, Some(changed)));
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(err.contains("doesn't match its checksum"), "{err}");
    assert_untouched(&old);

    // No download for this system yet (the Mac build comes later).
    github.publish(addr, NEW, replace(&good, &archive_name, None));
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(err.contains("no download for this system"), "{err}");
    assert_untouched(&old);

    // A program that doesn't run here.
    let broken = release_files(&old.layout(), &key, b"not a program");
    github.publish(addr, NEW, broken);
    let err = try_install(&old, addr, &[key.public()]).await.unwrap_err();
    assert!(err.contains("new version doesn't"), "{err}");
    assert_untouched(&old);

    // And the real thing works.
    let program = this_program();
    github.publish(addr, NEW, release_files(&old.layout(), &key, &program));
    try_install(&old, addr, &[key.public()]).await.unwrap();
    assert!(old.read(PROGRAM) == program);
}

#[test]
fn unpacks_both_archive_formats() {
    for extension in ["tar.gz", "zip"] {
        let work = tempfile::tempdir().unwrap();
        let archive = work.path().join(format!("watchip-1.0.0-test.{extension}"));
        make_archive(&archive, "watchip-1.0.0-test", b"program");
        let root = update::unpack(&archive, &work.path().join("out"), "watchip-1.0.0-test")
            .unwrap_or_else(|err| panic!("{extension}: {err:#}"));
        assert_eq!(std::fs::read(root.join(PROGRAM)).unwrap(), b"program");
        assert_eq!(
            std::fs::read(root.join("web/assets/app.js")).unwrap(),
            b"new js"
        );
        // The wrong folder name means the archive isn't what was expected.
        assert!(update::unpack(&archive, &work.path().join("out2"), "other").is_err());
    }
}
