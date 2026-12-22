//! Media tools: locating ffmpeg/ffprobe and reading file information.
//!
//! ffmpeg is always run as a separate process and never linked, so Watchip
//! itself carries no ffmpeg licence obligations.

pub mod cuda;
pub mod ebml;
pub mod ffmpeg;
pub mod keyframes;
pub mod language;
pub mod probe;
pub mod speech;

use std::ffi::OsString;
use std::path::Path;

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
