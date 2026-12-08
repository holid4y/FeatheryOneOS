//! The firmware (BIOS/UEFI) state in `/var/lib/featheryone/firmware.json`: the root boot stage
//! records what it measured, what it learned as normal and what drifted; the session health
//! check only reads it.
//!
//! A power loss can reset the BIOS settings (memory speed back to the default, Resizable BAR
//! off, Secure Boot toggled, boot order changed) without anyone noticing for days. The
//! comparison rules live here, pure, so root and the health check agree.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Where root keeps the state; the directory is root-owned and already exists.
pub const STATE_PATH: &str = "/var/lib/featheryone/firmware.json";

/// The file format version.
pub const SCHEMA: u32 = 1;

/// How far the clock can go back without counting as a dead battery: Windows writes local time
/// to the board and Linux reads it as UTC, so going back a few hours is normal on a dual boot.
/// A board that lost its battery goes back years (the BIOS factory date), far beyond this.
pub const CLOCK_TOLERANCE_SECS: u64 = 24 * 3600;

/// The memory speed fell below the best one seen.
pub const DRIFT_MEMORY: &str = "memory";
/// The GPU BAR became smaller than the best one seen (Resizable BAR off).
pub const DRIFT_REBAR: &str = "rebar";
/// Secure Boot changed since the first reading (or since the last `firmware.accept`).
pub const DRIFT_SECURE_BOOT: &str = "secure_boot";
/// The UEFI put another entry ahead of Fedora and the boot stage fixed it.
pub const DRIFT_BOOT_ORDER_FIXED: &str = "boot_order_fixed";
/// The UEFI put another entry ahead of Fedora and the fix failed.
pub const DRIFT_BOOT_ORDER_UNFIXED: &str = "boot_order_unfixed";
/// The board clock went back in time: the classic sign of a dead CR2032 battery.
pub const DRIFT_CLOCK_WENT_BACK: &str = "clock_went_back";

/// What the boot measured now; `None` is what could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Current {
    /// The lowest configured speed among the memory modules, in MT/s.
    pub memory_mts: Option<u32>,
    /// The size of the boot GPU BAR0, in bytes.
    pub rebar_bytes: Option<u64>,
    /// `Some(true)` with Secure Boot on.
    pub secure_boot: Option<bool>,
    /// The name of the first BootOrder entry as the BIOS delivered it this boot, before any
    /// fix.
    pub boot_first: Option<String>,
}

/// What counts as normal: the best value seen, learned automatically.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    pub memory_mts: Option<u32>,
    pub rebar_bytes: Option<u64>,
    pub secure_boot: Option<bool>,
}

/// The whole file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirmwareState {
    pub schema: u32,
    /// When this boot checked (epoch in seconds).
    pub checked: u64,
    #[serde(default)]
    pub current: Current,
    #[serde(default)]
    pub baseline: Baseline,
    /// The drift codes of this boot, in this fixed order.
    #[serde(default)]
    pub drift: Vec<String>,
    /// The time the last boot checked, so the next one can notice the clock going back.
    #[serde(default)]
    pub last_seen: u64,
}

/// What happened to the boot order on this boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootOrder {
    /// Fedora was already the first entry, or there is nothing to fix.
    Fine,
    /// Another entry was ahead and the order was rewritten with Fedora first.
    Fixed,
    /// Another entry was ahead and the rewrite failed.
    FixFailed,
}

/// The drifts against what counts as normal; only compares when both sides are known.
pub fn compute_drift(baseline: &Baseline, current: &Current) -> Vec<&'static str> {
    let mut drift = Vec::new();
    if let (Some(base), Some(now)) = (baseline.memory_mts, current.memory_mts) {
        if now < base {
            drift.push(DRIFT_MEMORY);
        }
    }
    if let (Some(base), Some(now)) = (baseline.rebar_bytes, current.rebar_bytes) {
        if now < base {
            drift.push(DRIFT_REBAR);
        }
    }
    if let (Some(base), Some(now)) = (baseline.secure_boot, current.secure_boot) {
        if now != base {
            drift.push(DRIFT_SECURE_BOOT);
        }
    }
    drift
}

impl FirmwareState {
    /// The state after a boot: learns the normal (highest memory speed and largest BAR seen;
    /// Secure Boot is the first reading), computes the drifts and stores the time for the next
    /// boot. `previous` is the earlier file, if any.
    pub fn observe(
        previous: Option<&Self>,
        current: Current,
        boot_order: BootOrder,
        now: u64,
    ) -> Self {
        let mut baseline = previous.map(|p| p.baseline.clone()).unwrap_or_default();
        baseline.memory_mts = baseline.memory_mts.max(current.memory_mts);
        baseline.rebar_bytes = baseline.rebar_bytes.max(current.rebar_bytes);
        if baseline.secure_boot.is_none() {
            baseline.secure_boot = current.secure_boot;
        }
        let mut drift = compute_drift(&baseline, &current);
        match boot_order {
            BootOrder::Fine => {}
            BootOrder::Fixed => drift.push(DRIFT_BOOT_ORDER_FIXED),
            BootOrder::FixFailed => drift.push(DRIFT_BOOT_ORDER_UNFIXED),
        }
        let went_back = previous.is_some_and(|p| {
            p.last_seen > 0 && now.saturating_add(CLOCK_TOLERANCE_SECS) < p.last_seen
        });
        if went_back {
            drift.push(DRIFT_CLOCK_WENT_BACK);
        }
        Self {
            schema: SCHEMA,
            checked: now,
            current,
            baseline,
            drift: drift.into_iter().map(str::to_owned).collect(),
            last_seen: now,
        }
    }

    /// `firmware.accept`: what the boot measured becomes the normal, for when the BIOS was
    /// changed on purpose (Secure Boot on, memory at 3200...). What could not be read at boot
    /// does not erase what was already known. The drifts of this boot are acknowledged.
    pub fn accept(&mut self) {
        let current = self.current.clone();
        if current.memory_mts.is_some() {
            self.baseline.memory_mts = current.memory_mts;
        }
        if current.rebar_bytes.is_some() {
            self.baseline.rebar_bytes = current.rebar_bytes;
        }
        if current.secure_boot.is_some() {
            self.baseline.secure_boot = current.secure_boot;
        }
        self.drift.clear();
    }
}

/// Reads the state. No file (the first boot has not run yet) is `None`; unreadable or in
/// another format is an error, with the path in the text.
pub fn read(path: &Path) -> Result<Option<FirmwareState>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let state: FirmwareState =
        serde_json::from_str(&text).map_err(|e| format!("{}: unreadable ({e})", path.display()))?;
    if state.schema != SCHEMA {
        return Err(format!(
            "{}: unsupported schema {} (this core speaks {SCHEMA})",
            path.display(),
            state.schema
        ));
    }
    Ok(Some(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    fn current(memory: Option<u32>, rebar: Option<u64>, secure: Option<bool>) -> Current {
        Current {
            memory_mts: memory,
            rebar_bytes: rebar,
            secure_boot: secure,
            boot_first: Some("Fedora".into()),
        }
    }

    fn good() -> Current {
        current(Some(3600), Some(8 * GIB), Some(false))
    }

    #[test]
    fn the_first_run_learns_everything_and_has_no_drift() {
        let state = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        assert_eq!(state.baseline.memory_mts, Some(3600));
        assert_eq!(state.baseline.rebar_bytes, Some(8 * GIB));
        assert_eq!(state.baseline.secure_boot, Some(false));
        assert!(state.drift.is_empty());
        assert_eq!(state.checked, 1000);
        assert_eq!(state.last_seen, 1000);
    }

    #[test]
    fn a_reset_bios_is_drift_against_the_learned_baseline() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let reset = current(Some(2133), Some(256 * MIB), Some(true));
        let second = FirmwareState::observe(Some(&first), reset, BootOrder::Fine, 2000);
        assert_eq!(second.drift, ["memory", "rebar", "secure_boot"]);
        // The baseline does not drop with the drift: it stays at the best seen.
        assert_eq!(second.baseline, first.baseline);
    }

    #[test]
    fn the_baseline_only_goes_up() {
        let slow = current(Some(2133), Some(256 * MIB), Some(false));
        let first = FirmwareState::observe(None, slow, BootOrder::Fine, 1000);
        assert_eq!(first.baseline.memory_mts, Some(2133));
        let second = FirmwareState::observe(Some(&first), good(), BootOrder::Fine, 2000);
        assert_eq!(second.baseline.memory_mts, Some(3600));
        assert_eq!(second.baseline.rebar_bytes, Some(8 * GIB));
        assert!(second.drift.is_empty(), "going up is never drift");
    }

    #[test]
    fn secure_boot_baseline_is_the_first_value_seen() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let on = current(Some(3600), Some(8 * GIB), Some(true));
        let second = FirmwareState::observe(Some(&first), on, BootOrder::Fine, 2000);
        assert_eq!(second.baseline.secure_boot, Some(false), "does not follow");
        assert_eq!(second.drift, ["secure_boot"]);
    }

    #[test]
    fn unknown_values_never_drift_and_never_erase_the_baseline() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let blind = current(None, None, None);
        let second = FirmwareState::observe(Some(&first), blind, BootOrder::Fine, 2000);
        assert!(second.drift.is_empty());
        assert_eq!(second.baseline, first.baseline);
        // With no reading the first time, Secure Boot is learned when it shows up.
        let first =
            FirmwareState::observe(None, current(Some(3600), None, None), BootOrder::Fine, 1);
        assert_eq!(first.baseline.secure_boot, None);
        let second = FirmwareState::observe(Some(&first), good(), BootOrder::Fine, 2);
        assert_eq!(second.baseline.secure_boot, Some(false));
    }

    #[test]
    fn boot_order_events_are_drift_after_the_baseline_codes() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let reset = current(Some(2133), Some(8 * GIB), Some(false));
        let fixed = FirmwareState::observe(Some(&first), reset.clone(), BootOrder::Fixed, 2000);
        assert_eq!(fixed.drift, ["memory", "boot_order_fixed"]);
        let failed = FirmwareState::observe(Some(&first), reset, BootOrder::FixFailed, 2000);
        assert_eq!(failed.drift, ["memory", "boot_order_unfixed"]);
    }

    #[test]
    fn the_clock_going_back_is_flagged_beyond_the_tolerance() {
        let year = 365 * 24 * 3600;
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 10 * year);
        // The board went back to the factory date.
        let back = FirmwareState::observe(Some(&first), good(), BootOrder::Fine, 2 * year);
        assert_eq!(back.drift, ["clock_went_back"]);
        assert_eq!(
            back.last_seen,
            2 * year,
            "the next boot compares against this one"
        );
        // A few hours less (Windows writing local time) is normal.
        let skew =
            FirmwareState::observe(Some(&first), good(), BootOrder::Fine, 10 * year - 3 * 3600);
        assert!(skew.drift.is_empty());
        // Exactly at the edge of the tolerance does not count yet.
        let edge = FirmwareState::observe(
            Some(&first),
            good(),
            BootOrder::Fine,
            10 * year - CLOCK_TOLERANCE_SECS,
        );
        assert!(edge.drift.is_empty());
        let past = FirmwareState::observe(
            Some(&first),
            good(),
            BootOrder::Fine,
            10 * year - CLOCK_TOLERANCE_SECS - 1,
        );
        assert_eq!(past.drift, ["clock_went_back"]);
    }

    #[test]
    fn a_first_run_has_no_clock_to_compare() {
        let state = FirmwareState::observe(None, good(), BootOrder::Fine, 5);
        assert!(state.drift.is_empty());
    }

    #[test]
    fn accept_makes_the_current_values_the_baseline_and_clears_the_drift() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let changed = current(Some(3200), Some(8 * GIB), Some(true));
        let mut second = FirmwareState::observe(Some(&first), changed, BootOrder::Fixed, 2000);
        assert_eq!(second.drift, ["memory", "secure_boot", "boot_order_fixed"]);
        second.accept();
        assert_eq!(second.baseline.memory_mts, Some(3200), "can even go down");
        assert_eq!(second.baseline.secure_boot, Some(true));
        assert!(second.drift.is_empty());
        // On the next boot, with the BIOS as it is, there is no drift.
        let third = FirmwareState::observe(
            Some(&second),
            current(Some(3200), Some(8 * GIB), Some(true)),
            BootOrder::Fine,
            3000,
        );
        assert!(third.drift.is_empty());
    }

    #[test]
    fn accept_keeps_what_the_boot_could_not_read() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let mut second =
            FirmwareState::observe(Some(&first), current(None, None, None), BootOrder::Fine, 2);
        second.accept();
        assert_eq!(second.baseline, first.baseline);
    }

    #[test]
    fn the_file_has_the_agreed_shape() {
        let first = FirmwareState::observe(None, good(), BootOrder::Fine, 1000);
        let value = serde_json::to_value(&first).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "schema": 1,
                "checked": 1000,
                "current": {
                    "memory_mts": 3600,
                    "rebar_bytes": 8 * GIB,
                    "secure_boot": false,
                    "boot_first": "Fedora",
                },
                "baseline": {
                    "memory_mts": 3600,
                    "rebar_bytes": 8 * GIB,
                    "secure_boot": false,
                },
                "drift": [],
                "last_seen": 1000,
            })
        );
    }

    #[test]
    fn read_tells_missing_from_broken_from_foreign() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("firmware.json");
        assert_eq!(read(&path), Ok(None));
        fs::write(&path, "{ not json").unwrap();
        assert!(read(&path).unwrap_err().contains("unreadable"));
        fs::write(&path, r#"{"schema": 9, "checked": 1}"#).unwrap();
        assert!(read(&path).unwrap_err().contains("schema 9"));
        let state = FirmwareState::observe(None, good(), BootOrder::Fine, 7);
        fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(read(&path), Ok(Some(state)));
    }
}
