//! Shadow mode for the integrity pieces: the daemon subscribes to job completion of the legacy
//! user units on the session D-Bus and, when one finishes, checks the state that piece left
//! behind against the manifest rules and records it in the shadow history. At login, each
//! piece gets the first comparison of the day. In shadow mode nothing acts; after the switch
//! the legacy units no longer exist and nothing arrives here.

use std::cell::RefCell;
use std::rc::Rc;

use featheryone::log::{log, Priority};
use featheryone_integrity::rule::Paths;
use featheryone_integrity::shadow;
use futures_util::StreamExt;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

use crate::Core;

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The login comparisons: one per manifest piece, written to the shadow history. This
/// guarantees the minimum comparison each day, even for a piece that does not run at login.
pub fn login(core: &Rc<RefCell<Core>>) {
    let Some(paths) = Paths::from_env() else {
        log(
            Priority::Warning,
            "integrity",
            "login.no-home",
            "no HOME in the environment: pieces not compared at login",
        );
        return;
    };
    let comparisons = {
        let core = core.borrow();
        shadow::login_comparisons(&core.manifest.integrity, &paths)
    };
    for comparison in comparisons {
        core.borrow_mut().record_comparison("integrity", comparison);
    }
}

/// Follows job completions until the connection drops. Without a subscription, it logs a
/// warning and stops: no retry loop.
pub async fn follow(bus: Connection, core: Rc<RefCell<Core>>) {
    if let Err(e) = watch(&bus, &core).await {
        log(
            Priority::Warning,
            "integrity",
            "monitor-unavailable",
            &format!("cannot follow the end of the legacy units on the session D-Bus: {e}"),
        );
    }
}

async fn watch(bus: &Connection, core: &Rc<RefCell<Core>>) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(MANAGER)
        .member("JobRemoved")
        .path(MANAGER_PATH)
        .build()?;
    // The match is added before `Subscribe`, so a job finishing in between is not missed.
    let mut removed = MessageStream::for_match_rule(rule, bus, None).await?;
    featheryone::systemd::subscribe(bus).await?;
    while let Some(message) = removed.next().await {
        let message = message?;
        let (_id, _job, unit, result): (u32, OwnedObjectPath, String, String) =
            message.body().deserialize()?;
        record(&unit, &result, bus, core).await;
    }
    Ok(())
}

/// A finished legacy unit becomes a comparison in the shadow history; units from other
/// modules and pieces with no rule in the manifest have nothing to compare.
async fn record(unit: &str, result: &str, bus: &Connection, core: &Rc<RefCell<Core>>) {
    let Some(paths) = Paths::from_env() else {
        return;
    };
    let comparison = match unit {
        // Only a wireplumber start matters: the legacy prune piece is an `ExecStartPre`. On a
        // stop WirePlumber has just saved fresh state and nothing has cleaned it yet, which is
        // not a difference.
        "wireplumber.service" => {
            match active_state(bus, unit).await {
                Ok(state) if state == "active" => {}
                _ => return,
            }
            let core = core.borrow();
            shadow::wireplumber_comparison(&core.manifest.integrity, &paths)
        }
        _ => {
            let core = core.borrow();
            shadow::unit_comparison(unit, result, &core.manifest.integrity, &paths)
        }
    };
    if let Some(comparison) = comparison {
        core.borrow_mut().record_comparison("integrity", comparison);
    }
}

/// The unit's `ActiveState` over D-Bus; an error if there is no reply (the same path as the
/// game state).
async fn active_state(bus: &Connection, unit_name: &str) -> zbus::Result<String> {
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "LoadUnit",
            &(unit_name,),
        )
        .await?;
    let unit: OwnedObjectPath = reply.body().deserialize()?;
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            unit.as_str(),
            Some(PROPERTIES),
            "Get",
            &(UNIT, "ActiveState"),
        )
        .await?;
    let value: OwnedVariant = reply.body().deserialize()?;
    String::try_from(value)
}
