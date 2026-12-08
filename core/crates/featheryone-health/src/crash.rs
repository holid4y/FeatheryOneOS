//! Unclean shutdowns: the delta of the NVMe SMART `unsafe_shutdowns` counter against the value
//! kept in the state. A missing field in the log is an error of the check, which the isolation
//! turns into a warning instead of aborting the round.

use serde_json::Value;

use crate::state::HealthState;

/// What the check concluded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Crash {
    /// No SMART data to read: stay silent.
    Skipped,
    /// First value seen: stored in the state, no warning.
    Learned,
    /// Went up since the last check: the delta for the warning.
    Delta(u64),
}

/// Reads the unsafe shutdowns from the NVMe SMART JSON and compares them with the state; the
/// new value is stored whenever it could be read.
///
/// A missing field is reported as the field name in quotes, so the isolation warning reads the
/// same as a lookup failure would.
pub fn scan(nvme: &Value, state: &mut HealthState) -> Result<Crash, String> {
    let Some(log) = nvme.get("nvme_smart_health_information_log") else {
        return Ok(Crash::Skipped);
    };
    let Some(unsafe_shutdowns) = log.get("unsafe_shutdowns").and_then(Value::as_u64) else {
        return Err("'unsafe_shutdowns'".to_owned());
    };
    let last = state.unsafe_shutdowns;
    state.unsafe_shutdowns = Some(unsafe_shutdowns);
    match last {
        None => Ok(Crash::Learned),
        Some(last) if unsafe_shutdowns > last => Ok(Crash::Delta(unsafe_shutdowns - last)),
        Some(_) => Ok(Crash::Learned),
    }
}

/// The start of the unclean-shutdown text; the shadow comparison recognizes the legacy
/// script's problem by it.
pub const TEXT_PREFIX: &str = "The PC shut down uncleanly";

/// The warning for the delta, with its text and how to fix it.
pub fn problem(delta: u64) -> crate::Problem {
    crate::Problem {
        level: crate::Level::Warning,
        text: format!("{TEXT_PREFIX} {delta}\u{d7} since the last check (crash/freeze)"),
        fix:
            "If it was not a power outage: journalctl -b -1 -p err | tail -40\n      Frozen solid? \
              Alt+Print, then type R E I S U B slowly (clean reboot)."
                .to_owned(),
        kind: String::new(),
    }
}
