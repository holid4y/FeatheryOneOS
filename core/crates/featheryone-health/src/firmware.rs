//! A BIOS that went back to defaults: the `firmware.json` written by the root boot step (memory
//! below XMP, Resizable BAR off, Secure Boot changed, boot order tampered with, board clock going
//! back in time) becomes a problem for the warning and for `doctor`. It only reads the file;
//! measuring and fixing the boot order is the root's job.
//!
//! A set of drifts is a single problem, with the list lines in its body: the warning goes out
//! once per 20 h window, which uses the text as its key, and whatever is still wrong comes back
//! when the window expires.

use std::path::Path;

use featheryone::firmware::{
    self, FirmwareState, DRIFT_BOOT_ORDER_FIXED, DRIFT_BOOT_ORDER_UNFIXED, DRIFT_CLOCK_WENT_BACK,
    DRIFT_MEMORY, DRIFT_REBAR, DRIFT_SECURE_BOOT,
};

use crate::{Level, Outcome, Problem};

/// The title when the BIOS itself went back to defaults.
pub const TITLE: &str = "The BIOS went back to defaults (power loss?)";
/// The title when only the boot order was tampered with (and was restored, or could not be).
pub const BOOT_ORDER_TITLE: &str = "The UEFI boot order changed (power loss?)";

/// How to fix a reset BIOS.
const FIX: &str =
    "Enter the BIOS (Del at boot) and load your saved profile, or re-enable memory XMP/EXPO, \
Above 4G Decoding and Re-Size BAR. If the BIOS resets on every power loss, replace the CR2032 \
battery on the motherboard. Changed on purpose? feathery root firmware.accept";
/// How to fix a boot order that was already corrected.
const FIX_BOOT_ORDER_FIXED: &str =
    "Already fixed automatically at boot. If it happens again, the BIOS \
may be resetting: replace the motherboard's CR2032 battery.";
/// How to fix a boot order that could not be corrected.
const FIX_BOOT_ORDER_UNFIXED: &str = "Boot order: os-switch setup";

/// The text for a size in bytes, in the unit the BIOS shows (MiB or GiB).
fn size_text(bytes: u64) -> String {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    if bytes >= GIB && bytes.is_multiple_of(GIB) {
        format!("{} GiB", bytes / GIB)
    } else {
        format!("{} MiB", bytes / MIB)
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// The line for each drift; a code this core does not know (from a newer format) gets no
/// line.
fn line_of(code: &str, state: &FirmwareState) -> Option<String> {
    let (current, baseline) = (&state.current, &state.baseline);
    match code {
        DRIFT_MEMORY => Some(match (current.memory_mts, baseline.memory_mts) {
            (Some(now), Some(before)) => format!("Memory at {now} MT/s (was {before})"),
            _ => "Memory below what was seen before".to_owned(),
        }),
        DRIFT_REBAR => Some(match (current.rebar_bytes, baseline.rebar_bytes) {
            (Some(now), Some(before)) => {
                let what = if now <= 256 << 20 {
                    "Resizable BAR off"
                } else {
                    "Resizable BAR reduced"
                };
                format!(
                    "{what} (GPU BAR at {}, was {})",
                    size_text(now),
                    size_text(before)
                )
            }
            _ => "Resizable BAR off".to_owned(),
        }),
        DRIFT_SECURE_BOOT => Some(match (current.secure_boot, baseline.secure_boot) {
            (Some(now), Some(before)) => format!(
                "Secure Boot changed (now {}, was {})",
                on_off(now),
                on_off(before)
            ),
            _ => "Secure Boot changed".to_owned(),
        }),
        DRIFT_BOOT_ORDER_FIXED => Some("Boot order fixed (Fedora first)".to_owned()),
        DRIFT_BOOT_ORDER_UNFIXED => Some(format!(
            "The UEFI puts {} before Fedora and the automatic fix failed",
            current
                .boot_first
                .as_deref()
                .map_or_else(|| "another entry".to_owned(), |name| format!("\"{name}\""))
        )),
        DRIFT_CLOCK_WENT_BACK => {
            Some("Board clock went back in time: the CR2032 battery may be weak".to_owned())
        }
        _ => None,
    }
}

/// Whether the drift is a sign that the BIOS reset (critical), unlike the boot order, which
/// was already handled automatically.
fn is_bios_drift(code: &str) -> bool {
    matches!(
        code,
        DRIFT_MEMORY | DRIFT_REBAR | DRIFT_SECURE_BOOT | DRIFT_CLOCK_WENT_BACK
    )
}

/// The problem for the drifts of the last boot; none if there is no drift this core knows.
///
/// Critical when something in the BIOS changed (slow memory and a GPU without Resizable BAR
/// cost performance silently). Only the boot order is a warning: the boot already fixed it.
pub fn problem_of(state: &FirmwareState) -> Option<Problem> {
    let lines: Vec<String> = state
        .drift
        .iter()
        .filter_map(|code| line_of(code, state))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let bios = state.drift.iter().any(|code| is_bios_drift(code));
    let unfixed = state
        .drift
        .iter()
        .any(|code| code == DRIFT_BOOT_ORDER_UNFIXED);
    let (level, title, fix) = if bios {
        let fix = if unfixed {
            format!("{FIX}\n      {FIX_BOOT_ORDER_UNFIXED}")
        } else {
            FIX.to_owned()
        };
        (Level::Critical, TITLE, fix)
    } else if unfixed {
        (
            Level::Warning,
            BOOT_ORDER_TITLE,
            FIX_BOOT_ORDER_UNFIXED.to_owned(),
        )
    } else {
        (
            Level::Warning,
            BOOT_ORDER_TITLE,
            FIX_BOOT_ORDER_FIXED.to_owned(),
        )
    };
    let body: Vec<String> = lines.iter().map(|line| format!("- {line}")).collect();
    Some(Problem {
        level,
        text: format!("{title}\n{}", body.join("\n")),
        fix,
        kind: String::new(),
    })
}

/// Is the text a problem of this check? The legacy script has nothing like it, so the shadow
/// comparison does not count it as an extra finding.
pub fn is_problem_text(text: &str) -> bool {
    text.starts_with(TITLE) || text.starts_with(BOOT_ORDER_TITLE)
}

/// The check: reads the boot state and, if there is drift, the problem. Without a file (the
/// first boot with the core has not run yet) it stays silent; an unreadable file is an error of
/// the check.
pub fn check(outcome: &mut Outcome, path: &Path) -> Result<(), String> {
    let Some(state) = firmware::read(path)? else {
        return Ok(());
    };
    if let Some(problem) = problem_of(&state) {
        outcome.problems.push(problem);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use featheryone::firmware::{Baseline, Current};

    const GIB: u64 = 1 << 30;

    fn state(drift: &[&str]) -> FirmwareState {
        FirmwareState {
            schema: firmware::SCHEMA,
            checked: 2000,
            current: Current {
                memory_mts: Some(2133),
                rebar_bytes: Some(256 << 20),
                secure_boot: Some(true),
                boot_first: Some("Windows Boot Manager".into()),
            },
            baseline: Baseline {
                memory_mts: Some(3600),
                rebar_bytes: Some(8 * GIB),
                secure_boot: Some(false),
            },
            drift: drift.iter().map(|code| (*code).to_owned()).collect(),
            last_seen: 2000,
        }
    }

    #[test]
    fn no_drift_is_no_problem() {
        assert_eq!(problem_of(&state(&[])), None);
    }

    #[test]
    fn a_reset_bios_is_critical_with_every_change_listed() {
        let problem = problem_of(&state(&[
            "memory",
            "rebar",
            "secure_boot",
            "boot_order_fixed",
            "clock_went_back",
        ]))
        .unwrap();
        assert_eq!(problem.level, Level::Critical);
        assert_eq!(
            problem.text,
            "The BIOS went back to defaults (power loss?)\n\
             - Memory at 2133 MT/s (was 3600)\n\
             - Resizable BAR off (GPU BAR at 256 MiB, was 8 GiB)\n\
             - Secure Boot changed (now on, was off)\n\
             - Boot order fixed (Fedora first)\n\
             - Board clock went back in time: the CR2032 battery may be weak"
        );
        assert!(problem.fix.starts_with("Enter the BIOS (Del at boot)"));
        for part in [
            "XMP/EXPO",
            "Above 4G Decoding and Re-Size BAR",
            "CR2032",
            "feathery root firmware.accept",
        ] {
            assert!(
                problem.fix.contains(part),
                "missing {part:?} in {}",
                problem.fix
            );
        }
        assert_eq!(problem.kind, "");
    }

    #[test]
    fn each_bios_change_alone_is_critical() {
        for code in ["memory", "rebar", "secure_boot", "clock_went_back"] {
            let problem = problem_of(&state(&[code])).unwrap();
            assert_eq!(problem.level, Level::Critical, "{code}");
            assert!(problem.text.starts_with(TITLE), "{code}");
        }
    }

    #[test]
    fn the_boot_order_alone_is_a_warning_already_fixed() {
        let problem = problem_of(&state(&["boot_order_fixed"])).unwrap();
        assert_eq!(problem.level, Level::Warning);
        assert_eq!(
            problem.text,
            "The UEFI boot order changed (power loss?)\n\
             - Boot order fixed (Fedora first)"
        );
        assert!(problem.fix.starts_with("Already fixed"));
        assert!(!problem.fix.contains("Enter the BIOS"));
    }

    #[test]
    fn a_boot_order_that_could_not_be_fixed_names_the_culprit_and_the_command() {
        let alone = problem_of(&state(&["boot_order_unfixed"])).unwrap();
        assert_eq!(alone.level, Level::Warning);
        assert!(alone
            .text
            .contains("The UEFI puts \"Windows Boot Manager\" before Fedora"));
        assert_eq!(alone.fix, "Boot order: os-switch setup");
        let with_bios = problem_of(&state(&["memory", "boot_order_unfixed"])).unwrap();
        assert_eq!(with_bios.level, Level::Critical);
        assert!(with_bios
            .fix
            .ends_with("\n      Boot order: os-switch setup"));
    }

    #[test]
    fn rebar_partly_reduced_is_not_called_off() {
        let mut s = state(&["rebar"]);
        s.current.rebar_bytes = Some(4 * GIB);
        let problem = problem_of(&s).unwrap();
        assert!(problem
            .text
            .contains("Resizable BAR reduced (GPU BAR at 4 GiB, was 8 GiB)"));
    }

    #[test]
    fn missing_values_still_give_a_readable_line() {
        let mut s = state(&["memory", "rebar", "secure_boot"]);
        s.current = Current::default();
        s.baseline = Baseline::default();
        let problem = problem_of(&s).unwrap();
        assert!(problem.text.contains("- Memory below what was seen before"));
        assert!(problem.text.contains("- Resizable BAR off\n"));
        assert!(problem.text.ends_with("- Secure Boot changed"));
    }

    #[test]
    fn unknown_codes_from_a_newer_format_are_ignored() {
        assert_eq!(problem_of(&state(&["something_new"])), None);
        let problem = problem_of(&state(&["something_new", "memory"])).unwrap();
        assert_eq!(problem.text.lines().count(), 2, "title and one line");
    }

    #[test]
    fn the_text_is_stable_between_rounds() {
        // The 20 h window uses the text as its key: the same state gives the same text.
        let a = problem_of(&state(&["memory", "rebar"])).unwrap();
        let b = problem_of(&state(&["memory", "rebar"])).unwrap();
        assert_eq!(a.text, b.text);
    }

    #[test]
    fn problem_texts_are_recognized_for_the_shadow_comparison() {
        for drift in [
            &["memory"][..],
            &["boot_order_fixed"],
            &["boot_order_unfixed"],
        ] {
            let problem = problem_of(&state(drift)).unwrap();
            assert!(is_problem_text(&problem.text), "{drift:?}");
        }
        assert!(!is_problem_text("Hardware error (machine check) logged"));
    }

    #[test]
    fn check_reads_the_file_and_stays_quiet_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("firmware.json");
        let mut outcome = Outcome::default();
        check(&mut outcome, &path).unwrap();
        assert!(outcome.problems.is_empty());
        assert!(
            outcome.ok.is_empty(),
            "ok lines are not added: the report does not change"
        );

        std::fs::write(&path, serde_json::to_string(&state(&["memory"])).unwrap()).unwrap();
        check(&mut outcome, &path).unwrap();
        assert_eq!(outcome.problems.len(), 1);
        assert_eq!(outcome.worst(), Some(Level::Critical));

        let mut clean = Outcome::default();
        std::fs::write(&path, serde_json::to_string(&state(&[])).unwrap()).unwrap();
        check(&mut clean, &path).unwrap();
        assert!(clean.problems.is_empty());
    }

    #[test]
    fn a_broken_file_is_an_error_of_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("firmware.json");
        std::fs::write(&path, "{ broken").unwrap();
        let error = check(&mut Outcome::default(), &path).unwrap_err();
        assert!(error.contains("unreadable"), "{error}");
    }
}
