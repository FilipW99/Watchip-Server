//! Watching library folders, so new, changed and removed files are scanned
//! seconds after they appear rather than at the next full scan.
//!
//! Changes come from two places:
//!
//! - The operating system's change events (inotify, FSEvents,
//!   ReadDirectoryChangesW).
//! - Polling, for folders whose changes aren't reported: network shares
//!   (changes made by other computers never reach this one), folders shared
//!   into Docker Desktop or WSL, and folders that couldn't be watched. Every
//!   folder's modification time is checked, which is one cheap request per
//!   folder, and folders whose time changed are listed again to see what's
//!   new or gone.
//!
//! A changed path is scanned once nothing in it has changed for a few
//! seconds, since a file being copied keeps changing, and only the changed
//! paths are scanned. On polled folders, where a copy in progress reports
//! nothing, the files also have to look the same at two looks in a row.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use notify::{EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tokio::sync::{Notify, mpsc};
use tokio::time::MissedTickBehavior;
use walkdir::WalkDir;

use super::mounts::{self, Filesystem};
use super::parse;
use super::scanner::in_ignored_dir;
use super::{ScanOptions, scan_all, start_scan};
use crate::db::libraries;
use crate::state::AppState;

/// How often library folders are checked for having gone away or come back
/// (a drive unplugged, a share mounted again).
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// How long after a folder couldn't be watched to try again.
const RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// How long to wait for the filesystem before giving up for now. A network
/// share that stops answering can block for minutes.
const FILESYSTEM_TIMEOUT: Duration = Duration::from_secs(60);

/// Extensions of files in media folders that aren't worth a scan: artwork,
/// subtitles, metadata, and downloads in progress.
const OTHER_EXTENSIONS: &[&str] = &[
    "srt",
    "ass",
    "ssa",
    "vtt",
    "sub",
    "idx",
    "sup",
    "smi",
    "ttml",
    "jpg",
    "jpeg",
    "png",
    "webp",
    "gif",
    "bmp",
    "tbn",
    "nfo",
    "xml",
    "json",
    "txt",
    "md",
    "url",
    "db",
    "ini",
    "log",
    "part",
    "partial",
    "crdownload",
    "!qb",
    "tmp",
    "temp",
    "bak",
    "swp",
    "lock",
    "torrent",
    "nzb",
    "sfv",
    "par2",
    "md5",
    "sha1",
    "sha256",
    "mp3",
    "flac",
    "m4a",
    "aac",
    "ogg",
    "wav",
    "pdf",
    "zip",
    "rar",
    "7z",
    "ds_store",
    "lnk",
];

/// How one library folder is watched, as shown in Settings.
#[derive(Debug, Clone, Serialize)]
pub struct FolderWatch {
    pub path: String,
    /// The folder exists and can be read.
    pub available: bool,
    /// The operating system reports changes in it.
    pub events: bool,
    /// It's checked for changes this often (seconds).
    pub poll_seconds: Option<u64>,
    /// The filesystem, when known ("ext4", "nfs4", "smbfs").
    pub filesystem: Option<String>,
    /// A network share, or a folder shared into a virtual machine.
    pub remote: bool,
    /// Why changes aren't reported, when they should be.
    pub problem: Option<String>,
}

/// The watcher's side of the application state.
#[derive(Default)]
pub struct LibraryWatch {
    changed: Notify,
    folders: Mutex<HashMap<PathBuf, FolderWatch>>,
}

impl LibraryWatch {
    /// Tells the watcher that libraries were added, changed or removed.
    pub fn libraries_changed(&self) {
        self.changed.notify_one();
    }

    /// How a library's folders are watched; empty when they aren't.
    pub fn status(&self, paths: &[String]) -> Vec<FolderWatch> {
        let folders = self.folders.lock().unwrap();
        paths
            .iter()
            .filter_map(|path| folders.get(Path::new(path)).cloned())
            .collect()
    }
}

/// Starts watching library folders, unless turned off.
pub fn spawn(state: &AppState) {
    let config = &state.config.scanner;
    if !config.watch && config.poll_seconds == 0 {
        return;
    }
    let (watch, messages) = Watch::new(state.clone());
    tokio::spawn(watch.run(messages));
}

enum Message {
    Event(notify::Result<notify::Event>),
    Polled(Vec<PathBuf>),
}

/// What's mounted at a folder, to notice a drive or share being swapped.
type Identity = (u64, u64);

struct Folder {
    /// `None` while the folder isn't available.
    identity: Option<Identity>,
    filesystem: Option<Filesystem>,
    /// Change events are set up.
    watched: bool,
    problem: Option<String>,
    retry_at: Option<Instant>,
    /// Folders inside that were unmounted, which ended their change events.
    unmounted: Vec<PathBuf>,
}

struct Pending {
    changed_at: Instant,
    /// What the files looked like at the last look (polled folders).
    fingerprint: Option<u64>,
}

struct Watch {
    state: AppState,
    settle: Duration,
    poll: Option<Duration>,
    poll_all: bool,
    watcher: Option<Arc<Mutex<RecommendedWatcher>>>,
    /// Why change events can't be used at all.
    watcher_problem: Option<String>,
    folders: HashMap<PathBuf, Folder>,
    libraries: Vec<(i64, Vec<PathBuf>)>,
    /// Changed paths waiting to be scanned, by library.
    pending: HashMap<i64, HashMap<PathBuf, Pending>>,
    /// The folders the poller checks, and what they looked like.
    polled: Arc<Mutex<Vec<PathBuf>>>,
    trees: Arc<Mutex<HashMap<PathBuf, DirTree>>>,
    /// Past the start-up scan: folders added from now on are scanned again
    /// once they're watched, for what changed while they weren't.
    started: bool,
    /// Watchip's own folders, in case one is inside a library folder.
    own_dirs: Vec<PathBuf>,
    checks: Blocking,
    fingerprints: Blocking,
}

impl Watch {
    fn new(state: AppState) -> (Self, mpsc::UnboundedReceiver<Message>) {
        let config = state.config.scanner.clone();
        let (sender, messages) = mpsc::unbounded_channel();
        let (watcher, watcher_problem) = if config.watch {
            let events = sender.clone();
            // Opening and reading files (streaming them) isn't a change.
            let notify_config = notify::Config::default().with_event_kinds(EventKindMask::CORE);
            match RecommendedWatcher::new(
                move |event| {
                    let _ = events.send(Message::Event(event));
                },
                notify_config,
            ) {
                Ok(watcher) => (Some(Arc::new(Mutex::new(watcher))), None),
                Err(err) => {
                    tracing::warn!("can't watch library folders for changes: {err}");
                    (
                        None,
                        Some(format!("change events aren't available ({err})")),
                    )
                }
            }
        } else {
            (None, None)
        };
        let poll = (config.poll_seconds > 0).then(|| Duration::from_secs(config.poll_seconds));
        let polled = Arc::new(Mutex::new(Vec::new()));
        let trees = Arc::new(Mutex::new(HashMap::new()));
        if let Some(interval) = poll {
            spawn_poller(interval, polled.clone(), trees.clone(), sender);
        }
        let own_dirs = vec![
            state.paths.transcodes.clone(),
            state.paths.data_dir.join("cache"),
            state.paths.backups.clone(),
        ];
        let watch = Self {
            settle: Duration::from_secs(config.settle_seconds),
            poll,
            poll_all: config.poll_all,
            watcher,
            watcher_problem,
            folders: HashMap::new(),
            libraries: Vec::new(),
            pending: HashMap::new(),
            polled,
            trees,
            started: false,
            own_dirs,
            checks: Blocking::default(),
            fingerprints: Blocking::default(),
            state,
        };
        (watch, messages)
    }

    async fn run(mut self, mut messages: mpsc::UnboundedReceiver<Message>) {
        let state = self.state.clone();
        self.reload().await;
        // Now that changes are noticed, scan for what changed while Watchip
        // wasn't running.
        scan_all(&state).await;
        self.started = true;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_check = Instant::now();
        loop {
            tokio::select! {
                message = messages.recv() => match message {
                    Some(Message::Event(event)) => self.on_event(event).await,
                    Some(Message::Polled(paths)) => {
                        for path in paths {
                            self.mark(&path);
                        }
                    }
                    None => return,
                },
                () = state.watch.changed.notified() => self.reload().await,
                _ = tick.tick() => {
                    if last_check.elapsed() >= CHECK_INTERVAL {
                        last_check = Instant::now();
                        self.check_folders().await;
                    }
                    self.dispatch().await;
                }
            }
        }
    }

    /// Picks up added, changed and removed libraries.
    async fn reload(&mut self) {
        let list = match libraries::list(&self.state.db).await {
            Ok(list) => list,
            Err(err) => {
                tracing::error!("listing libraries to watch: {err:#}");
                return;
            }
        };
        self.libraries = list
            .into_iter()
            .map(|library| {
                (
                    library.id,
                    library.paths.iter().map(PathBuf::from).collect(),
                )
            })
            .collect();
        let ids: HashSet<i64> = self.libraries.iter().map(|(id, _)| *id).collect();
        self.pending.retain(|id, _| ids.contains(id));
        let wanted: HashSet<PathBuf> = self
            .libraries
            .iter()
            .flat_map(|(_, paths)| paths.iter().cloned())
            .collect();
        let gone: Vec<PathBuf> = self
            .folders
            .keys()
            .filter(|path| !wanted.contains(*path))
            .cloned()
            .collect();
        for path in gone {
            self.unwatch(&path).await;
            self.folders.remove(&path);
        }
        let mut added = Vec::new();
        for path in wanted {
            if !self.folders.contains_key(&path) {
                let folder = self.add_folder(&path).await;
                self.folders.insert(path.clone(), folder);
                added.push(path);
            }
        }
        self.publish().await;
        if self.started {
            // A new library's first scan may have started before it was
            // watched.
            for path in added {
                self.mark(&path);
            }
        }
    }

    async fn add_folder(&self, path: &Path) -> Folder {
        let probe = path.to_path_buf();
        let (identity, filesystem) =
            tokio::task::spawn_blocking(move || (identity(&probe), mounts::filesystem(&probe)))
                .await
                .unwrap_or((None, None));
        let mut folder = Folder {
            identity,
            filesystem,
            watched: false,
            problem: None,
            retry_at: None,
            unmounted: Vec::new(),
        };
        match &folder.filesystem {
            Some(filesystem) if filesystem.remote => tracing::info!(
                "{} is on a network share ({}); checking it for changes every {} seconds",
                path.display(),
                filesystem.kind,
                self.poll.map_or(0, |poll| poll.as_secs()),
            ),
            _ => {}
        }
        if folder.identity.is_some() {
            self.start_watching(path, &mut folder).await;
        } else {
            tracing::warn!(
                "library folder {} is not available; watching it once it is",
                path.display()
            );
        }
        folder
    }

    async fn start_watching(&self, path: &Path, folder: &mut Folder) {
        let Some(watcher) = self.watcher.clone() else {
            return;
        };
        let target = path.to_path_buf();
        let result = tokio::task::spawn_blocking(move || {
            let mut watcher = watcher.lock().unwrap();
            let _ = watcher.unwatch(&target);
            let result = watcher.watch(&target, RecursiveMode::Recursive);
            if result.is_err() {
                // Release the part that was set up, for other programs.
                let _ = watcher.unwatch(&target);
            }
            result
        })
        .await;
        match result {
            Ok(Ok(())) => {
                folder.watched = true;
                folder.problem = None;
                folder.retry_at = None;
                tracing::debug!("watching {} for changes", path.display());
            }
            Ok(Err(err)) => {
                let problem = describe(&err);
                tracing::warn!("can't watch {} for changes: {problem}", path.display());
                folder.watched = false;
                folder.problem = Some(problem);
                folder.retry_at = Some(Instant::now() + RETRY_INTERVAL);
            }
            Err(err) => {
                tracing::warn!("watching {} failed: {err}", path.display());
                folder.watched = false;
                folder.retry_at = Some(Instant::now() + RETRY_INTERVAL);
            }
        }
    }

    async fn unwatch(&self, path: &Path) {
        let Some(watcher) = self.watcher.clone() else {
            return;
        };
        let target = path.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            let _ = watcher.lock().unwrap().unwatch(&target);
        })
        .await;
    }

    /// Whether a folder is polled: when it's on a network share, when
    /// asked to poll everything, or when it should be watched but can't be.
    fn polled(&self, folder: &Folder) -> bool {
        self.poll.is_some()
            && (self.poll_all
                || folder.filesystem.as_ref().is_some_and(|f| f.remote)
                || (self.state.config.scanner.watch && !folder.watched))
    }

    /// Shares the folders' state with the poller and with Settings. A folder
    /// that starts being polled gets its first look right away, so changes
    /// from then on are seen.
    async fn publish(&mut self) {
        let poll_seconds = self.poll.map(|poll| poll.as_secs());
        let mut polled = Vec::new();
        let mut status = HashMap::new();
        for (path, folder) in &self.folders {
            let is_polled = self.polled(folder);
            if is_polled {
                polled.push(path.clone());
            }
            status.insert(
                path.clone(),
                FolderWatch {
                    path: path.to_string_lossy().into_owned(),
                    available: folder.identity.is_some(),
                    events: folder.watched,
                    poll_seconds: poll_seconds.filter(|_| is_polled),
                    filesystem: folder.filesystem.as_ref().map(|f| f.kind.clone()),
                    remote: folder.filesystem.as_ref().is_some_and(|f| f.remote),
                    problem: folder
                        .problem
                        .clone()
                        .or_else(|| self.watcher_problem.clone()),
                },
            );
        }
        *self.state.watch.folders.lock().unwrap() = status;
        let previous = std::mem::replace(&mut *self.polled.lock().unwrap(), polled.clone());
        let new: Vec<PathBuf> = polled
            .into_iter()
            .filter(|path| !previous.contains(path))
            .collect();
        if new.is_empty() {
            return;
        }
        let built = tokio::task::spawn_blocking(move || {
            new.into_iter()
                .filter_map(|path| DirTree::build(&path).map(|tree| (path, tree)))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let mut trees = self.trees.lock().unwrap();
        for (path, tree) in built {
            trees.insert(path, tree);
        }
    }

    async fn on_event(&mut self, event: notify::Result<notify::Event>) {
        let event = match event {
            Ok(event) => event,
            Err(err) => return self.on_error(err).await,
        };
        if event.kind.is_access() {
            return;
        }
        if event.info() == Some("unmount") {
            // The folder is now an empty mount point: scanning it would
            // remove its videos. Watch it again once the drive is back.
            for path in &event.paths {
                if let Some((root, folder)) = self
                    .folders
                    .iter_mut()
                    .find(|(root, _)| path.starts_with(root) && path != *root)
                {
                    tracing::info!(
                        "{} was unmounted; watching {} again once it's back",
                        path.display(),
                        root.display()
                    );
                    folder.unmounted.push(path.clone());
                }
            }
            return;
        }
        if event.need_rescan() {
            if event.paths.is_empty() {
                tracing::warn!("some changes in library folders weren't reported; scanning again");
                let watched: Vec<PathBuf> = self
                    .folders
                    .iter()
                    .filter(|(_, folder)| folder.watched)
                    .map(|(path, _)| path.clone())
                    .collect();
                for path in watched {
                    self.mark(&path);
                }
            } else {
                for path in &event.paths {
                    self.mark(path);
                }
            }
            return;
        }
        for path in &event.paths {
            if worth_a_look(path) {
                self.mark(path);
            }
        }
    }

    async fn on_error(&mut self, err: notify::Error) {
        tracing::warn!("watching library folders: {err}");
        if matches!(err.kind, notify::ErrorKind::MaxFilesWatch) {
            // Part of the folder isn't watched any more. Watch none of it
            // (freeing the rest for other programs) and poll it instead.
            let affected: Vec<PathBuf> = self
                .folders
                .iter()
                .filter(|(root, folder)| {
                    folder.watched
                        && (err.paths.is_empty() || err.paths.iter().any(|p| p.starts_with(root)))
                })
                .map(|(root, _)| root.clone())
                .collect();
            for root in affected {
                self.unwatch(&root).await;
                if let Some(folder) = self.folders.get_mut(&root) {
                    folder.watched = false;
                    folder.problem = Some(describe(&err));
                    folder.retry_at = Some(Instant::now() + RETRY_INTERVAL);
                }
                // Changes may have been missed in the meantime.
                self.mark(&root);
            }
            self.publish().await;
        }
        // Usually new folders that couldn't be watched: their contents
        // haven't been seen yet.
        for path in &err.paths {
            self.mark(path);
        }
    }

    /// Notes a changed path for the libraries it's in.
    fn mark(&mut self, path: &Path) {
        if self.own_dirs.iter().any(|dir| path.starts_with(dir)) {
            return;
        }
        let now = Instant::now();
        for (library_id, roots) in &self.libraries {
            let Some(root) = roots.iter().find(|root| path.starts_with(root)) else {
                continue;
            };
            if in_ignored_dir(root, path) {
                continue;
            }
            self.pending
                .entry(*library_id)
                .or_default()
                .entry(path.to_path_buf())
                .and_modify(|pending| pending.changed_at = now)
                .or_insert(Pending {
                    changed_at: now,
                    fingerprint: None,
                });
        }
    }

    /// Whether changes under `path` need checking by looking, since a copy
    /// in progress there reports nothing.
    fn needs_looking(&self, path: &Path) -> bool {
        self.folders
            .iter()
            .any(|(root, folder)| path.starts_with(root) && self.polled(folder))
    }

    /// Starts scans of the changed paths that have settled.
    async fn dispatch(&mut self) {
        let library_ids: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, pending)| !pending.is_empty())
            .map(|(id, _)| *id)
            .collect();
        for library_id in library_ids {
            if self.state.tasks.status(library_id).is_some() {
                // Scanning already; the changes wait for the next scan.
                continue;
            }
            let now = Instant::now();
            let Some(pending) = self.pending.get(&library_id) else {
                continue;
            };
            let mut ready: Vec<PathBuf> =
                latest_changes(pending.iter().map(|(path, p)| (path, p.changed_at)))
                    .into_iter()
                    .filter(|(_, changed_at)| now.duration_since(*changed_at) >= self.settle)
                    .map(|(path, _)| path)
                    .collect();
            let to_look_at: Vec<PathBuf> = ready
                .iter()
                .filter(|path| self.needs_looking(path))
                .cloned()
                .collect();
            if !to_look_at.is_empty() {
                let paths = to_look_at.clone();
                let Some(prints) = self
                    .fingerprints
                    .run(move || {
                        paths
                            .iter()
                            .map(|path| fingerprint(path))
                            .collect::<Vec<_>>()
                    })
                    .await
                else {
                    continue;
                };
                let pending = self.pending.entry(library_id).or_default();
                for (path, print) in to_look_at.iter().zip(prints) {
                    let Some(entry) = pending.get_mut(path) else {
                        continue;
                    };
                    if entry.fingerprint != Some(print) {
                        // Changed since the last look (or not looked at yet).
                        entry.fingerprint = Some(print);
                        entry.changed_at = now;
                        ready.retain(|p| p != path);
                    }
                }
            }
            if ready.is_empty() {
                continue;
            }
            let pending = self.pending.entry(library_id).or_default();
            pending.retain(|path, _| !ready.iter().any(|top| path.starts_with(top)));
            let options = ScanOptions {
                refresh_metadata: false,
                paths: Some(ready.clone()),
            };
            if !start_scan(&self.state, library_id, options) {
                // A scan started in the meantime: try again after it.
                let settled = now.checked_sub(self.settle).unwrap_or(now);
                for path in ready {
                    pending.insert(
                        path,
                        Pending {
                            changed_at: settled,
                            fingerprint: None,
                        },
                    );
                }
            }
        }
    }

    /// Notices folders going away and coming back, and watches again what
    /// stopped being watched.
    async fn check_folders(&mut self) {
        let folders: Vec<(PathBuf, Vec<PathBuf>)> = self
            .folders
            .iter()
            .map(|(path, folder)| (path.clone(), folder.unmounted.clone()))
            .collect();
        let Some(looks) = self
            .checks
            .run(move || {
                folders
                    .into_iter()
                    .map(|(path, unmounted)| {
                        let identity = identity(&path);
                        let filesystem = identity.and_then(|_| mounts::filesystem(&path));
                        let back: Vec<PathBuf> = unmounted
                            .into_iter()
                            .filter(|dir| has_entries(dir))
                            .collect();
                        (path, identity, filesystem, back)
                    })
                    .collect::<Vec<_>>()
            })
            .await
        else {
            return;
        };
        let mut changed = false;
        for (path, identity, filesystem, back) in looks {
            let Some(mut folder) = self.folders.remove(&path) else {
                continue;
            };
            let retry = folder
                .retry_at
                .is_some_and(|at| Instant::now() >= at && self.watcher.is_some());
            if identity != folder.identity {
                match (folder.identity, identity) {
                    (Some(_), None) => {
                        tracing::warn!("library folder {} is no longer available", path.display())
                    }
                    (None, Some(_)) => {
                        tracing::info!("library folder {} is available again", path.display())
                    }
                    _ => tracing::info!("library folder {} was mounted again", path.display()),
                }
                folder.identity = identity;
                folder.filesystem = filesystem.or(folder.filesystem);
                folder.unmounted.clear();
                folder.watched = false;
                self.unwatch(&path).await;
                if identity.is_some() {
                    self.start_watching(&path, &mut folder).await;
                    // Whatever changed while it was away.
                    self.mark(&path);
                }
                changed = true;
            } else if identity.is_some() && (!back.is_empty() || retry) {
                folder.unmounted.retain(|dir| !back.contains(dir));
                self.start_watching(&path, &mut folder).await;
                for dir in &back {
                    self.mark(dir);
                }
                if retry && folder.watched {
                    self.mark(&path);
                }
                changed = true;
            }
            self.folders.insert(path, folder);
        }
        if changed {
            self.publish().await;
        }
    }
}

/// Filesystem work off the async threads, for a share that may stop
/// answering: waiting gives up after a while, and nothing more is started
/// while a call is still stuck.
#[derive(Default)]
struct Blocking {
    busy: Arc<AtomicBool>,
}

impl Blocking {
    async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        if self.busy.swap(true, Ordering::SeqCst) {
            return None;
        }
        struct Done(Arc<AtomicBool>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let done = Done(self.busy.clone());
        let task = tokio::task::spawn_blocking(move || {
            let _done = done;
            work()
        });
        match tokio::time::timeout(FILESYSTEM_TIMEOUT, task).await {
            Ok(Ok(value)) => Some(value),
            _ => None,
        }
    }
}

/// Polls folders on an interval, sending the paths that changed.
fn spawn_poller(
    interval: Duration,
    folders: Arc<Mutex<Vec<PathBuf>>>,
    trees: Arc<Mutex<HashMap<PathBuf, DirTree>>>,
    sender: mpsc::UnboundedSender<Message>,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let wanted = folders.lock().unwrap().clone();
            let mut current = {
                let mut trees = trees.lock().unwrap();
                trees.retain(|root, _| wanted.contains(root));
                std::mem::take(&mut *trees)
            };
            let swept = tokio::task::spawn_blocking(move || {
                let mut changed = Vec::new();
                for root in wanted {
                    match current.get_mut(&root) {
                        Some(tree) => changed.extend(tree.sweep()),
                        None => {
                            // The first look only records what's there.
                            if let Some(tree) = DirTree::build(&root) {
                                current.insert(root, tree);
                            }
                        }
                    }
                }
                (current, changed)
            })
            .await;
            let Ok((current, changed)) = swept else {
                continue;
            };
            {
                // Trees built meanwhile (for newly polled folders) are newer.
                let mut trees = trees.lock().unwrap();
                for (root, tree) in current {
                    trees.entry(root).or_insert(tree);
                }
            }
            if !changed.is_empty() && sender.send(Message::Polled(changed)).is_err() {
                return;
            }
        }
    });
}

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Folder,
    Video {
        len: u64,
        modified: Option<SystemTime>,
    },
}

#[derive(Debug)]
struct DirState {
    modified: Option<SystemTime>,
    entries: HashMap<OsString, Entry>,
}

/// The folders and videos of a polled library folder, as last seen.
#[derive(Debug)]
struct DirTree {
    root: PathBuf,
    dirs: HashMap<PathBuf, DirState>,
}

impl DirTree {
    fn build(root: &Path) -> Option<Self> {
        if !root.is_dir() {
            return None;
        }
        let mut tree = Self {
            root: root.to_path_buf(),
            dirs: HashMap::new(),
        };
        tree.add(root);
        Some(tree)
    }

    /// Records a folder and everything in it.
    fn add(&mut self, dir: &Path) {
        let walker = WalkDir::new(dir)
            .follow_links(true)
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !entry.file_type().is_dir()
                    || !parse::is_ignored_dir(&entry.file_name().to_string_lossy())
            });
        for entry in walker {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Some(kind) = entry_kind(path, entry.file_type().is_dir(), || {
                let metadata = entry.metadata().ok()?;
                Some((metadata.len(), metadata.modified().ok()))
            }) else {
                continue;
            };
            if kind == Entry::Folder {
                let modified = entry.metadata().ok().and_then(|m| m.modified().ok());
                self.dirs.insert(
                    path.to_path_buf(),
                    DirState {
                        modified,
                        entries: HashMap::new(),
                    },
                );
            }
            if entry.depth() > 0
                && let Some(parent) = path.parent().and_then(|p| self.dirs.get_mut(p))
            {
                parent
                    .entries
                    .insert(entry.file_name().to_os_string(), kind);
            }
        }
    }

    fn remove(&mut self, dir: &Path) {
        self.dirs.retain(|path, _| !path.starts_with(dir));
    }

    /// Looks for changes since the last sweep: the paths of videos and
    /// folders that appeared, changed or went away.
    fn sweep(&mut self) -> Vec<PathBuf> {
        if !self.root.is_dir() {
            // Offline; nothing can be told until it's back.
            return Vec::new();
        }
        let mut changed = Vec::new();
        let mut dirs: Vec<PathBuf> = self.dirs.keys().cloned().collect();
        dirs.sort();
        for dir in dirs {
            let Some(state) = self.dirs.get(&dir) else {
                // Went away with a folder above it.
                continue;
            };
            // A folder that's gone shows in the listing of the one above.
            let Ok(metadata) = std::fs::metadata(&dir) else {
                continue;
            };
            let modified = metadata.modified().ok();
            if modified.is_some() && modified == state.modified {
                continue;
            }
            let Some(entries) = list_dir(&dir) else {
                // Try again next time.
                continue;
            };
            let old = std::mem::replace(
                self.dirs.get_mut(&dir).expect("checked above"),
                DirState {
                    modified,
                    entries: entries.clone(),
                },
            )
            .entries;
            for (name, entry) in &entries {
                let before = old.get(name);
                if before == Some(entry) {
                    continue;
                }
                let path = dir.join(name);
                if before == Some(&Entry::Folder) {
                    self.remove(&path);
                }
                if *entry == Entry::Folder {
                    self.add(&path);
                }
                changed.push(path);
            }
            for (name, entry) in &old {
                if !entries.contains_key(name) {
                    let path = dir.join(name);
                    if *entry == Entry::Folder {
                        self.remove(&path);
                    }
                    changed.push(path);
                }
            }
        }
        changed
    }
}

/// What a folder holds that matters: folders, and videos with their size
/// and time. `None` when the listing fails partway.
fn list_dir(dir: &Path) -> Option<HashMap<OsString, Entry>> {
    let mut entries = HashMap::new();
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = if file_type.is_symlink() {
            path.is_dir()
        } else {
            file_type.is_dir()
        };
        if is_dir && parse::is_ignored_dir(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let metadata = || {
            let metadata = std::fs::metadata(&path).ok()?;
            Some((metadata.len(), metadata.modified().ok()))
        };
        if let Some(kind) = entry_kind(&path, is_dir, metadata) {
            entries.insert(entry.file_name(), kind);
        }
    }
    Some(entries)
}

/// What an entry of a folder counts as. `size_and_time` is only asked for
/// videos.
fn entry_kind(
    path: &Path,
    is_dir: bool,
    size_and_time: impl FnOnce() -> Option<(u64, Option<SystemTime>)>,
) -> Option<Entry> {
    if is_dir {
        return Some(Entry::Folder);
    }
    if !parse::is_video_file(path) || parse::is_ignored_file(path) {
        return None;
    }
    let (len, modified) = size_and_time()?;
    Some(Entry::Video { len, modified })
}

/// The outermost of the changed paths, each with the latest change in or
/// under it: a folder waits until everything in it has settled.
fn latest_changes<'a>(
    changes: impl Iterator<Item = (&'a PathBuf, Instant)>,
) -> Vec<(PathBuf, Instant)> {
    let mut changes: Vec<(&PathBuf, Instant)> = changes.collect();
    // Paths sort component by component: a folder comes right before what's
    // in it.
    changes.sort_by(|a, b| a.0.cmp(b.0));
    let mut outermost: Vec<(PathBuf, Instant)> = Vec::new();
    for (path, changed_at) in changes {
        match outermost.last_mut() {
            Some((top, latest)) if path.starts_with(&*top) => *latest = (*latest).max(changed_at),
            _ => outermost.push((path.clone(), changed_at)),
        }
    }
    outermost
}

/// Changes worth a scan: videos and folders, not artwork, subtitles or
/// downloads in progress.
fn worth_a_look(path: &Path) -> bool {
    if parse::is_video_file(path) {
        return true;
    }
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => !OTHER_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()),
        // Folders, mostly.
        None => true,
    }
}

/// The videos under a path, with their sizes and times, as one number.
fn fingerprint(path: &Path) -> u64 {
    let mut files: Vec<(PathBuf, u64, Option<SystemTime>)> = WalkDir::new(path)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && parse::is_video_file(entry.path()))
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((
                entry.path().to_path_buf(),
                metadata.len(),
                metadata.modified().ok(),
            ))
        })
        .collect();
    files.sort();
    let mut hasher = DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

fn identity(path: &Path) -> Option<Identity> {
    let metadata = std::fs::metadata(path).ok().filter(|m| m.is_dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Some((metadata.creation_time(), 0))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        Some((0, 0))
    }
}

fn has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

fn describe(err: &notify::Error) -> String {
    match &err.kind {
        notify::ErrorKind::MaxFilesWatch if cfg!(target_os = "linux") => {
            "the system's limit on watched folders was reached \
             (raise fs.inotify.max_user_watches)"
                .to_string()
        }
        notify::ErrorKind::MaxFilesWatch => {
            "the system's limit on watched folders was reached".to_string()
        }
        notify::ErrorKind::Io(err) => err.to_string(),
        notify::ErrorKind::Generic(text) => text.clone(),
        _ => notify::Error::new(clone_kind(&err.kind)).to_string(),
    }
}

/// `notify::ErrorKind` isn't `Clone` (it can hold an `io::Error`).
fn clone_kind(kind: &notify::ErrorKind) -> notify::ErrorKind {
    match kind {
        notify::ErrorKind::PathNotFound => notify::ErrorKind::PathNotFound,
        notify::ErrorKind::WatchNotFound => notify::ErrorKind::WatchNotFound,
        notify::ErrorKind::WatchStartFailed => notify::ErrorKind::WatchStartFailed,
        notify::ErrorKind::MaxFilesWatch => notify::ErrorKind::MaxFilesWatch,
        other => notify::ErrorKind::Generic(format!("{other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_everything_in_a_folder() {
        let start = Instant::now();
        let later = start + Duration::from_secs(10);
        let paths = [
            PathBuf::from("/media/Movies/Heat (1995)"),
            PathBuf::from("/media/Movies/Heat (1995)/Heat (1995).mkv"),
            PathBuf::from("/media/Movies/Heat (1995) Extended.mkv"),
            PathBuf::from("/media/Movies/Alien (1979).mkv"),
        ];
        let changes = [start, later, start, start];
        let result = latest_changes(paths.iter().zip(changes));
        assert_eq!(
            result,
            vec![
                (paths[3].clone(), start),
                (paths[0].clone(), later),
                (paths[2].clone(), start),
            ]
        );
    }

    #[test]
    fn skips_artwork_and_partial_downloads() {
        assert!(worth_a_look(Path::new("/m/Heat (1995)/Heat (1995).mkv")));
        assert!(worth_a_look(Path::new("/m/Heat (1995)")));
        assert!(worth_a_look(Path::new("/m/Show.S01.1080p.WEB-DL")));
        assert!(!worth_a_look(Path::new("/m/Heat (1995)/poster.jpg")));
        assert!(!worth_a_look(Path::new(
            "/m/Heat (1995)/Heat (1995).en.srt"
        )));
        assert!(!worth_a_look(Path::new(
            "/m/Heat (1995)/Heat (1995).mkv.part"
        )));
        assert!(!worth_a_look(Path::new("/m/Heat (1995)/movie.nfo")));
    }

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; bytes]).unwrap();
    }

    fn sorted(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
        paths.sort();
        paths
    }

    /// Folder times have a resolution of a second or two on some
    /// filesystems; make sure each step's changes get a new time.
    fn touch_dir(dir: &Path, seconds: u64) {
        let time = SystemTime::now() + Duration::from_secs(seconds);
        if let Ok(file) = std::fs::File::open(dir) {
            let _ = file.set_modified(time);
        }
    }

    #[test]
    fn polling_finds_new_changed_and_removed_videos() {
        let media = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(media.path()).unwrap();
        write(&root.join("Heat (1995)/Heat (1995).mkv"), 10);
        write(&root.join("Heat (1995)/poster.jpg"), 10);
        write(&root.join("Old (2021).mkv"), 10);
        let mut tree = DirTree::build(&root).unwrap();
        assert!(tree.sweep().is_empty(), "nothing changed yet");

        // A new folder with a video, a new video, and a removed one.
        write(&root.join("Alien (1979)/Alien (1979).mkv"), 10);
        write(&root.join("Heat (1995)/Heat (1995) Extended.mkv"), 10);
        std::fs::remove_file(root.join("Old (2021).mkv")).unwrap();
        touch_dir(&root, 2);
        touch_dir(&root.join("Heat (1995)"), 2);
        assert_eq!(
            sorted(tree.sweep()),
            sorted(vec![
                root.join("Alien (1979)"),
                root.join("Heat (1995)/Heat (1995) Extended.mkv"),
                root.join("Old (2021).mkv"),
            ])
        );
        assert!(tree.sweep().is_empty(), "changes are reported once");

        // A video in the new folder is found too.
        write(
            &root.join("Alien (1979)/Alien (1979) Director's Cut.mkv"),
            10,
        );
        touch_dir(&root.join("Alien (1979)"), 4);
        assert_eq!(
            tree.sweep(),
            vec![root.join("Alien (1979)/Alien (1979) Director's Cut.mkv")]
        );

        // Artwork doesn't count; a folder removed with everything in it does.
        write(&root.join("Alien (1979)/fanart.jpg"), 10);
        touch_dir(&root.join("Alien (1979)"), 6);
        assert!(tree.sweep().is_empty());
        std::fs::remove_dir_all(root.join("Alien (1979)")).unwrap();
        touch_dir(&root, 8);
        assert_eq!(tree.sweep(), vec![root.join("Alien (1979)")]);
        assert!(!tree.dirs.contains_key(&root.join("Alien (1979)")));
    }

    #[test]
    fn fingerprints_change_with_the_files() {
        let media = tempfile::tempdir().unwrap();
        let dir = media.path().join("Heat (1995)");
        write(&dir.join("Heat (1995).mkv"), 10);
        let first = fingerprint(&dir);
        assert_eq!(fingerprint(&dir), first);
        write(&dir.join("poster.jpg"), 10);
        assert_eq!(fingerprint(&dir), first, "only videos count");
        write(&dir.join("Heat (1995).mkv"), 20);
        assert_ne!(fingerprint(&dir), first);
        assert_eq!(
            fingerprint(&media.path().join("missing")),
            fingerprint(&media.path().join("also missing"))
        );
    }
}
