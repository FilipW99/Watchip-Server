//! Playback sessions: what a client is playing and how.
//!
//! Starting playback (an authenticated API call) creates a session with an
//! unguessable id. Stream URLs contain that id instead of the user's token,
//! so `<video>` elements and native HLS players, which can't send headers,
//! can fetch them.

pub mod decision;
pub mod hls;
pub mod keyframes;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::Serialize;

use crate::subtitles::SubtitleTrack;
use crate::util::{now, random_id};
use decision::PlayMethod;
use hls::HlsStream;

/// Sessions untouched for this long are removed.
const SESSION_TTL_SECS: i64 = 12 * 60 * 60;

pub struct PlaySession {
    pub id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub file_id: i64,
    pub file_path: PathBuf,
    pub method: PlayMethod,
    pub hls: Option<HlsStream>,
    /// Text subtitles listed in the HLS playlist, for players that show
    /// them themselves (an Apple TV over AirPlay).
    pub renditions: Option<Renditions>,
    /// The file's subtitle tracks; updated when subtitles are downloaded.
    subtitles: RwLock<Vec<SubtitleTrack>>,
    pub created_at: i64,
    last_access: AtomicI64,
}

impl PlaySession {
    pub fn subtitles(&self) -> Vec<SubtitleTrack> {
        self.subtitles.read().unwrap().clone()
    }

    pub fn set_subtitles(&self, tracks: Vec<SubtitleTrack>) {
        *self.subtitles.write().unwrap() = tracks;
    }

    pub fn touch(&self) {
        self.last_access.store(now(), Ordering::Relaxed);
    }

    fn last_access(&self) -> i64 {
        let own = self.last_access.load(Ordering::Relaxed);
        self.hls.as_ref().map_or(own, |h| own.max(h.last_access()))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub user_id: i64,
    pub item_id: i64,
    pub method: PlayMethod,
    pub created_at: i64,
    pub last_access: i64,
}

pub struct PlaybackManager {
    sessions: Mutex<HashMap<String, Arc<PlaySession>>>,
    transcode_root: PathBuf,
}

/// How an HLS playlist lists the text subtitle tracks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Renditions {
    /// The track shown unless the viewer picks another.
    pub default: Option<String>,
}

/// Details for a new session; `hls` is set for transcoded playback.
pub struct NewSession {
    pub user_id: i64,
    pub item_id: i64,
    pub file_id: i64,
    pub file_path: PathBuf,
    pub hls: Option<(hls::TranscodePlan, f64, hls::Transcoder)>,
    pub subtitles: Vec<SubtitleTrack>,
    /// List the text subtitles in the HLS playlist.
    pub renditions: Option<Renditions>,
}

impl PlaybackManager {
    pub fn new(transcode_root: PathBuf) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            transcode_root,
        }
    }

    pub fn create(&self, new: NewSession) -> Arc<PlaySession> {
        let id = random_id(16);
        let (method, hls) = match new.hls {
            Some((plan, duration, transcoder)) => (
                PlayMethod::Hls,
                Some(HlsStream::new(
                    self.transcode_root.join(&id),
                    new.file_path.clone(),
                    plan,
                    duration,
                    transcoder,
                )),
            ),
            None => (PlayMethod::Direct, None),
        };
        let session = Arc::new(PlaySession {
            id: id.clone(),
            user_id: new.user_id,
            item_id: new.item_id,
            file_id: new.file_id,
            file_path: new.file_path,
            method,
            renditions: hls.as_ref().and(new.renditions),
            hls,
            subtitles: RwLock::new(new.subtitles),
            created_at: now(),
            last_access: AtomicI64::new(now()),
        });
        self.sessions.lock().unwrap().insert(id, session.clone());
        session
    }

    pub fn get(&self, id: &str) -> Option<Arc<PlaySession>> {
        let session = self.sessions.lock().unwrap().get(id).cloned();
        if let Some(session) = &session {
            session.touch();
        }
        session
    }

    pub async fn stop(&self, id: &str) -> bool {
        let session = self.sessions.lock().unwrap().remove(id);
        match session {
            Some(session) => {
                if let Some(hls) = &session.hls {
                    hls.shutdown().await;
                }
                true
            }
            None => false,
        }
    }

    pub fn list(&self) -> Vec<SessionSummary> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .map(|s| SessionSummary {
                id: s.id.clone(),
                user_id: s.user_id,
                item_id: s.item_id,
                method: s.method,
                created_at: s.created_at,
                last_access: s.last_access(),
            })
            .collect()
    }

    /// Periodic housekeeping for transcodes and expired sessions.
    async fn maintain(&self, idle_timeout_secs: u64) {
        let sessions: Vec<Arc<PlaySession>> =
            self.sessions.lock().unwrap().values().cloned().collect();
        let cutoff = now() - SESSION_TTL_SECS;
        for session in sessions {
            if session.last_access() < cutoff {
                self.stop(&session.id).await;
            } else if let Some(hls) = &session.hls {
                hls.maintain(idle_timeout_secs).await;
            }
        }
    }

    /// Stops every transcode, e.g. on shutdown.
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.sessions.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.stop(&id).await;
        }
    }
}

/// Runs housekeeping every few seconds for the lifetime of the server.
pub fn spawn_maintenance(manager: Arc<PlaybackManager>, idle_timeout_secs: u64) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        loop {
            interval.tick().await;
            manager.maintain(idle_timeout_secs).await;
        }
    });
}

/// Removes transcode folders left behind by a previous run. Only folders
/// named like session ids are touched, in case the transcode directory is
/// shared with other programs.
pub fn clean_transcode_root(root: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_session_dir = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.len() == 32 && name.chars().all(|c| c.is_ascii_hexdigit()));
        if is_session_dir && path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}
