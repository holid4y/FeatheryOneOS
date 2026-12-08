//! Hardware errors (machine check) in the kernel log of the current boot: the kernel only
//! records them on the boot after the freeze, so the current log is the one that counts.

use crate::{Level, Outcome, Problem};

/// The text that identifies a hardware error line, the `-g` filter of the journalctl call.
const HARDWARE_ERROR: &str = "Hardware Error";

/// How many log lines are hardware errors.
pub fn errors_in(kernel: &str) -> usize {
    kernel
        .lines()
        .filter(|line| line.contains(HARDWARE_ERROR))
        .count()
}

/// The problem, with BIOS advice as the fix.
pub fn problem() -> Problem {
    Problem {
        level: Level::Critical,
        text: "Hardware error (machine check) logged: the PC froze/restarted because of a CPU or RAM fault"
            .into(),
        fix: "If it repeats: BIOS \u{2192} test with memory overclocking (XMP/EXPO) and CPU undervolt/overclock reset to stock.\n      Details: journalctl -k -b | grep \"Hardware Error\""
            .into(),
        kind: String::new(),
    }
}

/// The ok line.
pub const OK_LINE: &str = "no hardware errors (MCE)";

/// The check: hardware error lines are the critical; without them, ok.
pub fn check(outcome: &mut Outcome, kernel: &str) {
    if errors_in(kernel) > 0 {
        outcome.problems.push(problem());
    } else {
        outcome.ok(OK_LINE);
    }
}
