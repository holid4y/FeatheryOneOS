//! The shell reload: the same steps as the existing `caelestia-icon-refresh`, with the restart
//! dispatched through Hyprland (so the shell inherits the session environment) straight to
//! its request socket, with no subprocess. The waits (20 s settling, screen unlocked, game
//! closed) are left to the daemon, which has the events and the game state.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::rule::IntegrityError;

/// The system icon index, which a dnf install/remove rewrites.
pub const SYSTEM_CACHE: &str = "/usr/share/icons/hicolor/icon-theme.cache";
/// The user's icon index, rewritten by the user's gtk-update-icon-cache.
const USER_CACHE: &str = ".local/share/icons/hicolor/icon-theme.cache";

/// The two `icon-theme.cache` files the rule watches.
pub fn caches(home: &Path) -> [PathBuf; 2] {
    [PathBuf::from(SYSTEM_CACHE), home.join(USER_CACHE)]
}

/// The shell the reload drives, through the `caelestia` CLI.
pub struct Shell {
    /// The absolute path of the `caelestia` CLI.
    pub caelestia: PathBuf,
}

impl Shell {
    /// `caelestia shell lock isLocked`: only "true" means locked, as in the existing script.
    pub fn is_locked(&self) -> Result<bool, IntegrityError> {
        let out = Command::new(&self.caelestia)
            .args(["shell", "lock", "isLocked"])
            .output()
            .map_err(IntegrityError::io("run caelestia", &self.caelestia))?;
        Ok(String::from_utf8_lossy(&out.stdout).trim() == "true")
    }

    /// `caelestia shell -k`, tolerant like the script's `|| true`: the shell may already have
    /// exited.
    pub fn kill(&self) {
        let _ = Command::new(&self.caelestia)
            .args(["shell", "-k"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Dispatches the restart through Hyprland, the same `eval` the existing script uses, with no
/// subprocess: the command goes to the request socket and the shell starts up inheriting the
/// session environment. Reads the reply (`ok`) before closing so the compositor does not drop the
/// client before processing the request.
pub fn restart(socket: &Path) -> Result<(), IntegrityError> {
    let mut stream =
        UnixStream::connect(socket).map_err(IntegrityError::io("connect to Hyprland", socket))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(b"eval hl.dispatch(hl.dsp.exec_cmd(\"caelestia shell -d\"))")
        .map_err(IntegrityError::io("dispatch the restart", socket))?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(IntegrityError::io("close the request", socket))?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(IntegrityError::io("read Hyprland reply", socket))?;
    let trimmed = reply.trim();
    if !trimmed.is_empty() && trimmed != "ok" {
        return Err(IntegrityError::io("Hyprland reply", socket)(
            io::Error::other(trimmed.to_owned()),
        ));
    }
    Ok(())
}
