//! Waywallen, the session wallpaper. `pgrep -x` says whether it is running, the relaunch is a
//! dispatcher call over the Hyprland request socket (no `hyprctl`), and after 5 s `pgrep` runs
//! again to confirm.

use std::path::Path;
use std::time::Duration;

use crate::{Level, Outcome, Problem};

/// How long to wait after the relaunch before running `pgrep` again.
pub const RELAUNCH_WAIT: Duration = Duration::from_secs(5);

/// The problem, with the path to fix it.
pub fn problem() -> Problem {
    Problem {
        level: Level::Warning,
        text: "Waywallen (wallpaper) is not running".into(),
        fix: "~/.local/bin/waywallen-start".into(),
        kind: String::new(),
    }
}

/// The fixed entry.
pub const REOPENED: &str = "Waywallen (wallpaper) was closed; reopened";

/// The relaunch request for the request socket: a single-argument dispatcher call.
pub fn relaunch_request(home: &Path) -> String {
    format!(
        "dispatch hl.dsp.exec_cmd(\"{}/.local/bin/waywallen-start\")",
        home.display()
    )
}

/// The pure check: running is silent (no ok line); closed and back again is fixed; closed and
/// still down, or no fix attempted (shadow mode), is the warning.
pub fn check(outcome: &mut Outcome, running_before: bool, running_after: Option<bool>) {
    if running_before {
        return;
    }
    match running_after {
        Some(true) => outcome.fixed(REOPENED),
        _ => outcome.problems.push(problem()),
    }
}
