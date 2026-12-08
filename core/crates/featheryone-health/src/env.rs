//! The sources a round uses, injectable: the test bench and the tests plug in fake programs,
//! private buses and fake sockets; the daemon wires up the real ones. Every check is a
//! function over these sources, the same code on the bench, in shadow mode and in active mode.

use std::path::PathBuf;
use std::time::Duration;

use featheryone::manifest::DualBoot;
use featheryone::root::NtfsVolume;

use crate::mounts::Shown;
use crate::root_client::Root;
use crate::waywallen;

/// The deadline for each external program called directly: 30 s.
pub const PROGRAM_DEADLINE: Duration = Duration::from_secs(30);

/// The sources of a health round.
#[derive(Debug, Clone)]
pub struct Env {
    /// The home directory, for the `waywallen-start` path in the relaunch dispatcher.
    pub home: PathBuf,
    /// The session bus, for the user units and `wallpaper-sync`.
    pub user_bus: Option<zbus::Connection>,
    /// The system bus, for failed system units and the state of the mounts.
    pub system_bus: Option<zbus::Connection>,
    /// The root service (SMART, btrfs, NTFS repair, journal vacuum).
    pub root: Root,
    /// The programs called directly, by absolute path.
    pub journalctl: PathBuf,
    pub lspci: PathBuf,
    pub pgrep: PathBuf,
    /// The Hyprland request socket; without it the Waywallen check does not run.
    pub hyprland: Option<PathBuf>,
    /// Caelestia's `scheme.json`.
    pub scheme: PathBuf,
    /// The journald confs that carry the cap (`SystemMaxUse`).
    pub journald_conf: Vec<PathBuf>,
    /// The firmware state that the root boot step writes (`firmware.json`).
    pub firmware: PathBuf,
    /// The user units that may be restarted (`[health] safe_restart`).
    pub safe_restart: Vec<String>,
    /// The mounts that count for disk space: path, label and minimum free percentage (the
    /// system root at 10% and the HDD, when the manifest names it, at 5%).
    pub disks: Vec<(PathBuf, String, f64)>,
    /// The device root (`/dev`), to tell which disks exist.
    pub disk_root: PathBuf,
    /// The fstab that declares the NTFS volumes (`/etc/fstab`): only a mount point it lists as
    /// NTFS goes through the mount check.
    pub fstab: PathBuf,
    /// The HDD shared with Windows and its drive letter there (`[dual_boot] hdd` and
    /// `hdd_letter`); without it there is no HDD check.
    pub hdd: Option<(NtfsVolume, String)>,
    /// The Windows C: drive (`[dual_boot] windows_mount`).
    pub windows: NtfsVolume,
    /// The PCI devices in sysfs, where the boot card reports `boot_vga`.
    pub pci_devices: PathBuf,
    /// The `pci.ids` files that hold the card name; the first one that exists wins.
    pub pci_ids: Vec<PathBuf>,
    /// Active mode: the repairs run. In shadow mode only the reads do.
    pub fixes: bool,
    /// How long to wait for Waywallen to come back before running `pgrep` again.
    pub waywallen_wait: Duration,
    /// The deadline for each external program called directly.
    pub program_deadline: Duration,
}

impl Env {
    /// The sources on this machine: the usual paths; the buses and the root service are set
    /// afterwards through the fields.
    pub fn today(home: PathBuf, fixes: bool) -> Self {
        Self {
            scheme: home.join(".local/state/caelestia/scheme.json"),
            home,
            user_bus: None,
            system_bus: None,
            root: Root::new(featheryone::root::root_socket()),
            hyprland: None,
            journalctl: PathBuf::from("/usr/bin/journalctl"),
            lspci: PathBuf::from("/usr/bin/lspci"),
            pgrep: PathBuf::from("/usr/bin/pgrep"),
            disks: vec![(PathBuf::from("/"), "System (/)".to_owned(), 10.0)],
            disk_root: PathBuf::from("/dev"),
            fstab: PathBuf::from("/etc/fstab"),
            hdd: None,
            windows: NtfsVolume::new(DualBoot::default().windows_mount),
            pci_devices: PathBuf::from("/sys/bus/pci/devices"),
            pci_ids: vec![
                PathBuf::from("/usr/share/hwdata/pci.ids"),
                PathBuf::from("/usr/share/misc/pci.ids"),
            ],
            waywallen_wait: waywallen::RELAUNCH_WAIT,
            program_deadline: PROGRAM_DEADLINE,
            journald_conf: Vec::new(),
            safe_restart: Vec::new(),
            firmware: PathBuf::from(featheryone::firmware::STATE_PATH),
            fixes,
        }
    }

    /// The Waywallen relaunch request, through the Hyprland dispatcher.
    pub fn relaunch_request(&self) -> String {
        waywallen::relaunch_request(&self.home)
    }

    /// Wires in the HDD and the C: drive from the manifest (`[dual_boot]`): the HDD joins the
    /// disk-space list under the name of its mount point.
    pub fn with_dual_boot(mut self, section: &DualBoot) -> Self {
        if let Some(path) = section.shared_disk() {
            let hdd = NtfsVolume::new(path);
            self.disks.push((path.to_owned(), hdd.label(), 5.0));
            self.hdd = Some((hdd, section.hdd_letter.clone()));
        }
        self.windows = NtfsVolume::new(&section.windows_mount);
        self
    }

    /// The volume as the fstab declares it now; `None` when it is not NTFS there.
    pub fn shown(&self, volume: &NtfsVolume, letter: &str) -> Option<Shown> {
        let fstab = std::fs::read_to_string(&self.fstab).ok()?;
        Shown::from_fstab(volume.clone(), &fstab, &self.disk_root, letter)
    }

    /// The HDD unit, which check_hdd handles and check_units skips; `None` without a configured HDD.
    pub fn hdd_unit(&self) -> Option<String> {
        self.hdd.as_ref().map(|(volume, _)| volume.mount_unit())
    }
}
