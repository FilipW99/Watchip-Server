//! Media tools: locating ffmpeg/ffprobe and reading file information.
//!
//! ffmpeg is always run as a separate process and never linked, so Watchip
//! itself carries no ffmpeg licence obligations.

pub mod chapters;
pub mod credits;
pub mod cuda;
pub mod ebml;
pub mod ffmpeg;
pub mod fingerprint;
pub mod keyframes;
pub mod language;
pub mod probe;
pub mod speech;

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use sha2::{Digest, Sha256};

use tokio::process::Command;

/// Formats a path as an ffmpeg input/output URL. The `file:` prefix stops
/// ffmpeg from reading names containing ':' as a protocol.
pub fn ffmpeg_file_arg(path: &Path) -> OsString {
    let mut arg = OsString::from("file:");
    arg.push(path.as_os_str());
    arg
}

/// A command that won't open a console window on Windows and is killed when
/// its handle is dropped.
pub fn background_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Identifies a version of a file: a hash of its path, its size and its
/// modification time.
pub async fn file_key(path: &Path) -> anyhow::Result<String> {
    let metadata = tokio::fs::metadata(path)
        .await
        .with_context(|| format!("reading {}", path.display()))?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    Ok(format!(
        "{}-{}-{mtime}",
        hex::encode(&digest[..8]),
        metadata.len()
    ))
}

/// Marks a cached file as recently used, so cleaning keeps it.
pub fn touch(path: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

/// Deletes the files in `dir` that haven't been used (see `touch`) for
/// longer than `keep`.
pub async fn remove_unused(dir: &Path, keep: Duration) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let age = entry
            .metadata()
            .await
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if age.is_some_and(|age| age > keep) {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}
