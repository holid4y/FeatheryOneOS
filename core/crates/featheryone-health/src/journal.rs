//! The journal: the usage reported by `journalctl --disk-usage` against the journald cap
//! (`SystemMaxUse`), and the only repair, a size vacuum; journal files are never deleted behind
//! its back.

use crate::{Level, Outcome, Problem};

/// The usage number comes from journalctl's actual text ("take up 569M in the file system"),
/// in MiB; if it is not found, nothing (the finding stays undetermined, never a false alarm).
pub fn usage_mib(disk_usage: &str) -> Option<u64> {
    let start = disk_usage.find("take up ")?;
    let rest = &disk_usage[start + "take up ".len()..];
    let end = rest.find(' ')?;
    parse_size(&rest[..end])
}

/// The journald cap from the confs, in MiB; the last value wins, as in systemd's merge.
/// Without `SystemMaxUse` there is no cap to check.
pub fn cap_mib(confs: &[String]) -> Option<u64> {
    let mut cap = None;
    for conf in confs {
        for line in conf.lines() {
            let Some(value) = line.trim().strip_prefix("SystemMaxUse=") else {
                continue;
            };
            cap = parse_size(value.trim());
        }
    }
    cap
}

/// A journald size: a number with a `K`/`M`/`G` suffix, or plain bytes, always in MiB.
fn parse_size(value: &str) -> Option<u64> {
    let value = value.trim();
    let (number, unit) = value.split_at(value.len().saturating_sub(1));
    let number: u64 = number.parse().ok()?;
    match unit {
        "K" => Some(number.div_ceil(1024)),
        "M" => Some(number),
        "G" => Some(number * 1024),
        _ => {
            let bytes: u64 = value.parse().ok()?;
            Some(bytes.div_ceil(1024 * 1024))
        }
    }
}

/// The warning for a journal above the cap, with the command that shrinks it.
pub fn problem(used: u64, cap: u64) -> Problem {
    Problem {
        level: Level::Warning,
        text: format!("Journal above the cap: {used} MB of {cap} MB"),
        fix: format!("sudo journalctl --vacuum-size={cap}M"),
        kind: String::new(),
    }
}

/// The line for a repaired journal: the size vacuum was applied.
pub fn fixed_line(used: u64, cap: u64) -> String {
    format!("Journal went over the cap ({used} MB of {cap} MB); size vacuum applied")
}

/// The check: at or below the cap is silence (the healthy report does not change); above it,
/// the repair in active mode and the warning without it. `vacuum` is the repair result: `None`
/// when it did not run (shadow mode), `Some(true)` when the vacuum applied.
pub fn check(outcome: &mut Outcome, used: u64, cap: u64, vacuum: Option<bool>) {
    if used <= cap {
        return;
    }
    match vacuum {
        Some(true) => outcome.fixed(fixed_line(used, cap)),
        _ => outcome.problems.push(problem(used, cap)),
    }
}
