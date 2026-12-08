//! Dual boot inside the daemon: the Discord call comes back on its own the moment the session
//! target comes up, like the legacy `discord-vc-restore.service`, once per boot. In shadow mode
//! the decision is read at startup (before any unit touches `discord.json`, for the
//! comparison); in active mode the action waits for the target, the same moment as the legacy
//! unit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};

use featheryone::log::{log, Priority};
use featheryone::shadow::Comparison;
use featheryone_dualboot::discord::{self, LineSink, RestoreDecision, RestoreTiming};
use featheryone_dualboot::json::Json;
use featheryone_dualboot::options::{discord_env, DiscordEnv};
use featheryone_dualboot::state;
use futures_util::StreamExt;
use serde_json::Value;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

use crate::Core;

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The target the legacy unit waited for before restoring the call.
const SESSION_TARGET: &str = "hyprland-session.target";
/// Module name in the shared log.
const MODULE: &str = "dual-boot";
/// The legacy unit that restores the call at login.
const RESTORE_UNIT: &str = "discord-vc-restore.service";
/// Deadline for the legacy `os-switch status` in the shadow comparison.
const STATUS_DEADLINE: Duration = Duration::from_secs(10);
/// The legacy unit runs twice in the same login (wanted by two targets that come up together):
/// within this window, only one record is kept.
const LOGIN_WINDOW: Duration = Duration::from_secs(30);

/// The startup decision: what `discord.json` said before any unit touched it.
struct Startup {
    decision: RestoreDecision,
    /// The `consumed` value from then, so the comparison can see what the unit changed.
    consumed: bool,
}

/// Reads the decision at startup (shadow) and follows the session target (active) until the
/// connection drops.
pub async fn follow(bus: Connection, core: Rc<RefCell<Core>>) {
    let (section, shadow) = {
        let core = core.borrow();
        (core.manifest.dual_boot.clone(), core.shadow)
    };
    if section.shared_disk().is_none() {
        log(
            Priority::Info,
            MODULE,
            "shared-disk.unset",
            "no shared disk in the manifest ([dual_boot] hdd); the Discord call does not come back on its own",
        );
        return;
    }
    let env = discord_env(&section);
    if shadow {
        // The decision from before any unit touched the file: the comparison reads from here.
        let startup = read_startup(&env.state);
        compare_status_once(&core).await;
        watch_restore_unit(&bus, &env.state, &startup, &core).await;
        return;
    }
    if let Err(e) = follow_target(&bus, env, &core).await {
        log(
            Priority::Warning,
            MODULE,
            "session-target.unavailable",
            &format!(
                "no session target ({SESSION_TARGET}): {e}; the Discord call does not come back on its own"
            ),
        );
    }
}

/// The startup decision with the `consumed` value from then; without a file, `None`.
fn read_startup(discord_json: &Path) -> Option<Startup> {
    let data = discord::load_state(discord_json).ok()?;
    let consumed = data.get("consumed").is_some_and(Json::truthy);
    Some(Startup {
        decision: discord::decide(&data, discord::now_unix()),
        consumed,
    })
}

/// Compares the legacy `os-switch status` with the root service's `boot.status`: one per boot,
/// even if the daemon restarts in the middle.
async fn compare_status_once(core: &Rc<RefCell<Core>>) {
    let boot = state::boot_id();
    let already = {
        let core = core.borrow();
        let module = state::load(&core.state, &boot);
        module.status_compared
    };
    if already {
        return;
    }
    {
        let core = core.borrow();
        let mut module = state::load(&core.state, &boot);
        module.status_compared = true;
        state::save(&core.state, &module);
    }
    let comparison = status_comparison().await;
    core.borrow_mut()
        .record_comparison("dual-boot-status", comparison);
}

/// The raw text the legacy script prints against what the root service reported from UEFI.
async fn status_comparison() -> Comparison {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    let script = home.join(".local/bin/os-switch");
    let theirs = tokio::time::timeout(STATUS_DEADLINE, async {
        let output = tokio::process::Command::new(&script)
            .arg("status")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await;
        match output {
            Ok(output) if output.status.success() => {
                Ok::<String, std::io::Error>(String::from_utf8_lossy(&output.stdout).into_owned())
            }
            _ => Err(std::io::Error::other("the legacy os-switch did not run")),
        }
    })
    .await;
    let theirs = match theirs {
        Ok(Ok(text)) => text,
        _ => return Comparison::Undetermined("the legacy os-switch did not run".into()),
    };
    let Some(info) = crate::root_shadow::boot_status().await else {
        return Comparison::Undetermined("the root service did not answer boot.status".into());
    };
    let ours = info.get("raw").and_then(Value::as_str).unwrap_or_default();
    if theirs == ours {
        Comparison::Clean
    } else {
        Comparison::Differs(format!(
            "os-switch status: the legacy text has {} bytes and boot.status reported {}",
            theirs.len(),
            ours.len()
        ))
    }
}

/// The end of the legacy unit's job against the decision read at startup, recorded in the
/// shadow history. One record per login.
async fn watch_restore_unit(
    bus: &Connection,
    discord_json: &Path,
    startup: &Option<Startup>,
    core: &Rc<RefCell<Core>>,
) {
    if let Err(e) = watch_jobs(bus, discord_json, startup, core).await {
        log(
            Priority::Warning,
            MODULE,
            "restore.monitor-unavailable",
            &format!("cannot watch the end of the legacy unit's job on the user D-Bus: {e}"),
        );
    }
}

async fn watch_jobs(
    bus: &Connection,
    discord_json: &Path,
    startup: &Option<Startup>,
    core: &Rc<RefCell<Core>>,
) -> zbus::Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(MANAGER)
        .member("JobRemoved")
        .path(MANAGER_PATH)
        .build()?;
    let mut removed = MessageStream::for_match_rule(rule, bus, None).await?;
    featheryone::systemd::subscribe(bus).await?;
    let mut recorded: Option<Instant> = None;
    while let Some(message) = removed.next().await {
        let message = message?;
        let (_id, _job, unit, result): (u32, OwnedObjectPath, String, String) =
            message.body().deserialize()?;
        if unit != RESTORE_UNIT || result != "done" {
            continue;
        }
        if recorded.is_some_and(|at| at.elapsed() < LOGIN_WINDOW) {
            continue;
        }
        recorded = Some(Instant::now());
        let comparison = restore_comparison(discord_json, startup);
        core.borrow_mut()
            .record_comparison("discord-vc-restore", comparison);
    }
    Ok(())
}

/// The startup decision against `discord.json` re-read when the unit's job ends: `consumed`
/// means the unit restored; its outcome (joined, timeout...) is not part of the comparison.
fn restore_comparison(discord_json: &Path, startup: &Option<Startup>) -> Comparison {
    let now = discord::load_state(discord_json);
    let Some(startup) = startup else {
        return match now {
            Err(_) => Comparison::Clean,
            Ok(_) => Comparison::Undetermined("discord.json appeared after startup".into()),
        };
    };
    let now = match now {
        Ok(file) => file,
        Err(_) => return Comparison::Undetermined("discord.json disappeared after startup".into()),
    };
    let consumed = now.get("consumed").is_some_and(Json::truthy);
    match (&startup.decision, consumed) {
        (RestoreDecision::Restore { .. }, true) => Comparison::Clean,
        (RestoreDecision::Restore { .. }, false) => Comparison::Differs(
            "discord-vc-restore: the unit finished without consuming the pending call".into(),
        ),
        (RestoreDecision::Nothing(_), _) if consumed == startup.consumed => Comparison::Clean,
        (RestoreDecision::Nothing(reason), _) => Comparison::Differs(format!(
            "discord-vc-restore: the unit touched what the core would have left alone ({reason})"
        )),
    }
}

/// Follows the session target: once it is active and not yet handled this boot, the restore runs.
async fn follow_target(
    bus: &Connection,
    env: DiscordEnv,
    core: &Rc<RefCell<Core>>,
) -> zbus::Result<()> {
    let reply = bus
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "LoadUnit",
            &(SESSION_TARGET,),
        )
        .await?;
    let unit: OwnedObjectPath = reply.body().deserialize()?;
    // systemd only emits unit signals to whoever subscribed.
    featheryone::systemd::subscribe(bus).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PROPERTIES)
        .member("PropertiesChanged")
        .path(unit.as_str())
        .build()?;
    // Subscribe before the first read so the target coming up in between is not missed.
    let mut changes = MessageStream::for_match_rule(rule, bus, None).await?;
    if is_active(bus, &unit).await? {
        handle(&env, core).await;
    }
    while let Some(message) = changes.next().await {
        let message = message?;
        let (iface, changed, invalidated): (String, HashMap<String, OwnedVariant>, Vec<String>) =
            message.body().deserialize()?;
        if iface != UNIT {
            continue;
        }
        let state = match changed.get("ActiveState") {
            Some(value) => String::try_from(value.clone())?,
            None if invalidated.iter().any(|p| p == "ActiveState") => {
                is_active(bus, &unit).await?.to_string()
            }
            None => continue,
        };
        if state == "active" {
            handle(&env, core).await;
        }
    }
    Ok(())
}

/// Whether the target is active, read the same way the game reads its unit's state.
async fn is_active(bus: &Connection, unit: &OwnedObjectPath) -> zbus::Result<bool> {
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
    Ok(String::try_from(value)? == *"active")
}

/// The target came up: this boot's restore, only once. The same moment as the legacy unit: the
/// file is read here, and the shadow startup decision delays nothing in active mode.
async fn handle(env: &DiscordEnv, core: &Rc<RefCell<Core>>) {
    if !mark_restore_handled(core) {
        return;
    }
    let env = env.clone();
    tokio::task::spawn_local(async move {
        let mut sink = LogSink;
        discord::restore(&env, &RestoreTiming::default(), &mut sink).await;
    });
}

/// Marks the boot as handled if it was not already: returns whether it was marked now. The
/// daemon can restart mid-boot without the restore running again.
fn mark_restore_handled(core: &Rc<RefCell<Core>>) -> bool {
    let boot = state::boot_id();
    let module = {
        let core = core.borrow();
        let mut module = state::load(&core.state, &boot);
        if module.restore_handled {
            return false;
        }
        module.restore_handled = true;
        state::save(&core.state, &module);
        module
    };
    log(
        Priority::Info,
        MODULE,
        "restore.handled",
        &format!("the restore for boot {boot} was handled"),
    );
    module.restore_handled
}

/// The restore lines in the daemon's shared log.
struct LogSink;

impl LineSink for LogSink {
    fn line(&mut self, message: &str) {
        log(Priority::Info, MODULE, "discord-vc", message);
    }
}
