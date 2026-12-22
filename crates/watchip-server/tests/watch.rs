//! Watching library folders: new, changed and removed files are scanned
//! without a full scan, from change events and from polling.

use std::path::{Path, PathBuf};
use std::time::Duration;

use watchip_server::config::Config;
use watchip_server::db::items;
use watchip_server::db::libraries::{self, LibraryKind};
use watchip_server::library::{self, scanner};
use watchip_server::state::AppState;

fn write_file(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

struct Setup {
    state: AppState,
    library_id: i64,
    movies: PathBuf,
    outside: PathBuf,
    _data: tempfile::TempDir,
    _media: tempfile::TempDir,
}

async fn setup(configure: impl FnOnce(&mut Config)) -> Setup {
    let data = tempfile::tempdir().unwrap();
    let media = tempfile::tempdir().unwrap();
    // Change events name real paths (/private/var/... on macOS), and the
    // web client stores library folders the same way.
    let media_path = dunce::canonicalize(media.path()).unwrap();
    let movies = media_path.join("Movies");
    let outside = media_path.join("Downloads");
    write_file(&movies.join("Heat (1995)/Heat (1995).mkv"), 100);
    write_file(&movies.join("Arrival (2016).mp4"), 100);
    std::fs::create_dir_all(&outside).unwrap();

    let mut config = Config::default();
    config.server.data_dir = Some(data.path().to_path_buf());
    config.transcode.ffmpeg_path = Some("/nonexistent/ffmpeg".into());
    config.scanner.interval_minutes = 0;
    config.scanner.settle_seconds = 1;
    configure(&mut config);
    let state = watchip_server::build_state(config).await.unwrap();
    let library = libraries::create(
        &state.db,
        "Movies",
        LibraryKind::Movies,
        &[movies.to_string_lossy().into_owned()],
    )
    .await
    .unwrap();
    scanner::scan_library(&state, library.id, None)
        .await
        .unwrap();
    Setup {
        state,
        library_id: library.id,
        movies,
        outside,
        _data: data,
        _media: media,
    }
}

impl Setup {
    async fn files(&self) -> Vec<String> {
        let root = self.movies.to_string_lossy().into_owned();
        let mut files: Vec<String> = items::known_files(&self.state.db, self.library_id)
            .await
            .unwrap()
            .into_iter()
            .map(|file| {
                file.path
                    .strip_prefix(&root)
                    .unwrap()
                    .trim_start_matches(['/', '\\'])
                    .replace('\\', "/")
            })
            .collect();
        files.sort();
        files
    }

    /// Waits until the library holds exactly these files.
    async fn wait_for(&self, expected: &[&str]) {
        let mut files = Vec::new();
        for _ in 0..300 {
            files = self.files().await;
            if files == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("library has {files:?}, expected {expected:?}");
    }

    async fn wait_until_watched(&self, events: bool) {
        let paths = [self.movies.to_string_lossy().into_owned()];
        for _ in 0..300 {
            let status = self.state.watch.status(&paths);
            if let Some(folder) = status.first()
                && folder.available
                && folder.events == events
                && (events || folder.poll_seconds.is_some())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{} isn't watched", self.movies.display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn change_events_are_scanned() {
    let setup = setup(|config| {
        config.scanner.watch = true;
        config.scanner.poll_seconds = 0;
    })
    .await;
    setup
        .wait_for(&["Arrival (2016).mp4", "Heat (1995)/Heat (1995).mkv"])
        .await;
    library::watch::spawn(&setup.state);
    setup.wait_until_watched(true).await;

    // A new film in a new folder.
    write_file(&setup.movies.join("Alien (1979)/Alien (1979).mkv"), 100);
    setup
        .wait_for(&[
            "Alien (1979)/Alien (1979).mkv",
            "Arrival (2016).mp4",
            "Heat (1995)/Heat (1995).mkv",
        ])
        .await;

    // A deleted one, and one moved in from elsewhere.
    std::fs::remove_file(setup.movies.join("Arrival (2016).mp4")).unwrap();
    write_file(&setup.outside.join("Dune (2021)/Dune (2021).mkv"), 100);
    std::fs::rename(
        setup.outside.join("Dune (2021)"),
        setup.movies.join("Dune (2021)"),
    )
    .unwrap();
    setup
        .wait_for(&[
            "Alien (1979)/Alien (1979).mkv",
            "Dune (2021)/Dune (2021).mkv",
            "Heat (1995)/Heat (1995).mkv",
        ])
        .await;

    // A renamed file, and a folder deleted with everything in it.
    std::fs::rename(
        setup.movies.join("Heat (1995)/Heat (1995).mkv"),
        setup
            .movies
            .join("Heat (1995)/Heat (1995) Director's Cut.mkv"),
    )
    .unwrap();
    std::fs::remove_dir_all(setup.movies.join("Alien (1979)")).unwrap();
    setup
        .wait_for(&[
            "Dune (2021)/Dune (2021).mkv",
            "Heat (1995)/Heat (1995) Director's Cut.mkv",
        ])
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn polled_folders_are_scanned() {
    let setup = setup(|config| {
        config.scanner.watch = false;
        config.scanner.poll_seconds = 1;
        config.scanner.poll_all = true;
    })
    .await;
    library::watch::spawn(&setup.state);
    setup.wait_until_watched(false).await;
    // Let the poller take its first look.
    tokio::time::sleep(Duration::from_secs(2)).await;

    write_file(&setup.movies.join("Alien (1979)/Alien (1979).mkv"), 100);
    std::fs::remove_file(setup.movies.join("Arrival (2016).mp4")).unwrap();
    setup
        .wait_for(&[
            "Alien (1979)/Alien (1979).mkv",
            "Heat (1995)/Heat (1995).mkv",
        ])
        .await;
}

#[tokio::test]
async fn partial_scans_only_touch_their_paths() {
    let setup = setup(|_| {}).await;
    let scan = |paths: Vec<PathBuf>| {
        let state = setup.state.clone();
        let library_id = setup.library_id;
        async move {
            scanner::scan_library(&state, library_id, Some(&paths))
                .await
                .unwrap()
        }
    };

    // Both films are deleted, but only one path is scanned.
    std::fs::remove_file(setup.movies.join("Arrival (2016).mp4")).unwrap();
    std::fs::remove_dir_all(setup.movies.join("Heat (1995)")).unwrap();
    write_file(&setup.movies.join("Alien (1979)/Alien (1979).mkv"), 100);
    let report = scan(vec![setup.movies.join("Arrival (2016).mp4")]).await;
    assert_eq!(report.files_removed, 1);
    assert_eq!(report.files_added, 0);
    setup.wait_for(&["Heat (1995)/Heat (1995).mkv"]).await;

    // A folder brings in what's in it; paths outside the library are left
    // alone.
    let report = scan(vec![
        setup.movies.join("Alien (1979)"),
        setup.outside.join("Arrival (2016).mp4"),
    ])
    .await;
    assert_eq!(report.files_added, 1);
    setup
        .wait_for(&[
            "Alien (1979)/Alien (1979).mkv",
            "Heat (1995)/Heat (1995).mkv",
        ])
        .await;

    // Files in extras folders are skipped.
    write_file(&setup.movies.join("Alien (1979)/Extras/Making of.mkv"), 100);
    let report = scan(vec![setup.movies.join("Alien (1979)/Extras/Making of.mkv")]).await;
    assert!(!report.changed());

    // An emptied library folder is more likely an unmounted drive: nothing
    // is removed.
    std::fs::remove_dir_all(setup.movies.join("Alien (1979)")).unwrap();
    let report = scan(vec![setup.movies.join("Alien (1979)")]).await;
    assert_eq!(report.files_removed, 0);
    setup
        .wait_for(&[
            "Alien (1979)/Alien (1979).mkv",
            "Heat (1995)/Heat (1995).mkv",
        ])
        .await;
}
