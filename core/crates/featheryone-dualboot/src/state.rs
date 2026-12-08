//! The module state: what has already been decided in the current boot. The restore decision
//! and the status comparison happen once per boot, even if the daemon restarts in between.

use std::fs;

use serde::{Deserialize, Serialize};

use featheryone::log::{log, Priority};
use featheryone::state::StateDir;

/// Module name in the shared log.
const MODULE: &str = "dual-boot";
/// Name of the file in the core state directory (`dual-boot.json`).
const STATE_MODULE: &str = "dual-boot";

/// What the module has already done in the current boot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualBootState {
    /// The current boot (the kernel's `boot_id`); state from another boot starts clean.
    pub boot_id: String,
    /// Whether `os-switch status` has already been compared with `boot.status` in this boot.
    pub status_compared: bool,
    /// Whether this boot's restore has been decided (action or shadow comparison, once per boot).
    pub restore_handled: bool,
}

/// The current boot, identified by the kernel's `/proc/sys/kernel/random/boot_id`.
pub fn boot_id() -> String {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map(|text| text.trim().to_owned())
        .unwrap_or_default()
}

impl DualBootState {
    /// The saved state when it belongs to this boot; from another boot, reset to the current one.
    pub fn for_boot(saved: DualBootState, boot: &str) -> DualBootState {
        if saved.boot_id == boot {
            saved
        } else {
            DualBootState {
                boot_id: boot.to_owned(),
                status_compared: false,
                restore_handled: false,
            }
        }
    }
}

/// Reads the module state adjusted to the current boot; if it is corrupt, starts clean.
pub fn load(state: &StateDir, boot: &str) -> DualBootState {
    let saved: DualBootState = state.load(STATE_MODULE).unwrap_or_else(|e| {
        log(
            Priority::Warning,
            MODULE,
            "state.unreadable",
            &format!("dual-boot state unreadable, starting over: {e}"),
        );
        DualBootState::default()
    });
    DualBootState::for_boot(saved, boot)
}

/// Writes the module state.
pub fn save(state: &StateDir, value: &DualBootState) {
    if let Err(e) = state.save(STATE_MODULE, value) {
        log(
            Priority::Warning,
            MODULE,
            "state.save-failed",
            &format!("could not write the dual-boot state: {e}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_boot_keeps_its_flags_and_another_boot_starts_clean() {
        let saved = DualBootState {
            boot_id: "boot-1".into(),
            status_compared: true,
            restore_handled: true,
        };
        let same = DualBootState::for_boot(saved.clone(), "boot-1");
        assert_eq!(same, saved);

        let other = DualBootState::for_boot(saved, "boot-2");
        assert_eq!(other.boot_id, "boot-2");
        assert!(!other.status_compared);
        assert!(!other.restore_handled);
    }

    #[test]
    fn the_kernel_boot_id_is_a_real_uuid() {
        let boot = boot_id();
        assert_eq!(boot.len(), 36, "{boot}");
        assert!(boot.as_bytes()[8] == b'-', "{boot}");
    }
}
