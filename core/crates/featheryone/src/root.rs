//! Types of the root actions: what the privileged service accepts, what it answers and how
//! each request travels on the protocol line.
//!
//! The CLI, the session daemon and the root service all speak these types, so the protocol
//! between the three never goes out of sync after an update.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::protocol::SCHEMA;

/// Name of the UEFI entry that boots Windows.
pub const WINDOWS_ENTRY: &str = "Windows Boot Manager";

/// The id of the first Windows Boot Manager entry in the `boot.status` JSON.
pub fn windows_entry(boot_status: &serde_json::Value) -> Option<&str> {
    entry_starting_with(boot_status, WINDOWS_ENTRY)
}

/// The first UEFI entry whose name starts with the prefix: the name is what comes after the
/// id and matches from the start.
pub fn entry_starting_with<'a>(
    boot_status: &'a serde_json::Value,
    prefix: &str,
) -> Option<&'a str> {
    boot_status
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?;
            let id = entry.get("id")?.as_str()?;
            name.starts_with(prefix).then_some(id)
        })
        .next()
}

/// Where systemd places the root service socket (`featheryd-root.socket`).
pub const ROOT_SOCKET: &str = "/run/featheryone/root.sock";

/// The root service socket: `$FEATHERYONE_ROOT_SOCKET` overrides the path, which is what the
/// tests and the installer smoke test use to point at a temporary socket.
pub fn root_socket() -> PathBuf {
    std::env::var_os("FEATHERYONE_ROOT_SOCKET")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(ROOT_SOCKET))
}

/// A root service action: a fixed name and typed arguments, never free text that becomes a
/// command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "args", deny_unknown_fields)]
pub enum RootAction {
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "root.jobs")]
    Jobs,
    #[serde(rename = "root.attach")]
    Attach { job: u64 },
    #[serde(rename = "boot.status")]
    BootStatus,
    #[serde(rename = "boot.next-windows")]
    BootNextWindows,
    #[serde(rename = "boot.clear-next")]
    BootClearNext,
    #[serde(rename = "boot.setup-windows")]
    BootSetupWindows,
    #[serde(rename = "firmware.accept")]
    FirmwareAccept,
    #[serde(rename = "service.restart")]
    ServiceRestart { service: RestartableService },
    #[serde(rename = "disk.smart")]
    DiskSmart { device: SmartDevice },
    #[serde(rename = "disk.btrfs-stats")]
    DiskBtrfsStats,
    #[serde(rename = "disk.btrfs-scrub-status")]
    DiskBtrfsScrubStatus,
    #[serde(rename = "disk.ntfs-fix")]
    DiskNtfsFix { volume: NtfsVolume },
    #[serde(rename = "journal.vacuum")]
    JournalVacuum { size_mib: u32 },
}

impl RootAction {
    /// Action name as it goes on the protocol line.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Jobs => "root.jobs",
            Self::Attach { .. } => "root.attach",
            Self::BootStatus => "boot.status",
            Self::BootNextWindows => "boot.next-windows",
            Self::BootClearNext => "boot.clear-next",
            Self::BootSetupWindows => "boot.setup-windows",
            Self::FirmwareAccept => "firmware.accept",
            Self::ServiceRestart { .. } => "service.restart",
            Self::DiskSmart { .. } => "disk.smart",
            Self::DiskBtrfsStats => "disk.btrfs-stats",
            Self::DiskBtrfsScrubStatus => "disk.btrfs-scrub-status",
            Self::DiskNtfsFix { .. } => "disk.ntfs-fix",
            Self::JournalVacuum { .. } => "journal.vacuum",
        }
    }

    /// Group that runs one action at a time; `ping`, `root.jobs` and `root.attach` contend with
    /// nobody.
    pub fn group(&self) -> Option<ActionGroup> {
        match self {
            Self::Ping | Self::Jobs | Self::Attach { .. } => None,
            Self::BootStatus
            | Self::BootNextWindows
            | Self::BootClearNext
            | Self::BootSetupWindows
            | Self::FirmwareAccept => Some(ActionGroup::Boot),
            Self::ServiceRestart { .. } => Some(ActionGroup::Services),
            Self::DiskSmart { .. }
            | Self::DiskBtrfsStats
            | Self::DiskBtrfsScrubStatus
            | Self::DiskNtfsFix { .. } => Some(ActionGroup::Disks),
            Self::JournalVacuum { .. } => Some(ActionGroup::Journal),
        }
    }

    /// Actions that change the system: in shadow mode they only answer the plan.
    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::BootNextWindows
                | Self::BootClearNext
                | Self::ServiceRestart { .. }
                | Self::DiskNtfsFix { .. }
                | Self::JournalVacuum { .. }
                | Self::BootSetupWindows
                | Self::FirmwareAccept
        )
    }
}

/// Service that `service.restart` accepts to restart: a closed list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RestartableService {
    Bluetooth,
    Rede,
    Tailscale,
}

impl FromStr for RestartableService {
    type Err = String;

    /// The name from the closed list (`bluetooth`, `rede`, `tailscale`), the same as in the
    /// protocol.
    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "bluetooth" => Ok(Self::Bluetooth),
            "rede" => Ok(Self::Rede),
            "tailscale" => Ok(Self::Tailscale),
            other => Err(format!(
                "unknown service: {other} (bluetooth|rede|tailscale)"
            )),
        }
    }
}

impl RestartableService {
    /// The unit restarted for this name.
    pub fn unit(&self) -> &'static str {
        match self {
            Self::Bluetooth => "bluetooth.service",
            Self::Rede => "NetworkManager.service",
            Self::Tailscale => "tailscaled.service",
        }
    }
}

/// Group of actions that run one at a time in the root service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionGroup {
    Boot,
    Services,
    Disks,
    Journal,
}

/// Disk that `disk.smart` reads, from a closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmartDevice {
    Nvme0,
    Sda,
}

impl SmartDevice {
    /// The name as it goes on the protocol line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nvme0 => "nvme0",
            Self::Sda => "sda",
        }
    }

    /// The device passed to smartctl.
    pub fn device_path(self) -> &'static str {
        match self {
            Self::Nvme0 => "/dev/nvme0n1",
            Self::Sda => "/dev/sda",
        }
    }
}

/// NTFS volume that `disk.ntfs-fix` repairs, identified by its mount point. The root service
/// only acts on a mount point that `/etc/fstab` (root's, not the home directory's) declares
/// as NTFS, and takes the source (UUID, label or device) from there; the request carries no
/// device at all.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "PathBuf", into = "PathBuf")]
pub struct NtfsVolume(PathBuf);

impl TryFrom<PathBuf> for NtfsVolume {
    type Error = String;

    /// Absolute paths only: an fstab mount point is never relative.
    fn try_from(path: PathBuf) -> Result<Self, String> {
        if path.is_absolute() {
            Ok(Self(path))
        } else {
            Err(format!(
                "the mount point must be absolute: {}",
                path.display()
            ))
        }
    }
}

impl From<NtfsVolume> for PathBuf {
    fn from(volume: NtfsVolume) -> Self {
        volume.0
    }
}

/// The fstab filesystem types that count as NTFS.
const NTFS_TYPES: [&str; 5] = ["ntfs", "ntfs-3g", "ntfs3", "lowntfs-3g", "fuseblk"];

impl NtfsVolume {
    pub fn new(mount_point: impl Into<PathBuf>) -> Self {
        Self(mount_point.into())
    }

    pub fn mount_point(&self) -> &Path {
        &self.0
    }

    /// The systemd mount unit, escaped like `systemd-escape --path`.
    pub fn mount_unit(&self) -> String {
        format!("{}.mount", escape_path(&self.0))
    }

    /// The name used in texts: the last path component, with hyphens turned into spaces.
    pub fn label(&self) -> String {
        self.0.file_name().map_or_else(
            || self.0.display().to_string(),
            |name| name.to_string_lossy().replace('-', " "),
        )
    }

    /// The volume source in fstab (`UUID=...`, `LABEL=...`, `PARTUUID=...` or `/dev/...`), only
    /// if the mount point is there with an NTFS type.
    pub fn fstab_source(&self, fstab: &str) -> Option<String> {
        fstab.lines().find_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let mut fields = line.split_whitespace();
            let (source, target, kind) = (fields.next()?, fields.next()?, fields.next()?);
            (Path::new(&unescape_fstab(target)) == self.0 && NTFS_TYPES.contains(&kind))
                .then(|| source.to_owned())
        })
    }
}

/// The device for an fstab source under the devices root (`/dev` on the machine). A value
/// with `..` or a slash in the middle does not become a path: the source never leaves
/// `disk/by-*`.
pub fn source_device(source: &str, dev_root: &Path) -> Option<PathBuf> {
    let by = |dir: &str, value: &str| {
        (!value.is_empty() && !value.contains('/') && value != "..")
            .then(|| dev_root.join("disk").join(dir).join(value))
    };
    if let Some(uuid) = source.strip_prefix("UUID=") {
        by("by-uuid", uuid)
    } else if let Some(label) = source.strip_prefix("LABEL=") {
        by("by-label", label)
    } else if let Some(partuuid) = source.strip_prefix("PARTUUID=") {
        by("by-partuuid", partuuid)
    } else {
        let rest = Path::new(source.strip_prefix("/dev/")?);
        rest.components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
            .then(|| dev_root.join(rest))
    }
}

/// The systemd path escape: without the leading and trailing slashes, `/` becomes `-` and
/// anything that is not alphanumeric, `:`, `_` or `.` (nor a leading `.`) becomes `\xNN`.
fn escape_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_matches('/');
    if trimmed.is_empty() {
        return "-".to_owned();
    }
    let mut out = String::with_capacity(trimmed.len());
    for (i, byte) in trimmed.bytes().enumerate() {
        match byte {
            b'/' => out.push('-'),
            b'.' if i == 0 => out.push_str("\\x2e"),
            b if b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'.') => {
                out.push(char::from(b));
            }
            b => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out
}

/// fstab writes spaces and the like in octal (`\040`).
fn unescape_fstab(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes
            .get(i + 1..i + 4)
            .filter(|digits| bytes[i] == b'\\' && digits.iter().all(|c| (b'0'..=b'7').contains(c)));
        match octal.and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok())
        {
            Some(value) => {
                out.push(value);
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A reply from the root service, always inside an `Envelope` with `schema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum RootReply {
    Pong {
        version: String,
        shadow: bool,
        jobs: usize,
    },
    Accepted {
        job: u64,
    },
    Progress {
        job: u64,
        phase: String,
        text: String,
    },
    Done {
        job: u64,
        result: serde_json::Value,
    },
    Failed {
        job: u64,
        error: String,
    },
    Refused {
        reason: Refusal,
    },
    Jobs {
        jobs: Vec<JobInfo>,
    },
}

/// Why a request was refused before anything ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Refusal {
    Unauthorized,
    Invalid { message: String },
    Busy { action: String, since: String },
    Shadow { plan: String },
}

/// A root service job, as it appears in `root.jobs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInfo {
    pub job: u64,
    pub action: String,
    pub since: String,
    pub running: bool,
}

/// Reads a request line for the root service, with the same messages as
/// `protocol::decode_request`. `Envelope` does not work here: `flatten` does not combine with
/// `deny_unknown_fields`, so `schema` is removed from the object before decoding the action.
pub fn decode_root_request(line: &str) -> Result<RootAction, String> {
    #[derive(Deserialize)]
    struct Head {
        schema: u32,
    }
    let head: Head = serde_json::from_str(line).map_err(|e| format!("invalid request: {e}"))?;
    if head.schema != SCHEMA {
        return Err(format!(
            "unsupported schema {} (this daemon speaks {SCHEMA})",
            head.schema
        ));
    }
    let mut value: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("invalid request: {e}"))?;
    let Some(object) = value.as_object_mut() else {
        return Err("invalid request: expected an object".into());
    };
    object.remove("schema");
    serde_json::from_value(value).map_err(|e| format!("invalid request: {e}"))
}

/// The request line for the root service: the action fields plus `schema`, exactly as
/// `decode_root_request` reads it.
pub fn encode_root_request(action: &RootAction) -> Result<String, String> {
    let mut value =
        serde_json::to_value(action).map_err(|e| format!("serialize the action: {e}"))?;
    let Some(object) = value.as_object_mut() else {
        return Err("the action did not become a request object".into());
    };
    object.insert("schema".into(), serde_json::json!(SCHEMA));
    serde_json::to_string(&value).map_err(|e| format!("serialize the request: {e}"))
}
