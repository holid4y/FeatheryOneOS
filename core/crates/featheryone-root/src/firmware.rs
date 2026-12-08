//! The `firmware` boot step: compares what the BIOS handed over on this boot against what was
//! seen before and repairs what software can (the boot order). The rest (memory, Resizable BAR,
//! Secure Boot, board battery) is only detected: the state goes to `firmware.json` and the
//! session health check says what to do.
//!
//! Everything the step reads or writes is relative to the root it receives (`/` on the machine),
//! so the tests build a fake tree with stub `dmidecode` and `efibootmgr` programs.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use featheryone::firmware::{BootOrder, Current, FirmwareState};
use serde_json::{json, Value};

use crate::system::{
    fedora_first, parse_efibootmgr, run_checked, write_boot_order, PROGRAM_DEADLINE,
};

/// The state file, relative to the root.
const STATE: &str = "var/lib/featheryone/firmware.json";
/// `dmidecode`, relative to the root.
const DMIDECODE: &str = "usr/bin/dmidecode";
/// `efibootmgr`, relative to the root.
const EFIBOOTMGR: &str = "usr/bin/efibootmgr";
/// The PCI devices in sysfs, relative to the root.
const PCI_DEVICES: &str = "sys/bus/pci/devices";
/// The GUID of the UEFI global variables, fixed by the specification (not machine data), split
/// into fields: the file name in efivars joins them with hyphens.
const EFI_GLOBAL_GUID: [&str; 5] = ["8be4df61", "93ca", "11d2", "aa0d", "00e098032b8c"];

/// The Secure Boot EFI variable, relative to the root.
fn secure_boot_var() -> String {
    format!(
        "sys/firmware/efi/efivars/SecureBoot-{}",
        EFI_GLOBAL_GUID.join("-")
    )
}
/// The mode of the state file: the session health check (another user) needs to read it.
const STATE_MODE: u32 = 0o644;

/// The lowest configured speed among the installed memory modules, in MT/s, read from the
/// output of `dmidecode -t 17`. Empty slots and an `Unknown` speed do not count; older dmidecode
/// versions call the field "Configured Clock Speed".
pub fn min_memory_mts(dmidecode: &str) -> Option<u32> {
    dmidecode
        .split("\n\n")
        .filter(|block| block.contains("Memory Device"))
        .filter_map(device_speed)
        .min()
}

/// The configured speed of one module, if it is installed and the BIOS can tell.
fn device_speed(block: &str) -> Option<u32> {
    let mut populated = true;
    let mut speed = None;
    for line in block.lines() {
        let line = line.trim();
        if let Some(size) = line.strip_prefix("Size:") {
            populated = !size.trim().eq_ignore_ascii_case("No Module Installed");
        } else if let Some(value) = line
            .strip_prefix("Configured Memory Speed:")
            .or_else(|| line.strip_prefix("Configured Clock Speed:"))
        {
            let mut parts = value.split_whitespace();
            if let (Some(number), Some("MT/s")) = (parts.next(), parts.next()) {
                speed = number.parse().ok();
            }
        }
    }
    populated.then_some(speed).flatten()
}

/// The size of BAR0 from the first line of the PCI `resource` file (`start end flags`, in
/// hexadecimal): end - start + 1. An unused BAR (zeros) has no size.
pub fn bar0_size(resource: &str) -> Option<u64> {
    let first = resource.lines().next()?;
    let mut fields = first.split_whitespace();
    let hex = |field: &str| u64::from_str_radix(field.trim_start_matches("0x"), 16).ok();
    let start = hex(fields.next()?)?;
    let end = hex(fields.next()?)?;
    if end == 0 || end < start {
        return None;
    }
    Some(end - start + 1)
}

/// BAR0 of the boot GPU: the PCI device with `boot_vga` equal to 1. `None` without one, or
/// with an unreadable `resource`.
pub fn boot_gpu_bar0(devices: &Path) -> Option<u64> {
    let mut names: Vec<PathBuf> = fs::read_dir(devices)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    names.sort();
    names
        .into_iter()
        .find(|device| {
            fs::read_to_string(device.join("boot_vga")).is_ok_and(|text| text.trim() == "1")
        })
        .and_then(|device| fs::read_to_string(device.join("resource")).ok())
        .and_then(|resource| bar0_size(&resource))
}

/// The value of the `SecureBoot` variable: 4 attribute bytes and 1 value byte (1 is enabled).
/// Any other length or value is a reading that cannot be trusted.
pub fn parse_secure_boot(bytes: &[u8]) -> Option<bool> {
    match bytes {
        [_, _, _, _, 0] => Some(false),
        [_, _, _, _, 1] => Some(true),
        _ => None,
    }
}

/// The name of the first BootOrder entry, in the JSON from `parse_efibootmgr`; an id with no
/// entry becomes the number itself.
pub fn first_boot_label(status: &Value) -> Option<String> {
    let id = status.get("order")?.as_array()?.first()?.as_str()?;
    let name = status
        .get("entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|entry| entry.get("name"))
        .and_then(Value::as_str);
    Some(name.unwrap_or(id).to_owned())
}

/// Fedora needs to move back to the front: the first entry is not Fedora (or there is no order).
pub fn needs_fedora_first(first: Option<&str>) -> bool {
    !first.is_some_and(|label| label.starts_with("Fedora"))
}

/// The current time in seconds since the epoch; a clock before 1970 counts as 0.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Writes the state next to the final file and swaps it in with a rename: readers never see a
/// half-written file, and a power loss in the middle leaves the previous one intact.
pub fn write_state(path: &Path, state: &FirmwareState) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("no directory in path {}", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let temp = dir.join(format!(".firmware.json.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(state).map_err(|e| format!("serialize: {e}"))?;
    let written = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.write_all(b"\n")?;
            file.set_permissions(fs::Permissions::from_mode(STATE_MODE))?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&temp);
        return Err(format!("write {}: {e}", path.display()));
    }
    Ok(())
}

/// `firmware.accept`: what the last boot measured becomes the baseline and the deviations are
/// acknowledged. With no state yet, the next boot writes the first one.
pub fn accept(path: &Path) -> Result<Value, String> {
    let Some(mut state) = featheryone::firmware::read(path)? else {
        return Err(format!(
            "no {}: the next boot writes the first state",
            path.display()
        ));
    };
    let cleared = std::mem::take(&mut state.drift);
    state.accept();
    write_state(path, &state)?;
    Ok(json!({
        "baseline": state.baseline,
        "cleared": cleared,
    }))
}

/// What the step measured and did, before writing.
struct Gathered {
    current: Current,
    boot_order: BootOrder,
    /// What could not be read or done, for the log.
    notes: Vec<String>,
    /// The order repair the step would make (in shadow mode) or made.
    reorder: Option<String>,
    /// The error of the repair, if it failed.
    fix_error: Option<String>,
}

/// Measures memory, BAR, Secure Boot and boot order; repairs the order when not in shadow
/// mode. Each measurement is independent: one that fails becomes `None` plus a note and never
/// stops the others.
async fn gather(root: &Path, shadow: bool) -> Gathered {
    let mut notes = Vec::new();
    let mut current = Current::default();

    match run_checked(&root.join(DMIDECODE), &["-t", "17"], PROGRAM_DEADLINE).await {
        Ok(text) => {
            current.memory_mts = min_memory_mts(&text);
            if current.memory_mts.is_none() {
                notes.push("dmidecode reported no configured speed".to_owned());
            }
        }
        Err(e) => notes.push(format!("memory: {e}")),
    }

    current.rebar_bytes = boot_gpu_bar0(&root.join(PCI_DEVICES));
    if current.rebar_bytes.is_none() {
        notes.push("no boot GPU BAR0 in sysfs".to_owned());
    }

    match fs::read(root.join(secure_boot_var())) {
        Ok(bytes) => {
            current.secure_boot = parse_secure_boot(&bytes);
            if current.secure_boot.is_none() {
                notes.push("SecureBoot variable in an unexpected format".to_owned());
            }
        }
        Err(e) => notes.push(format!("Secure Boot: {e}")),
    }

    let mut boot_order = BootOrder::Fine;
    let mut reorder = None;
    let mut fix_error = None;
    let efibootmgr = root.join(EFIBOOTMGR);
    match run_checked(&efibootmgr, &[], PROGRAM_DEADLINE).await {
        Err(e) => notes.push(format!("boot order: {e}")),
        Ok(text) => {
            let status = parse_efibootmgr(&text);
            current.boot_first = first_boot_label(&status);
            // With no entries at all the text is not from a real efibootmgr.
            let has_entries = status["entries"].as_array().is_some_and(|e| !e.is_empty());
            if has_entries && needs_fedora_first(current.boot_first.as_deref()) {
                // With no Fedora entry there is nothing to put in front.
                match fedora_first(&text) {
                    Err(e) => notes.push(format!("boot order: {e}")),
                    Ok(plan) if shadow => reorder = Some(plan.order),
                    Ok(plan) => match write_boot_order(&efibootmgr, &plan.order).await {
                        Ok(()) => {
                            boot_order = BootOrder::Fixed;
                            reorder = Some(plan.order);
                        }
                        Err(e) => {
                            boot_order = BootOrder::FixFailed;
                            fix_error = Some(e);
                        }
                    },
                }
            }
        }
    }
    Gathered {
        current,
        boot_order,
        notes,
        reorder,
        fix_error,
    }
}

/// The summary line for the log.
fn summary(state: &FirmwareState, gathered: &Gathered) -> String {
    let show = |value: Option<String>| value.unwrap_or_else(|| "?".to_owned());
    let current = &state.current;
    let mut parts = vec![
        format!(
            "memory {} MT/s",
            show(current.memory_mts.map(|v| v.to_string()))
        ),
        format!(
            "BAR0 {} MiB",
            show(current.rebar_bytes.map(|v| (v >> 20).to_string()))
        ),
        format!(
            "Secure Boot {}",
            match current.secure_boot {
                Some(true) => "enabled",
                Some(false) => "disabled",
                None => "?",
            }
        ),
        format!("first entry {}", show(current.boot_first.clone())),
    ];
    parts.push(if state.drift.is_empty() {
        "no deviation".to_owned()
    } else {
        format!("deviation: {}", state.drift.join(", "))
    });
    if !gathered.notes.is_empty() {
        parts.push(format!("not read: {}", gathered.notes.join("; ")));
    }
    parts.join("; ")
}

/// The `firmware` boot step. In shadow mode it only measures and says what it would do; nothing
/// is written or repaired. It errors only when the state could not be written or the boot order
/// could not be repaired: the boot goes on regardless.
///
/// It runs on its own single-thread runtime (the boot step is synchronous), so it cannot be
/// called from inside another tokio runtime.
pub fn step(root: &Path, shadow: bool) -> Result<String, String> {
    let state_path = root.join(STATE);
    let mut notes = Vec::new();
    let previous = featheryone::firmware::read(&state_path).unwrap_or_else(|e| {
        notes.push(format!("previous state discarded: {e}"));
        None
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("runtime of the firmware step: {e}"))?;
    let mut gathered = runtime.block_on(gather(root, shadow));
    gathered.notes.extend(notes);
    let state = FirmwareState::observe(
        previous.as_ref(),
        gathered.current.clone(),
        gathered.boot_order,
        now_secs(),
    );
    let text = summary(&state, &gathered);
    if shadow {
        let plan = gathered
            .reorder
            .map(|order| format!("; would set the BootOrder to {order}"))
            .unwrap_or_default();
        return Ok(format!("shadow, nothing written: {text}{plan}"));
    }
    write_state(&state_path, &state)?;
    match gathered.fix_error {
        Some(e) => Err(format!("{text}; the boot order was not repaired: {e}")),
        None => Ok(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An excerpt of a real `dmidecode -t 17` (dmidecode 3.6): two modules at 3600 and two
    /// empty slots, with the header the program prints.
    const DMIDECODE_XMP: &str = "# dmidecode 3.6\n\
Getting SMBIOS data from sysfs.\n\
SMBIOS 3.3.0 present.\n\
\n\
Handle 0x0019, DMI type 17, 92 bytes\n\
Memory Device\n\
\tArray Handle: 0x0017\n\
\tError Information Handle: 0x0018\n\
\tTotal Width: 64 bits\n\
\tData Width: 64 bits\n\
\tSize: 8 GB\n\
\tForm Factor: DIMM\n\
\tSet: None\n\
\tLocator: DIMM 0\n\
\tBank Locator: P0 CHANNEL A\n\
\tType: DDR4\n\
\tType Detail: Synchronous Unbuffered (Unregistered)\n\
\tSpeed: 3600 MT/s\n\
\tManufacturer: Test Manufacturer\n\
\tSerial Number: 00000000\n\
\tAsset Tag: Not Specified\n\
\tPart Number: PN-TEST-3600\n\
\tRank: 1\n\
\tConfigured Memory Speed: 3600 MT/s\n\
\tMinimum Voltage: 1.2 V\n\
\tMaximum Voltage: 1.35 V\n\
\tConfigured Voltage: 1.35 V\n\
\n\
Handle 0x001B, DMI type 17, 92 bytes\n\
Memory Device\n\
\tArray Handle: 0x0017\n\
\tSize: No Module Installed\n\
\tForm Factor: Unknown\n\
\tLocator: DIMM 1\n\
\tBank Locator: P0 CHANNEL A\n\
\tType: Unknown\n\
\tSpeed: Unknown\n\
\tConfigured Memory Speed: Unknown\n\
\n\
Handle 0x001D, DMI type 17, 92 bytes\n\
Memory Device\n\
\tArray Handle: 0x0017\n\
\tSize: 8 GB\n\
\tForm Factor: DIMM\n\
\tLocator: DIMM 0\n\
\tBank Locator: P0 CHANNEL B\n\
\tType: DDR4\n\
\tSpeed: 3600 MT/s\n\
\tManufacturer: Test Manufacturer\n\
\tConfigured Memory Speed: 3600 MT/s\n\
\n\
Handle 0x001F, DMI type 17, 92 bytes\n\
Memory Device\n\
\tSize: No Module Installed\n\
\tLocator: DIMM 1\n\
\tSpeed: Unknown\n\
\tConfigured Memory Speed: Unknown\n\
\n";

    #[test]
    fn memory_reads_the_configured_speed_of_populated_modules() {
        assert_eq!(min_memory_mts(DMIDECODE_XMP), Some(3600));
    }

    #[test]
    fn memory_takes_the_minimum_across_modules() {
        let mixed = DMIDECODE_XMP.replacen(
            "Configured Memory Speed: 3600 MT/s",
            "Configured Memory Speed: 2133 MT/s",
            1,
        );
        assert_eq!(min_memory_mts(&mixed), Some(2133));
    }

    #[test]
    fn the_rated_speed_is_not_the_configured_one() {
        // After a BIOS reset: the module advertises 3600 (XMP) but runs at 2133.
        let reset = DMIDECODE_XMP.replace(
            "Configured Memory Speed: 3600 MT/s",
            "Configured Memory Speed: 2133 MT/s",
        );
        assert_eq!(min_memory_mts(&reset), Some(2133));
    }

    #[test]
    fn unknown_speed_of_a_populated_module_is_ignored() {
        let text = "Memory Device\n\tSize: 8 GB\n\tConfigured Memory Speed: Unknown\n\n\
                    Memory Device\n\tSize: 8 GB\n\tConfigured Memory Speed: 3200 MT/s\n";
        assert_eq!(min_memory_mts(text), Some(3200));
    }

    #[test]
    fn an_empty_slot_with_a_speed_does_not_count() {
        let text =
            "Memory Device\n\tSize: No Module Installed\n\tConfigured Memory Speed: 800 MT/s\n\n\
                    Memory Device\n\tSize: 16 GB\n\tConfigured Memory Speed: 3600 MT/s\n";
        assert_eq!(min_memory_mts(text), Some(3600));
    }

    #[test]
    fn older_dmidecode_calls_it_configured_clock_speed() {
        let text = "Memory Device\n\tSize: 8192 MB\n\tSpeed: 2400 MT/s\n\tConfigured Clock Speed: 2133 MT/s\n";
        assert_eq!(min_memory_mts(text), Some(2133));
    }

    #[test]
    fn no_module_or_no_output_is_unknown() {
        assert_eq!(min_memory_mts(""), None);
        assert_eq!(
            min_memory_mts("Memory Device\n\tSize: No Module Installed\n"),
            None
        );
        assert_eq!(
            min_memory_mts("Memory Device\n\tSize: 8 GB\n\tConfigured Memory Speed: Unknown\n"),
            None
        );
        // A unit other than MT/s does not become a bare number.
        assert_eq!(
            min_memory_mts("Memory Device\n\tSize: 8 GB\n\tConfigured Memory Speed: 1800 MHz\n"),
            None
        );
    }

    #[test]
    fn bar0_size_is_end_minus_start_plus_one() {
        // The 8 GiB BAR of a GPU with Resizable BAR enabled.
        assert_eq!(
            bar0_size("0x0000007c00000000 0x0000007dffffffff 0x000000000014220c\n"),
            Some(8 << 30)
        );
        // And the 256 MiB one with it disabled.
        assert_eq!(
            bar0_size("0x00000000d0000000 0x00000000dfffffff 0x000000000014220c\n"),
            Some(256 << 20)
        );
    }

    #[test]
    fn bar0_size_only_looks_at_the_first_line() {
        let text = "0x00000000d0000000 0x00000000dfffffff 0x0\n0x0 0xffffffffff 0x0\n";
        assert_eq!(bar0_size(text), Some(256 << 20));
    }

    #[test]
    fn bar0_size_rejects_what_is_not_a_bar() {
        assert_eq!(bar0_size(""), None);
        assert_eq!(
            bar0_size("0x0000000000000000 0x0000000000000000 0x0\n"),
            None
        );
        assert_eq!(bar0_size("0x2000 0x1000 0x0\n"), None);
        assert_eq!(bar0_size("junk\n"), None);
        assert_eq!(bar0_size("0x1000\n"), None);
    }

    #[test]
    fn secure_boot_reads_the_fifth_byte() {
        assert_eq!(parse_secure_boot(&[6, 0, 0, 0, 1]), Some(true));
        assert_eq!(parse_secure_boot(&[6, 0, 0, 0, 0]), Some(false));
        assert_eq!(parse_secure_boot(&[6, 0, 0, 0, 2]), None);
        assert_eq!(parse_secure_boot(&[6, 0, 0, 0]), None);
        assert_eq!(parse_secure_boot(&[6, 0, 0, 0, 1, 0]), None);
        assert_eq!(parse_secure_boot(&[]), None);
    }

    #[test]
    fn the_first_boot_label_is_the_name_of_the_first_order_entry() {
        let windows_first = parse_efibootmgr(
            "BootCurrent: 0004\nBootOrder: 0001,0004\n\
             Boot0001* Windows Boot Manager\tHD(1)\nBoot0004* Fedora\tHD(1)\n",
        );
        assert_eq!(
            first_boot_label(&windows_first).as_deref(),
            Some("Windows Boot Manager")
        );
        let orphan = parse_efibootmgr("BootOrder: 0009\nBoot0004* Fedora\n");
        assert_eq!(first_boot_label(&orphan).as_deref(), Some("0009"));
        assert_eq!(
            first_boot_label(&parse_efibootmgr("Boot0004* Fedora\n")),
            None
        );
    }

    #[test]
    fn only_a_fedora_entry_in_front_needs_no_fix() {
        assert!(!needs_fedora_first(Some("Fedora")));
        assert!(!needs_fedora_first(Some("Fedora (Second)")));
        assert!(needs_fedora_first(Some("Windows Boot Manager")));
        assert!(needs_fedora_first(Some("UEFI: Samsung SSD")));
        assert!(needs_fedora_first(None));
    }

    #[test]
    fn the_state_is_written_atomically_with_the_readable_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("var/lib/featheryone/firmware.json");
        let state = FirmwareState::observe(None, Current::default(), BootOrder::Fine, 42);
        write_state(&path, &state).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(featheryone::firmware::read(&path), Ok(Some(state)));
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            leftovers,
            ["firmware.json"],
            "no temporary file is left behind"
        );
    }

    #[test]
    fn accept_without_a_state_says_the_next_boot_writes_it() {
        let dir = tempfile::tempdir().unwrap();
        let error = accept(&dir.path().join("firmware.json")).unwrap_err();
        assert!(error.contains("next boot"), "{error}");
    }
}
