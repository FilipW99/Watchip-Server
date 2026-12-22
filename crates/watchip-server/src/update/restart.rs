//! Starting the new version after an update.

use std::path::Path;

use anyhow::Context;

/// Runs `program` in place of this process, with the same arguments and
/// environment. Call it after the server has stopped.
///
/// On Linux and macOS the process is replaced and keeps its process id, so a
/// service manager (systemd, launchd) or the terminal it runs in sees no
/// change. Windows can't replace a running process: the new version starts
/// as a new process with the same console, and this one exits.
pub fn restart(program: &Path) -> anyhow::Result<()> {
    let mut command = std::process::Command::new(program);
    command.args(std::env::args_os().skip(1));
    tracing::info!("starting {}", program.display());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Only returns if it failed.
        let err = command.exec();
        Err(err).with_context(|| format!("starting {}", program.display()))
    }
    #[cfg(not(unix))]
    {
        command
            .spawn()
            .with_context(|| format!("starting {}", program.display()))?;
        Ok(())
    }
}
