//! The unit check: failed units of the user and the system, restarting the safe ones, with
//! texts that differ between scopes.

use std::collections::HashSet;

use zbus::Connection;

use crate::systemd;
use crate::{Level, Outcome, Problem};

/// Which scope the unit belongs to, for the fix hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

/// The ok line when nothing failed, the first check of the round.
pub const OK_LINE: &str = "no failed services";

/// The start of a unit problem text; the shadow comparison uses it to find the unit name.
pub const PROBLEM_PREFIX: &str = "Service failed: ";
/// The `kind` of a failed-unit finding: the link drops the finding once the unit is back.
pub const KIND: &str = "unit";

/// The end of a unit fix text; the shadow comparison uses it to find the unit name.
pub const FIXED_SUFFIX: &str = " had failed and was restarted";

/// The problem for a failed unit, with the journalctl and restart commands for its scope.
pub fn problem_of(scope: Scope, unit: &str) -> Problem {
    let fix = match scope {
        Scope::User => format!(
            "journalctl --user -u {unit} -n 50   (see the error)\n      systemctl --user restart {unit}"
        ),
        Scope::System => format!(
            "journalctl -u {unit} -n 50   (see the error)\n      sudo systemctl restart {unit}"
        ),
    };
    Problem {
        level: Level::Error,
        text: format!("{PROBLEM_PREFIX}{unit}"),
        fix,
        kind: KIND.to_owned(),
    }
}

/// A unit that came back after the safe restart.
pub fn fixed_of(unit: &str) -> String {
    format!("{unit}{FIXED_SUFFIX}")
}

/// The whole check: the failed units of each scope, restarting the safe ones in active mode.
/// The HDD mount is skipped in both scopes (`check_hdd` owns it); the safe list comes from the
/// manifest (`[health] safe_restart`).
pub async fn check(
    outcome: &mut Outcome,
    user_bus: Option<&Connection>,
    system_bus: Option<&Connection>,
    safe_restart: &[String],
    hdd_unit: Option<&str>,
    fixes: bool,
) {
    let safe: HashSet<&str> = safe_restart.iter().map(String::as_str).collect();
    let before = outcome.problems.len();
    for scope in [Scope::User, Scope::System] {
        let bus = match scope {
            Scope::User => user_bus,
            Scope::System => system_bus,
        };
        let failed = systemd::failed(bus).await;
        for unit in &failed {
            if Some(unit.as_str()) == hdd_unit {
                continue;
            }
            if scope == Scope::User && safe.contains(unit.as_str()) {
                if fixes {
                    if let Some(bus) = bus {
                        systemd::reset_failed(bus, unit).await;
                        systemd::restart(bus, unit).await;
                        if !systemd::still_failed(bus, unit).await {
                            outcome.fixed(fixed_of(unit));
                            continue;
                        }
                    }
                }
                // No fix attempted (shadow mode) or it did not work: report the problem.
                outcome.problems.push(problem_of(scope, unit));
            } else {
                outcome.problems.push(problem_of(scope, unit));
            }
        }
    }
    // The ok line says this check found no problem, not that the global list is empty (units
    // run first, and a unit that the restart fixed also leaves the report without problems).
    if outcome.problems.len() == before {
        outcome.ok(OK_LINE);
    }
}
