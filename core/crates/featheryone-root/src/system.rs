//! The real root actions: `efibootmgr` by absolute path with a clean environment, and service
//! restarts through the systemd D-Bus API, the same path `systemctl restart` takes.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use featheryone::root::{
    entry_starting_with, windows_entry, RestartableService, RootAction, WINDOWS_ENTRY,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath};

use crate::actions::{Actions, Progress};
use crate::disks::{self, DiskPrograms};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
/// The PATH child processes see: only what the system needs, nothing from the session.
const CHILD_PATH: &str = "/usr/sbin:/usr/bin";
/// Deadline of each external program.
pub(crate) const PROGRAM_DEADLINE: Duration = Duration::from_secs(30);
/// Restart deadline: the systemd job has to finish within it.
const RESTART_DEADLINE: Duration = Duration::from_secs(90);
/// `grub2-mkconfig` runs os-prober on every disk.
const GRUB_DEADLINE: Duration = Duration::from_secs(180);

/// The root actions for the real system.
#[derive(Debug, Clone)]
pub struct SystemActions {
    /// The `efibootmgr` to call, always by absolute path.
    pub efibootmgr: PathBuf,
    /// System D-Bus address; `None` means the real one (only tests override it).
    pub system_bus: Option<String>,
    /// The programs for the disk and journal actions.
    pub disks: DiskPrograms,
    /// The `/etc/default/grub` file.
    pub grub_config: PathBuf,
    /// The `/boot/grub2/grub.cfg` file.
    pub grub_cfg: PathBuf,
    /// The `grub2-mkconfig` program, always by absolute path.
    pub grub_mkconfig: PathBuf,
    /// The firmware state that the boot step writes and `firmware.accept` reads.
    pub firmware_state: PathBuf,
}

impl Default for SystemActions {
    fn default() -> Self {
        Self {
            efibootmgr: PathBuf::from("/usr/bin/efibootmgr"),
            system_bus: None,
            disks: DiskPrograms::default(),
            grub_config: PathBuf::from("/etc/default/grub"),
            grub_cfg: PathBuf::from("/boot/grub2/grub.cfg"),
            grub_mkconfig: PathBuf::from("/usr/bin/grub2-mkconfig"),
            firmware_state: PathBuf::from(featheryone::firmware::STATE_PATH),
        }
    }
}

/// Parses the `efibootmgr` output into the `boot.status` JSON. An entry name ends at the first
/// TAB: the rest of the line is the device path, which does not matter here.
pub fn parse_efibootmgr(text: &str) -> Value {
    let mut current = Value::Null;
    let mut next = Value::Null;
    let mut timeout = Value::Null;
    let mut order = Vec::new();
    let mut entries = Vec::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("BootCurrent: ") {
            current = json!(value.trim());
        } else if let Some(value) = line.strip_prefix("BootNext: ") {
            next = json!(value.trim());
        } else if let Some(value) = line.strip_prefix("Timeout: ") {
            if let Some(seconds) = value.trim().strip_suffix("seconds") {
                if let Ok(seconds) = seconds.trim().parse::<u32>() {
                    timeout = json!(seconds);
                }
            }
        } else if let Some(value) = line.strip_prefix("BootOrder: ") {
            order = value
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| json!(id))
                .collect();
        } else if let Some(entry) = parse_boot_entry(line) {
            entries.push(entry);
        }
    }
    json!({
        "current": current,
        "next": next,
        "timeout": timeout,
        "order": order,
        "entries": entries,
        // The raw `efibootmgr` text; `os-switch status` prints from it.
        "raw": text,
    })
}

/// Fedora at the front of the BootOrder: its entry, the Windows entry (if any), the new order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FedoraFirst {
    pub fedora: String,
    pub windows: Option<String>,
    /// The BootOrder with Fedora first and each entry counted once, as `efibootmgr
    /// --bootorder` takes it.
    pub order: String,
}

/// Works out the order with Fedora first from the raw `efibootmgr` output. This is the rule
/// shared by `boot.setup-windows` and the `firmware` boot step, written once: Fedora in front of
/// the existing order, without duplicates.
pub(crate) fn fedora_first(text: &str) -> Result<FedoraFirst, String> {
    let status = parse_efibootmgr(text);
    let Some(fedora) = entry_starting_with(&status, "Fedora") else {
        return Err("Fedora entry not found".to_owned());
    };
    let windows = entry_starting_with(&status, WINDOWS_ENTRY).map(str::to_owned);
    let order_line = boot_order_line(text).unwrap_or_default();
    let order = dedup_first(&format!("{fedora},{order_line}")).join(",");
    Ok(FedoraFirst {
        fedora: fedora.to_owned(),
        windows,
        order,
    })
}

/// Writes the BootOrder (`efibootmgr -q --bootorder`).
pub(crate) async fn write_boot_order(efibootmgr: &Path, order: &str) -> Result<(), String> {
    run_checked(efibootmgr, &["-q", "--bootorder", order], PROGRAM_DEADLINE)
        .await
        .map(drop)
}

/// The `BootOrder: ` line of the raw text.
fn boot_order_line(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("BootOrder: "))
}

/// Each piece once, in order of first appearance (an empty piece counts as a piece too, like an
/// empty line counts as a record to awk's `!s[$0]++`).
fn dedup_first(text: &str) -> Vec<&str> {
    let mut seen: HashSet<&str> = HashSet::new();
    text.split(',').filter(|part| seen.insert(*part)).collect()
}

/// A UEFI entry line: `Boot` + 4 hex digits + optional `*` (active) + space + name. The other
/// `efibootmgr` lines (BootCurrent, BootOrder...) never have 4 hex digits glued to `Boot`, so
/// they are not mistaken for entries.
fn parse_boot_entry(line: &str) -> Option<Value> {
    let rest = line.strip_prefix("Boot")?;
    let mut id = String::new();
    let mut chars = rest.chars();
    for _ in 0..4 {
        let digit = chars.next()?;
        if !digit.is_ascii_hexdigit() {
            return None;
        }
        id.push(digit);
    }
    let rest = chars.as_str();
    let (active, rest) = match rest.strip_prefix('*') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let rest = rest.strip_prefix(' ')?;
    let name = rest.split_once('\t').map_or(rest, |(name, _)| name);
    Some(json!({ "id": id, "name": name, "active": active }))
}

/// The connection to the system D-Bus; the address only changes in tests.
pub(crate) async fn system_connection(address: Option<&str>) -> Result<Connection, String> {
    match address {
        Some(address) => zbus::connection::Builder::address(address).build().await,
        None => Connection::system().await,
    }
    .map_err(|e| format!("no system D-Bus: {e}"))
}

impl SystemActions {
    /// `boot.status`: the UEFI as it is right now.
    async fn boot_status(&self) -> Result<Value, String> {
        let output = run_checked(&self.efibootmgr, &[], PROGRAM_DEADLINE).await?;
        Ok(parse_efibootmgr(&output))
    }

    /// `boot.next-windows`: sets Windows Boot Manager as the next boot, for one boot only.
    async fn boot_next_windows(&self, progress: &Progress) -> Result<Value, String> {
        progress.send(
            "boot",
            "looking for the Windows Boot Manager entry in the UEFI",
        );
        let output = run_checked(&self.efibootmgr, &[], PROGRAM_DEADLINE).await?;
        let info = parse_efibootmgr(&output);
        let Some(id) = windows_entry(&info) else {
            return Err(format!("no '{WINDOWS_ENTRY}' entry in the UEFI"));
        };
        progress.send("boot", &format!("writing BootNext to entry {id}"));
        run_checked(
            &self.efibootmgr,
            &["-q", "--bootnext", id],
            PROGRAM_DEADLINE,
        )
        .await?;
        Ok(json!({ "next": id }))
    }

    /// `boot.setup-windows`: Fedora first in the BootOrder (no duplicates), the GRUB os-prober
    /// when it is missing, and `grub2-mkconfig` with a fallback Windows entry. The result is what
    /// the CLI prints: the GRUB lines that pass the filter and the current order.
    async fn boot_setup_windows(&self, progress: &Progress) -> Result<Value, String> {
        progress.send("boot", "reading the current UEFI state");
        let text = run_checked(&self.efibootmgr, &[], PROGRAM_DEADLINE).await?;
        let FedoraFirst {
            fedora,
            windows,
            order,
        } = fedora_first(&text)?;
        progress.send("boot", "rewriting the BootOrder with Fedora first");
        write_boot_order(&self.efibootmgr, &order).await?;
        self.ensure_os_prober().await?;
        progress.send("boot", "generating grub.cfg with a fallback Windows entry");
        let grub = self.grub_lines().await;
        // The current order, read again.
        let after = run_checked(&self.efibootmgr, &[], PROGRAM_DEADLINE).await?;
        let current = boot_order_line(&after).unwrap_or_default().to_owned();
        Ok(json!({
            "fedora": fedora,
            "windows": windows,
            "order": current,
            "grub": grub,
        }))
    }

    /// `GRUB_DISABLE_OS_PROBER=false` in `/etc/default/grub`: appended at the end when missing
    /// (a missing file is created).
    async fn ensure_os_prober(&self) -> Result<(), String> {
        const PROBER: &str = "GRUB_DISABLE_OS_PROBER=false";
        let text = fs::read_to_string(&self.grub_config).unwrap_or_default();
        if text.lines().any(|line| line.starts_with(PROBER)) {
            return Ok(());
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.grub_config)
            .map_err(|e| format!("open {}: {e}", self.grub_config.display()))?;
        writeln!(file, "{PROBER}").map_err(|e| format!("write {}: {e}", self.grub_config.display()))
    }

    /// Runs `grub2-mkconfig -o` and keeps only the output lines matching `windows|done|concluído`
    /// (the last is the localized "done"); its failure is never an error here.
    async fn grub_lines(&self) -> String {
        let output = run_program(
            &self.grub_mkconfig,
            &["-o", &self.grub_cfg.display().to_string()],
            GRUB_DEADLINE,
        )
        .await;
        // stdout and stderr go through the same filter.
        let text = match output {
            Ok(output) => format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(_) => String::new(),
        };
        text.lines()
            .filter(|line| {
                let line = line.to_lowercase();
                line.contains("windows") || line.contains("done") || line.contains("concluído")
            })
            .map(|line| format!("{line}\n"))
            .collect()
    }

    /// `boot.clear-next`: deletes BootNext; having no BootNext to delete is not an error.
    async fn boot_clear_next(&self) -> Result<Value, String> {
        let _ = run_checked(
            &self.efibootmgr,
            &["-q", "--delete-bootnext"],
            PROGRAM_DEADLINE,
        )
        .await;
        Ok(json!({ "next": null }))
    }

    /// `service.restart`: asks systemd for the restart over D-Bus and waits for the job to
    /// finish, like `systemctl restart` does.
    async fn restart_service(&self, service: RestartableService) -> Result<Value, String> {
        let unit = service.unit();
        let conn = self.system_connection().await?;
        // Subscribe before sending the request so the end of the job cannot be missed.
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(MANAGER)
            .member("JobRemoved")
            .path(MANAGER_PATH)
            .build()
            .map_err(|e| format!("subscribe to the end of the job: {e}"))?;
        let mut removed = MessageStream::for_match_rule(rule, &conn, None)
            .await
            .map_err(|e| format!("subscribe to the end of the job: {e}"))?;
        featheryone::systemd::subscribe(&conn)
            .await
            .map_err(|e| format!("systemd subscription: {e}"))?;
        let reply = conn
            .call_method(
                Some(SYSTEMD),
                MANAGER_PATH,
                Some(MANAGER),
                "RestartUnit",
                &(unit, "replace"),
            )
            .await
            .map_err(|e| format!("request the restart of {unit}: {e}"))?;
        let job: OwnedObjectPath = reply
            .body()
            .deserialize()
            .map_err(|e| format!("reply to the restart of {unit}: {e}"))?;
        let deadline = tokio::time::Instant::now() + RESTART_DEADLINE;
        loop {
            let message = match tokio::time::timeout_at(deadline, removed.next()).await {
                Err(_) => {
                    return Err(format!(
                        "{unit}: the restart did not finish within {} s",
                        RESTART_DEADLINE.as_secs()
                    ))
                }
                Ok(None) => {
                    return Err(format!(
                        "systemd went away in the middle of the restart of {unit}"
                    ))
                }
                Ok(Some(Err(e))) => {
                    return Err(format!("wait for the end of the job of {unit}: {e}"))
                }
                Ok(Some(Ok(message))) => message,
            };
            let (_id, job_path, _unit, result): (u32, OwnedObjectPath, String, String) = message
                .body()
                .deserialize()
                .map_err(|e| format!("end of the job of {unit}: {e}"))?;
            if job_path == job {
                return match result.as_str() {
                    "done" => Ok(json!({ "unit": unit })),
                    result => Err(format!("{unit}: {result}")),
                };
            }
        }
    }

    /// The connection to the system D-Bus (the address only changes in tests).
    async fn system_connection(&self) -> Result<Connection, String> {
        system_connection(self.system_bus.as_deref()).await
    }
}

/// Runs an external program by absolute path: no shell, clean environment (only the fixed PATH
/// and `LANG=C` so the output is always the same), captured output, killed at the deadline.
pub(crate) async fn run_program(
    program: &Path,
    args: &[&str],
    deadline: Duration,
) -> Result<std::process::Output, String> {
    let child = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", CHILD_PATH)
        .env("LANG", "C")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("run {}: {e}", program.display()))?;
    match tokio::time::timeout(deadline, child.wait_with_output()).await {
        Err(_) => Err(format!(
            "{} did not finish within {:?}",
            program.display(),
            deadline
        )),
        Ok(Err(e)) => Err(format!("wait for {}: {e}", program.display())),
        Ok(Ok(output)) => Ok(output),
    }
}

/// Runs the program and returns its stdout; a non-zero exit becomes an error with the stderr.
pub(crate) async fn run_checked(
    program: &Path,
    args: &[&str],
    deadline: Duration,
) -> Result<String, String> {
    let output = run_program(program, args, deadline).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("{} exited with {}", program.display(), output.status)
        } else {
            format!(
                "{} exited with {}: {}",
                program.display(),
                output.status,
                stderr
            )
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Actions for SystemActions {
    fn plan(&self, action: &RootAction) -> String {
        match action {
            RootAction::BootNextWindows => {
                "efibootmgr -q --bootnext <Windows Boot Manager entry>".to_owned()
            }
            RootAction::BootClearNext => "efibootmgr -q --delete-bootnext".to_owned(),
            RootAction::BootSetupWindows => "efibootmgr -q --bootorder with Fedora first, \
             GRUB_DISABLE_OS_PROBER=false e grub2-mkconfig -o /boot/grub2/grub.cfg"
                .to_owned(),
            RootAction::FirmwareAccept => format!(
                "write what the last boot measured as the baseline to {}",
                self.firmware_state.display()
            ),
            RootAction::ServiceRestart { service } => {
                format!("systemctl restart {}", service.unit())
            }
            RootAction::DiskNtfsFix { volume } => {
                disks::plan_ntfs_fix(&self.disks, volume).unwrap_or_else(|error| error)
            }
            RootAction::JournalVacuum { size_mib } => {
                format!("journalctl --vacuum-size={size_mib}M")
            }
            other => other.name().to_owned(),
        }
    }

    async fn run(&self, action: RootAction, progress: Progress) -> Result<Value, String> {
        match action {
            RootAction::BootStatus => self.boot_status().await,
            RootAction::BootNextWindows => self.boot_next_windows(&progress).await,
            RootAction::BootClearNext => self.boot_clear_next().await,
            RootAction::BootSetupWindows => self.boot_setup_windows(&progress).await,
            RootAction::FirmwareAccept => crate::firmware::accept(&self.firmware_state),
            RootAction::ServiceRestart { service } => self.restart_service(service).await,
            RootAction::DiskSmart { device } => disks::smart(&self.disks, device).await,
            RootAction::DiskBtrfsStats => disks::btrfs_stats(&self.disks).await,
            RootAction::DiskBtrfsScrubStatus => disks::btrfs_scrub_status(&self.disks).await,
            RootAction::DiskNtfsFix { volume } => {
                disks::ntfs_fix(&self.disks, &volume, &progress, self.system_bus.as_deref()).await
            }
            RootAction::JournalVacuum { size_mib } => {
                disks::journal_vacuum(&self.disks, size_mib).await
            }
            other => Err(format!(
                "action {} is not executable: the service answers it directly",
                other.name()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_the_real_output_shape() {
        let info = parse_efibootmgr(
            "BootCurrent: 0004\n\
             BootNext: 0001\n\
             Timeout: 1 seconds\n\
             BootOrder: 0004,0001,0002,0000\n\
             Boot0000* Ubuntu\tVenHw(99e275e7)\n\
             Boot0001* Windows Boot Manager\tHD(1,GPT)\n",
        );
        assert_eq!(info["current"], "0004");
        assert_eq!(info["next"], "0001");
        assert_eq!(info["timeout"], 1);
        assert_eq!(info["order"], json!(["0004", "0001", "0002", "0000"]));
        assert_eq!(info["entries"][0]["name"], "Ubuntu");
        assert_eq!(info["entries"][0]["active"], true);
        assert_eq!(windows_entry(&info), Some("0001"));
    }

    #[test]
    fn absent_fields_stay_null() {
        let info = parse_efibootmgr("Boot0001  Windows Boot Manager\tHD(1,GPT)\n");
        assert!(info["current"].is_null());
        assert!(info["next"].is_null());
        assert!(info["timeout"].is_null());
        assert_eq!(info["order"], json!([]));
        assert_eq!(
            info["entries"][0]["active"], false,
            "without the * it is not active"
        );
    }

    #[test]
    fn the_name_ends_at_the_first_tab() {
        let info = parse_efibootmgr("Boot0002* SteamOS\tVenHw(x)\tmore\n");
        assert_eq!(info["entries"][0]["name"], "SteamOS");
    }

    #[test]
    fn entry_without_tab_takes_the_rest_of_the_line() {
        let info = parse_efibootmgr("Boot000a* Fedora\n");
        assert_eq!(info["entries"][0]["id"], "000a");
        assert_eq!(info["entries"][0]["name"], "Fedora");
    }

    #[test]
    fn lines_without_four_hex_digits_are_not_entries() {
        let info = parse_efibootmgr(
            "BootCurrent: 0004\nBootOrder: 0004,0001\nBootTimeout: 30 seconds\nBoot0000* Ubuntu\n",
        );
        assert_eq!(info["entries"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn finds_only_the_windows_entry() {
        let info = parse_efibootmgr("Boot0000* Ubuntu\nBoot0002* Windows Boot Manager Live\n");
        assert_eq!(windows_entry(&info), Some("0002"));
        let no_windows = parse_efibootmgr("Boot0000* Ubuntu\n");
        assert_eq!(windows_entry(&no_windows), None);
    }

    #[test]
    fn fedora_first_puts_the_entry_in_front_without_repeats() {
        let plan = fedora_first(
            "BootOrder: 0001,0004,0001,0002\n\
             Boot0001* Windows Boot Manager\tHD(1)\nBoot0004* Fedora\tHD(1)\n",
        )
        .unwrap();
        assert_eq!(
            plan,
            FedoraFirst {
                fedora: "0004".into(),
                windows: Some("0001".into()),
                order: "0004,0001,0002".into(),
            }
        );
    }

    #[test]
    fn fedora_first_needs_a_fedora_entry() {
        let error = fedora_first("BootOrder: 0001\nBoot0001* Windows Boot Manager\n").unwrap_err();
        assert_eq!(error, "Fedora entry not found");
    }
}
