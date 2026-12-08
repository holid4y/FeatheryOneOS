//! systemd over D-Bus, without `systemctl`: the unit list of each scope (user and system), a
//! restart that waits for the job to finish (as `systemctl --user restart` does) and the active
//! state of a mount unit.

use std::time::Duration;

use featheryone::log::{log, Priority};
use futures_util::StreamExt;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

/// The module name for the shared log.
const MODULE: &str = "health";
pub const SYSTEMD: &str = "org.freedesktop.systemd1";
pub const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
pub const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT_IFACE: &str = "org.freedesktop.systemd1.Unit";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Deadline for a restart: 90 s, for both the safe units and `wallpaper-sync`.
pub const RESTART_DEADLINE: Duration = Duration::from_secs(90);

/// One row of `ListUnits`: the id, the load state and the active state.
#[derive(Debug, Clone)]
pub struct UnitRow {
    pub id: String,
    pub load: String,
    pub active: String,
}

/// The units in the `failed` state (like `list-units --failed --plain --no-legend`): only
/// units that really loaded count; `masked` and `not-found` are never a problem.
pub fn failed_of(rows: &[UnitRow]) -> Vec<String> {
    rows.iter()
        .filter(|row| row.active == "failed" && row.load != "masked" && row.load != "not-found")
        .map(|row| row.id.clone())
        .collect()
}

/// The failed units of the scope; without a bus it is an empty list with a log note, and it
/// never fails.
pub async fn failed(bus: Option<&Connection>) -> Vec<String> {
    let Some(bus) = bus else {
        return Vec::new();
    };
    let rows: Result<Vec<UnitRow>, String> = bus
        .call_method(Some(SYSTEMD), MANAGER_PATH, Some(MANAGER), "ListUnits", &())
        .await
        .map_err(|e| e.to_string())
        .and_then(|reply| {
            reply
                .body()
                .deserialize::<UnitsReply>()
                .map(|list| {
                    list.into_iter()
                        .map(|row| UnitRow {
                            id: row.0,
                            load: row.2,
                            active: row.3,
                        })
                        .collect::<Vec<UnitRow>>()
                })
                .map_err(|e| e.to_string())
        });
    match rows {
        Ok(rows) => failed_of(&rows),
        Err(e) => {
            log(
                Priority::Info,
                MODULE,
                "units.list-failed",
                &format!("no list of failed units: {e}"),
            );
            Vec::new()
        }
    }
}

/// The `ListUnits` reply: id, description, load, active, sub, followed, path, job.
type UnitsReply = Vec<(
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
)>;

/// The `ActiveState` of a unit through its object; `LoadUnit` loads it if it is not loaded yet.
async fn active_state(bus: &Connection, unit: &str) -> Result<String, zbus::Error> {
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "LoadUnit",
            &(unit,),
        )
        .await?;
    let path: OwnedObjectPath = reply.body().deserialize()?;
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            path.as_str(),
            Some(PROPERTIES),
            "Get",
            &(UNIT_IFACE, "ActiveState"),
        )
        .await?;
    let value: OwnedVariant = reply.body().deserialize()?;
    String::try_from(value)
}

/// After the restart: is the unit still `failed`? A read error counts as no, like `is-failed`
/// on a unit that vanished halfway, which never prints `failed`.
pub async fn still_failed(bus: &Connection, unit: &str) -> bool {
    active_state(bus, unit)
        .await
        .is_ok_and(|state| state == "failed")
}

/// Is the mount unit active, i.e. the volume mounted? Without a bus this is an error of the
/// check rather than "unmounted": a false "unmounted" here would trigger the repair for no
/// reason.
pub async fn mount_active(bus: Option<&Connection>, unit: &str) -> Result<bool, String> {
    let Some(bus) = bus else {
        return Err("no system bus to look at the mount unit".into());
    };
    match active_state(bus, unit).await {
        Ok(state) => Ok(state == "active"),
        // A unit that does not exist is not mounted; anything else is an error of the check.
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str().ends_with("NoSuchUnit") => {
            Ok(false)
        }
        Err(e) => Err(format!("unit {unit}: {e}")),
    }
}

/// Like `systemctl --user restart`: asks for the restart and waits for the job to finish
/// before reading the state, with the same 90 s deadline. The `reset-failed` before it belongs
/// to the safe units, not to this path. Errors are only logged: the state read afterwards
/// decides.
pub async fn restart(bus: &Connection, unit: &str) {
    let asked = async {
        // Subscribe before asking, so the end of the job cannot be missed.
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(MANAGER)
            .member("JobRemoved")
            .path(MANAGER_PATH)
            .build()?;
        let mut removed = MessageStream::for_match_rule(rule, bus, None).await?;
        let _ = featheryone::systemd::subscribe(bus).await;
        let reply = bus
            .call_method(
                Some(SYSTEMD),
                MANAGER_PATH,
                Some(MANAGER),
                "RestartUnit",
                &(unit, "replace"),
            )
            .await?;
        let job: OwnedObjectPath = reply.body().deserialize()?;
        let wait = async {
            while let Some(message) = removed.next().await {
                let Ok(message) = message else {
                    return;
                };
                let Ok((_id, job_path, _unit, _result)) =
                    message
                        .body()
                        .deserialize::<(u32, OwnedObjectPath, String, String)>()
                else {
                    continue;
                };
                if job_path == job {
                    return;
                }
            }
        };
        if tokio::time::timeout(RESTART_DEADLINE, wait).await.is_err() {
            log(
                Priority::Warning,
                MODULE,
                "units.restart-timeout",
                &format!("the restart of {unit} did not finish in time; going with whatever state there is"),
            );
        }
        Ok::<(), zbus::Error>(())
    };
    if let Err(e) = asked.await {
        log(
            Priority::Warning,
            MODULE,
            "units.restart-failed",
            &format!("the restart of {unit} failed: {e}"),
        );
    }
}

/// Like `systemctl --user reset-failed` for the safe units, before the restart; a failure is only logged.
pub async fn reset_failed(bus: &Connection, unit: &str) {
    if let Err(e) = bus
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "ResetFailedUnit",
            &(unit,),
        )
        .await
    {
        log(
            Priority::Info,
            MODULE,
            "units.reset-failed-failed",
            &format!("the reset-failed of {unit} failed: {e}"),
        );
    }
}
