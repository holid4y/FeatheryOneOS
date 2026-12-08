//! The HDD and the Windows C: drive, checked through their mount units on the system bus:
//! mounted is the HDD's ok line (C: stays silent, so the healthy report is unchanged),
//! unmounted triggers the NTFS repair through the root service, with chkdsk in the text.

use std::path::Path;

use featheryone::root::NtfsVolume;
use zbus::Connection;

use crate::systemd;
use crate::{Level, Outcome, Problem};

/// The text for a mounted HDD.
pub fn hdd_ok_line() -> &'static str {
    "HDD mounted"
}

/// The start of the line for the HDD back after ntfsfix (the end is the chkdsk for its letter).
pub const HDD_FIXED_PREFIX: &str =
    "HDD was not mounted (inconsistent NTFS); ntfsfix applied and mounted.";

/// The end of the text for an HDD that did not mount, after the name.
pub const HDD_PROBLEM_SUFFIX: &str = " did not mount (no SteamLibrary and no wallpaper)";

/// The HDD's chkdsk command in Windows: with the manifest's drive letter, or without one.
fn hdd_chkdsk(letter: &str) -> String {
    if letter.is_empty() {
        "chkdsk /f on the HDD drive letter".to_owned()
    } else {
        format!("chkdsk {letter} /f")
    }
}

/// An NTFS volume as it appears in the warnings: the volume, the device for a manual ntfsfix
/// and, for the HDD, its drive letter in Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub volume: NtfsVolume,
    pub device: String,
    pub letter: String,
}

impl Shown {
    /// The volume as the fstab declares it; `None` when the fstab does not list it as NTFS (the
    /// health check only cares about mount points the system really mounts). The device is the
    /// real path behind the `/dev/disk` link, or the raw fstab source when the link does not
    /// exist right now.
    pub fn from_fstab(
        volume: NtfsVolume,
        fstab: &str,
        dev_root: &Path,
        letter: &str,
    ) -> Option<Self> {
        let source = volume.fstab_source(fstab)?;
        let device = featheryone::root::source_device(&source, dev_root)
            .map(|link| {
                std::fs::canonicalize(&link)
                    .unwrap_or(link)
                    .display()
                    .to_string()
            })
            .unwrap_or(source);
        Some(Self {
            volume,
            device,
            letter: letter.to_owned(),
        })
    }
}

/// The HDD back after ntfsfix, with chkdsk in the text.
pub fn hdd_fixed_line(hdd: &Shown) -> String {
    format!(
        "{HDD_FIXED_PREFIX} In Windows, run: {}",
        hdd_chkdsk(&hdd.letter)
    )
}

/// The HDD that did not mount, with the repair for Windows and Linux.
pub fn hdd_problem(hdd: &Shown) -> Problem {
    Problem {
        level: Level::Error,
        text: format!("{}{HDD_PROBLEM_SUFFIX}", hdd.volume.label()),
        fix: format!(
            "In Windows: {} (and reboot twice). In Linux: sudo ntfsfix {} && sudo systemctl start \"{}\"",
            hdd_chkdsk(&hdd.letter),
            hdd.device,
            hdd.volume.mount_unit()
        ),
        kind: String::new(),
    }
}

/// C: back after ntfsfix; the wallpaper does not live on it, so Waywallen is not relaunched
/// here (unlike the HDD).
pub fn windows_fixed_line() -> &'static str {
    "Windows C: was not mounted (inconsistent NTFS); ntfsfix applied and mounted. In Windows, run: chkdsk C: /f"
}

/// C: did not mount: a warning with the chkdsk command for C:.
pub fn windows_problem(windows: &Shown) -> Problem {
    Problem {
        level: Level::Error,
        text: "Windows C: did not mount (no dual-boot files)".into(),
        fix: format!(
            "In Windows: chkdsk C: /f (and reboot twice). In Linux: sudo ntfsfix {} && sudo systemctl start \"{}\"",
            windows.device,
            windows.volume.mount_unit()
        ),
        kind: String::new(),
    }
}

/// Asks whether a volume is mounted, through its unit on the system bus.
pub async fn is_mounted(
    system_bus: Option<&Connection>,
    volume: &NtfsVolume,
) -> Result<bool, String> {
    systemd::mount_active(system_bus, &volume.mount_unit()).await
}

/// What the check of a volume concluded, so the driver can compose the ok line, the repaired
/// line and the problem with the extras of each volume.
#[derive(Debug, PartialEq)]
pub enum MountVerdict {
    /// It was already mounted.
    Mounted,
    /// Unmounted, repaired and mounted again.
    Fixed,
    /// Unmounted and no repair worked.
    StillUnmounted,
}

/// The check of a volume: the unit, the repair in active mode through the root service, and
/// the state again. In shadow mode the repair does not run, so the verdict is the problem
/// itself.
pub async fn check(
    system_bus: Option<&Connection>,
    volume: &NtfsVolume,
    fixes: bool,
    root: &crate::root_client::Root,
) -> Result<MountVerdict, String> {
    if is_mounted(system_bus, volume).await? {
        return Ok(MountVerdict::Mounted);
    }
    if !fixes {
        return Ok(MountVerdict::StillUnmounted);
    }
    // The whole ntfs-dirty-fix flow lives in the root service: a once-per-boot stamp, ntfsfix
    // without -d, udevadm and the mount again.
    let asked = root
        .ask(&featheryone::root::RootAction::DiskNtfsFix {
            volume: volume.clone(),
        })
        .await;
    let recovered = asked.is_ok() && is_mounted(system_bus, volume).await?;
    Ok(if recovered {
        MountVerdict::Fixed
    } else {
        MountVerdict::StillUnmounted
    })
}

/// Which of the two volumes: each has its own text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Hdd,
    Windows,
}

/// Turns the verdict into the volume's lines in the report; the ok for C: is silence.
pub fn report(outcome: &mut Outcome, role: Role, shown: &Shown, verdict: MountVerdict) {
    match (role, verdict) {
        (Role::Hdd, MountVerdict::Mounted) => outcome.ok(hdd_ok_line()),
        (Role::Hdd, MountVerdict::Fixed) => outcome.fixed(hdd_fixed_line(shown)),
        (Role::Hdd, MountVerdict::StillUnmounted) => outcome.problems.push(hdd_problem(shown)),
        (Role::Windows, MountVerdict::Mounted) => {}
        (Role::Windows, MountVerdict::Fixed) => outcome.fixed(windows_fixed_line()),
        (Role::Windows, MountVerdict::StillUnmounted) => {
            outcome.problems.push(windows_problem(shown));
        }
    }
}
