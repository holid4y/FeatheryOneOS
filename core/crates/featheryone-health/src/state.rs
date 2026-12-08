//! The module's internal state (`health.json`, written atomically by `StateDir`): the warning
//! window, the unclean shutdowns and the last round, which `doctor` reads from here. In shadow
//! mode the window is re-seeded from the legacy `pc-health` `state.json` on every start.

use std::fs;
use std::path::Path;

use featheryone::log::{log, Priority};
use featheryone::state::{StateDir, StateError};
use serde::{Deserialize, Serialize};

use crate::{Level, Problem};

/// The module name in the state: `~/.local/state/featheryone/health.json`.
const MODULE: &str = "health";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HealthState {
    /// The last `unsafe_shutdowns` value seen in the NVMe SMART data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsafe_shutdowns: Option<u64>,
    /// The sha1 key of the last set of problems that was announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_key: Option<String>,
    /// When the last warning went out (epoch seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_time: Option<f64>,
    /// When the last round finished (epoch seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<f64>,
    /// The boot card the GPU check looks for; remembered so the "gone from the bus" warning
    /// still works when there is no `boot_vga` left to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<crate::gpus::Gpu>,
    /// The problems of the last round, so `doctor` can say what to do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_problems: Vec<Problem>,
}

impl HealthState {
    /// The module state; if unreadable or missing, starts from scratch and says so in the log.
    ///
    /// `seed` is the legacy `pc-health` `state.json`: in shadow mode it is re-read on every
    /// start, and the window and the unclean shutdowns always come from there, so both sides
    /// agree.
    pub fn load(state: &StateDir, seed: Option<&Path>) -> Self {
        let mut me: Self = state.load(MODULE).unwrap_or_else(|error| {
            log(
                Priority::Warning,
                "health",
                "state.unreadable",
                &format!("health state unreadable, starting over: {error}"),
            );
            Self::default()
        });
        if let Some(seed) = seed {
            if let Some(fresh) = read_seed(seed) {
                me.unsafe_shutdowns = fresh.unsafe_shutdowns.or(me.unsafe_shutdowns);
                me.last_key = fresh.last_key.or(me.last_key);
                me.last_time = fresh.last_time.or(me.last_time);
            }
        }
        me
    }

    pub fn save(&self, state: &StateDir) -> Result<(), StateError> {
        state.save(MODULE, self)
    }

    /// The worst level of the last round, for `doctor`.
    pub fn worst(&self) -> Option<Level> {
        self.last_problems.iter().map(|p| p.level).max()
    }
}

/// The fields the legacy `pc-health` writes to `state.json`.
#[derive(Deserialize)]
struct Seed {
    unsafe_shutdowns: Option<u64>,
    last_key: Option<String>,
    last_time: Option<f64>,
}

/// Reads the legacy `state.json`; if unreadable, it seeds nothing.
fn read_seed(path: &Path) -> Option<Seed> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text)
        .map_err(|e| {
            log(
                Priority::Info,
                "health",
                "seed.unreadable",
                &format!("the legacy state.json seeds nothing: {e}"),
            );
            e
        })
        .ok()
}
