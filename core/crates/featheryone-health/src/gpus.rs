//! The GPU: the boot card on the PCI bus and the hang lines in the kernel log, matched without a
//! regex engine (it is four texts and one `ring <thing> timeout` pattern).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Level, Outcome, Problem};

/// The texts that count as a GPU hang.
const HANGS: [&str; 4] = [
    "device lost from bus",
    "GPU reset begin",
    "GPU Recovery Failed",
    "IB test failed",
];

/// How many kernel log lines are GPU hangs: one of the four texts above, or
/// `ring <word> timeout` (a single word with no whitespace in it).
pub fn hangs_in(kernel: &str) -> usize {
    kernel
        .lines()
        .filter(|line| HANGS.iter().any(|hang| line.contains(hang)) || ring_timeout(line))
        .count()
}

/// The pattern `ring \S+ timeout`: "ring", a space, a word without whitespace, a space, "timeout".
fn ring_timeout(line: &str) -> bool {
    line.match_indices("ring ").any(|(at, _)| {
        let rest = &line[at + "ring ".len()..];
        match rest.find(char::is_whitespace) {
            // The word between the spaces is the `\S+`: at least one non-whitespace character.
            Some(gap) if gap > 0 => rest[gap + 1..].starts_with("timeout"),
            _ => false,
        }
    })
}

/// The end of the missing-GPU text, after the name.
pub const MISSING_SUFFIX: &str = " is missing from the PCI bus";

/// The GPU is gone from the bus: a critical.
pub fn missing_problem(gpu: &Gpu) -> Problem {
    Problem {
        level: Level::Critical,
        text: format!("The {}{MISSING_SUFFIX}", gpu.name),
        fix: "Unplug the PC from the wall for 1 min and turn it on again.".into(),
        kind: String::new(),
    }
}

/// The missing text for any card: "The <name>" followed by the fixed ending.
pub fn is_missing_text(text: &str) -> bool {
    text.starts_with("The ") && text.ends_with(MISSING_SUFFIX)
}

/// The start of the hang text; the shadow comparison recognizes the legacy script's problem by it.
pub const HANGS_PREFIX: &str = "The GPU hung/reset this boot (";

/// The GPU hung this boot, with the line count in the text.
pub fn hangs_problem(count: usize) -> Problem {
    Problem {
        level: Level::Warning,
        text: format!("{HANGS_PREFIX}{count} log lines)"),
        fix: "Normal if a game crashed. If it repeats in the same game, switch Vulkan\u{2194}OpenGL/DX in it.\n      journalctl -k -b | grep -i amdgpu"
            .into(),
        kind: String::new(),
    }
}

/// The end of the GPU ok line, after the name.
pub const OK_SUFFIX: &str = " present, no hangs this boot";

/// The GPU ok line.
pub fn ok_line(gpu: &Gpu) -> String {
    format!("{}{OK_SUFFIX}", gpu.name)
}

/// The GPU the check looks for: the vendor and device as `lspci -n` prints them, and the name
/// used in the texts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gpu {
    pub vendor: String,
    pub id: String,
    pub name: String,
}

impl Gpu {
    /// The boot card (`boot_vga` in sysfs), named from the first `pci.ids` that exists.
    pub fn detect(pci_devices: &Path, pci_ids: &[PathBuf]) -> Option<Self> {
        let read = |dir: &Path, file: &str| {
            std::fs::read_to_string(dir.join(file))
                .ok()
                .map(|value| value.trim().trim_start_matches("0x").to_owned())
        };
        let device = std::fs::read_dir(pci_devices)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|dir| read(dir, "boot_vga").as_deref() == Some("1"))?;
        let vendor = read(&device, "vendor")?;
        let id = read(&device, "device")?;
        let name = pci_ids
            .iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .and_then(|ids| name_in_pci_ids(&ids, &vendor, &id))
            .unwrap_or_else(|| format!("GPU {vendor}:{id}"));
        Some(Self { vendor, id, name })
    }
}

/// The device name in `pci.ids`: the marketing name in brackets, without the variants after
/// ` / ` (`Navi 99 [Model Card 100 / 200M]` becomes `Model Card 100`).
pub fn name_in_pci_ids(ids: &str, vendor: &str, device: &str) -> Option<String> {
    let mut lines = ids
        .lines()
        .skip_while(|line| !line.starts_with(&format!("{vendor}  ")));
    lines.next()?;
    let full = lines
        .take_while(|line| line.starts_with('\t') || line.starts_with('#'))
        .find_map(|line| line.strip_prefix(&format!("\t{device}  ")))?;
    let name = full
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map_or(full, |(inside, _)| inside);
    Some(name.split(" / ").next().unwrap_or(name).trim().to_owned())
}

/// The check: a missing id is the critical; hangs are the warning; both together give both.
pub fn check(outcome: &mut Outcome, gpu: &Gpu, lspci: &str, kernel: &str) {
    let present = lspci.contains(&gpu.id);
    if !present {
        outcome.problems.push(missing_problem(gpu));
    }
    let hangs = hangs_in(kernel);
    if hangs > 0 {
        outcome.problems.push(hangs_problem(hangs));
    }
    if present && hangs == 0 {
        outcome.ok(ok_line(gpu));
    }
}
