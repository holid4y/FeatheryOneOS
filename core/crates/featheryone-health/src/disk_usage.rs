//! Disk space: a direct `statvfs` with the thresholds and texts below (10% on the NVMe, 5% on
//! the HDD, error below half the minimum), with the `kind` of disk the mobile app uses.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::{Level, Problem};

/// The sizes that matter: total and free, counted like Python's `shutil.disk_usage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub total: u64,
    pub free: u64,
}

/// Python's `os.path.ismount`: a device different from the parent's, or the root itself.
pub fn is_mount(path: &Path) -> bool {
    let Ok(here) = fs::symlink_metadata(path) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return true;
    };
    let Ok(parent_meta) = fs::symlink_metadata(parent) else {
        return false;
    };
    here.dev() != parent_meta.dev() || here.ino() == parent_meta.ino()
}

/// The `statvfs` of the path, using the space available to unprivileged callers as free.
pub fn usage_of(path: &Path) -> Option<Usage> {
    let stats = rustix::fs::statvfs(path).ok()?;
    let unit = stats.f_frsize.max(1);
    Some(Usage {
        total: stats.f_blocks.saturating_mul(unit),
        free: stats.f_bavail.saturating_mul(unit),
    })
}

/// Bytes as gigabytes (GiB); callers format with `{:.0}`, which rounds to the nearest integer.
fn round_gb(bytes: u64) -> f64 {
    (bytes as f64) / 1024.0 / 1024.0 / 1024.0
}

/// The middle of the almost-full text, between the label and the free space; the shadow
/// comparison uses it to find the disk label in the legacy script's problem.
pub const ALMOST_FULL: &str = " almost full: ";

/// The disk label in a problem text, so the shadow comparison can check the ok line of the
/// same disk.
pub fn label_of_problem(text: &str) -> Option<&str> {
    let (label, rest) = text.split_once(ALMOST_FULL)?;
    if rest.contains(" GB free") && !label.is_empty() {
        Some(label)
    } else {
        None
    }
}

/// The almost-full problem, when the free space is below the minimum; `None` means plenty of
/// room.
pub fn problem(label: &str, min_pct: f64, usage: &Usage) -> Option<Problem> {
    let free_pct = (usage.free as f64) * 100.0 / (usage.total as f64);
    if free_pct >= min_pct {
        return None;
    }
    let level = if free_pct < min_pct / 2.0 {
        Level::Error
    } else {
        Level::Warning
    };
    Some(Problem {
        level,
        text: format!(
            "{label}{ALMOST_FULL}{:.0} GB free ({:.0}%)",
            round_gb(usage.free),
            free_pct
        ),
        fix: "flatpak uninstall --unused; sudo dnf autoremove; empty the trash and ~/Downloads"
            .to_owned(),
        kind: "disk".to_owned(),
    })
}

/// The ok line: how many GB are free.
pub fn ok_line(label: &str, free: u64) -> String {
    format!("{label}: {:.0} GB free", round_gb(free))
}
