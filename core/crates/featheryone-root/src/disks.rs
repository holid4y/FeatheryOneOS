//! Disk and journal actions of the root service; the `health` module owns the logic. The reads
//! (smartctl, btrfs) return the raw result for the caller to interpret; the NTFS repair uses a
//! once-per-boot stamp, `ntfsfix` without `-d`, and remounts through the systemd D-Bus API.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use featheryone::log::{log, Priority};
use featheryone::root::{source_device, NtfsVolume, SmartDevice};
use serde_json::{json, Value};
use zbus::OwnedObjectPath;

use crate::actions::Progress;
use crate::system::{run_program, system_connection};

/// Module name used in the shared log.
const MODULE: &str = "root";
const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

/// The external programs of the disk actions, always by absolute path, plus what moves outside
/// a real machine (the `/dev` root and the stamp directory, in tests).
#[derive(Debug, Clone)]
pub struct DiskPrograms {
    pub smartctl: PathBuf,
    pub btrfs: PathBuf,
    pub ntfsfix: PathBuf,
    pub udevadm: PathBuf,
    pub findmnt: PathBuf,
    pub journalctl: PathBuf,
    /// Where the once-per-boot stamp lives (`/run/featheryone` on the machine).
    pub stamp_dir: PathBuf,
    /// The root that holds the disk devices (`/dev` on the machine).
    pub disk_root: PathBuf,
    /// The fstab that says which mount points are NTFS and where they come from (root's
    /// `/etc/fstab`).
    pub fstab: PathBuf,
    /// Deadline of each external program.
    pub deadlines: DiskDeadlines,
}

impl Default for DiskPrograms {
    fn default() -> Self {
        Self {
            smartctl: PathBuf::from("/usr/bin/smartctl"),
            btrfs: PathBuf::from("/usr/bin/btrfs"),
            ntfsfix: PathBuf::from("/usr/bin/ntfsfix"),
            udevadm: PathBuf::from("/usr/bin/udevadm"),
            findmnt: PathBuf::from("/usr/bin/findmnt"),
            journalctl: PathBuf::from("/usr/bin/journalctl"),
            stamp_dir: PathBuf::from("/run/featheryone"),
            disk_root: PathBuf::from("/dev"),
            fstab: PathBuf::from("/etc/fstab"),
            deadlines: DiskDeadlines::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiskDeadlines {
    pub smart: Duration,
    pub btrfs_stats: Duration,
    pub scrub: Duration,
    pub findmnt: Duration,
    pub ntfsfix: Duration,
    pub udevadm: Duration,
    pub vacuum: Duration,
}

impl Default for DiskDeadlines {
    fn default() -> Self {
        Self {
            smart: Duration::from_secs(60),
            btrfs_stats: Duration::from_secs(30),
            scrub: Duration::from_secs(30),
            findmnt: Duration::from_secs(30),
            ntfsfix: Duration::from_secs(120),
            udevadm: Duration::from_secs(60),
            vacuum: Duration::from_secs(120),
        }
    }
}

/// The raw result of a read-only program: the caller knows what the exit code means (the
/// smartctl exit code is ignored in favor of its stdout; btrfs `-c` raises the exit code when
/// any counter is non-zero).
async fn raw(program: &Path, args: &[&str], deadline: Duration) -> Result<Value, String> {
    let output = run_program(program, args, deadline).await?;
    Ok(json!({
        "exit": output.status.code().unwrap_or(-1),
        "stdout": String::from_utf8_lossy(&output.stdout),
        "stderr": String::from_utf8_lossy(&output.stderr),
    }))
}

/// `disk.smart`: runs smartctl and returns its JSON output untouched.
pub async fn smart(programs: &DiskPrograms, device: SmartDevice) -> Result<Value, String> {
    raw(
        &programs.smartctl,
        &["-j", "-i", "-H", "-A", device.device_path()],
        programs.deadlines.smart,
    )
    .await
}

/// `disk.btrfs-stats`: the btrfs error counters; with `-c`, the exit code is non-zero when any
/// counter is non-zero.
pub async fn btrfs_stats(programs: &DiskPrograms) -> Result<Value, String> {
    raw(
        &programs.btrfs,
        &["device", "stats", "-c", "/"],
        programs.deadlines.btrfs_stats,
    )
    .await
}

/// `disk.btrfs-scrub-status`: the result of the last scrub.
pub async fn btrfs_scrub_status(programs: &DiskPrograms) -> Result<Value, String> {
    raw(
        &programs.btrfs,
        &["scrub", "status", "/"],
        programs.deadlines.scrub,
    )
    .await
}

/// `journal.vacuum`: shrinks the journal by size; the only path in the core that touches its
/// files (never delete by glob).
pub async fn journal_vacuum(programs: &DiskPrograms, size_mib: u32) -> Result<Value, String> {
    raw(
        &programs.journalctl,
        &[&format!("--vacuum-size={size_mib}M")],
        programs.deadlines.vacuum,
    )
    .await
}

/// What the action returns: the step where the flow stopped, named as in the protocol.
fn outcome(name: &str) -> Value {
    json!({ "outcome": name })
}

/// The source and device of the volume according to the fstab. A mount point the fstab does not
/// declare as NTFS is refused, so the request never chooses the device.
fn source_of(programs: &DiskPrograms, volume: &NtfsVolume) -> Result<(String, PathBuf), String> {
    let fstab = fs::read_to_string(&programs.fstab)
        .map_err(|e| format!("could not read {}: {e}", programs.fstab.display()))?;
    let source = volume.fstab_source(&fstab).ok_or_else(|| {
        format!(
            "{} is not an NTFS volume in {}",
            volume.mount_point().display(),
            programs.fstab.display()
        )
    })?;
    let device = source_device(&source, &programs.disk_root)
        .ok_or_else(|| format!("fstab source with no known device: {source}"))?;
    Ok((source, device))
}

/// The volume's once-per-boot stamp, named after its mount unit.
fn stamp_of(programs: &DiskPrograms, volume: &NtfsVolume) -> PathBuf {
    programs
        .stamp_dir
        .join(format!("ntfs-fix-{}.done", volume.mount_unit()))
}

/// The `disk.ntfs-fix` plan for shadow mode: the whole flow on one line. A volume the fstab does
/// not declare as NTFS has no plan.
pub fn plan_ntfs_fix(programs: &DiskPrograms, volume: &NtfsVolume) -> Result<String, String> {
    let (_, device) = source_of(programs, volume)?;
    Ok(format!(
        "ntfsfix {} without -d; udevadm settle; reset-failed and start {}",
        device.display(),
        volume.mount_unit()
    ))
}

/// `disk.ntfs-fix`: a mounted volume is left alone; the once-per-boot stamp prevents a second
/// attempt; a missing disk means nothing to do. `ntfsfix` without `-d` flags the volume so the
/// Windows chkdsk does the real repair, and the mount comes back through the systemd D-Bus
/// API (`reset-failed` followed by `start`).
pub async fn ntfs_fix(
    programs: &DiskPrograms,
    volume: &NtfsVolume,
    progress: &Progress,
    system_bus: Option<&str>,
) -> Result<Value, String> {
    let (source, device) = source_of(programs, volume)?;
    // findmnt answers "mounted" with exit code 0; any other result means "not mounted".
    let mounted = run_program(
        &programs.findmnt,
        &["-rn", "-S", &source],
        programs.deadlines.findmnt,
    )
    .await
    .is_ok_and(|output| output.status.success());
    if mounted {
        progress.send("disk", "the volume is already mounted; nothing to do");
        return Ok(outcome("already_mounted"));
    }
    let stamp = stamp_of(programs, volume);
    if stamp.exists() {
        progress.send("disk", "already tried this boot; not repeating");
        return Ok(outcome("already_tried"));
    }
    if !is_block_device(&device) {
        progress.send("disk", "disk absent; nothing to do");
        return Ok(outcome("device_absent"));
    }
    // The stamp is written before acting: even on failure, it does not retry this boot.
    touch_stamp(&stamp);
    progress.send(
        "disk",
        &format!(
            "running ntfsfix on {} (without -d: the Windows chkdsk does the real repair)",
            device.display()
        ),
    );
    let output = run_program(
        &programs.ntfsfix,
        &[&device.to_string_lossy()],
        programs.deadlines.ntfsfix,
    )
    .await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("ntfsfix exited with {}", output.status)
        } else {
            format!("ntfsfix exited with {}: {stderr}", output.status)
        });
    }
    // The rest of the flow does not depend on udevadm settle succeeding.
    if let Err(error) =
        run_program(&programs.udevadm, &["settle"], programs.deadlines.udevadm).await
    {
        log(
            Priority::Warning,
            MODULE,
            "ntfs.udevadm-settle-failed",
            &format!("udevadm settle failed: {error}"),
        );
    }
    progress.send(
        "disk",
        &format!("remounting: reset-failed and start {}", volume.mount_unit()),
    );
    let conn = system_connection(system_bus).await?;
    let unit = volume.mount_unit();
    let unit = unit.as_str();
    if let Err(error) = conn
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "ResetFailedUnit",
            &(unit,),
        )
        .await
    {
        // Carry on even when reset-failed fails.
        log(
            Priority::Warning,
            MODULE,
            "ntfs.reset-failed-failed",
            &format!("reset-failed of {unit} failed: {error}"),
        );
    }
    conn.call_method(
        Some(SYSTEMD),
        MANAGER_PATH,
        Some(MANAGER),
        "StartUnit",
        &(unit, "replace"),
    )
    .await
    .map_err(|e| format!("start of {unit}: {e}"))?
    .body()
    .deserialize::<OwnedObjectPath>()
    .map_err(|e| format!("reply to the start of {unit}: {e}"))?;
    Ok(outcome("fixed"))
}

/// Whether the block device is present.
fn is_block_device(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|meta| meta.file_type().is_block_device())
}

/// Creates the stamp; if it cannot be written, the flow carries on regardless.
fn touch_stamp(stamp: &Path) {
    let written = fs::create_dir_all(stamp.parent().unwrap_or(Path::new(".")))
        .and_then(|()| fs::File::create(stamp));
    if let Err(error) = written {
        log(
            Priority::Warning,
            MODULE,
            "ntfs.stamp-failed",
            &format!("could not write the stamp {}: {error}", stamp.display()),
        );
    }
}
