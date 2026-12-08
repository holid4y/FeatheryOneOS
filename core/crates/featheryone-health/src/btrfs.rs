//! The btrfs error counters and the result of the last scrub. A failing command is reported
//! as "disks not verified"; only non-zero counters are the disk-error critical.

use crate::{Level, Problem};

/// The ok line for clean stats.
pub const OK_LINE: &str = "no btrfs errors";

/// What `btrfs device stats -c /` said.
#[derive(Debug, PartialEq)]
pub enum StatsVerdict {
    /// All counters are zero.
    Clean,
    /// A non-zero counter: the critical.
    Counters(Problem),
    /// The command failed without any counter: a warning that the disks were not verified.
    Failed(Problem),
}

/// The counters in the output, as name and value.
pub fn counters(stdout: &str) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    for line in stdout.lines() {
        // `[/dev/nvme0n1].write_io_errs    0`: the name after the bracket and the number at the end.
        let Some((name, value)) = line.rsplit_once(char::is_whitespace) else {
            continue;
        };
        let Some(value) = value.trim().parse::<u64>().ok() else {
            continue;
        };
        let Some(name) = name.split(']').next_back().map(str::trim) else {
            continue;
        };
        if name.is_empty() || !line.contains(']') {
            continue;
        }
        found.push((name.to_owned(), value));
    }
    found
}

/// The verdict on the output of `btrfs device stats -c /`.
pub fn stats_verdict(exit: i32, stdout: &str) -> StatsVerdict {
    if counters(stdout).iter().any(|(_, value)| *value != 0) {
        return StatsVerdict::Counters(Problem {
            level: Level::Critical,
            text: "Read/write errors on the NVMe (btrfs device stats)".to_owned(),
            fix: "sudo btrfs device stats /   and   sudo btrfs scrub start -B /\n      Back up what matters NOW."
                .to_owned(),
            kind: String::new(),
        });
    }
    if exit != 0 {
        return StatsVerdict::Failed(Problem {
            level: Level::Warning,
            text: "btrfs device stats did not run: disks not verified".to_owned(),
            fix: "feathery root ping   (check the root service)".to_owned(),
            kind: String::new(),
        });
    }
    StatsVerdict::Clean
}

/// The problem for a scrub that found errors; output without "Error summary" is not an error.
pub fn scrub_problem(stdout: &str) -> Option<Problem> {
    if !stdout.contains("Error summary") || stdout.contains("no errors found") {
        return None;
    }
    Some(Problem {
        level: Level::Critical,
        text: "The last btrfs scrub found corrupted files".to_owned(),
        fix: "sudo btrfs scrub status /   and   journalctl -k | grep -i \"csum failed\"".to_owned(),
        kind: String::new(),
    })
}
