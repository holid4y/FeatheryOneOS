//! "Game open" = the manifest unit (`[notify] game_unit`, `gsr-replay.service`) being active,
//! the same criterion as `featheryone-notify`. The daemon subscribes to the unit's state changes
//! on the user D-Bus: it wakes up only when the state changes, never to poll.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use featheryone::log::{log, Priority};
use featheryone::shadow::Comparison;
use futures_util::StreamExt;
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

use crate::{notify_service, Core};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

fn is_open(active_state: &str) -> bool {
    matches!(active_state, "active" | "reloading" | "refreshing")
}

async fn active_state(conn: &Connection, unit: &OwnedObjectPath) -> zbus::Result<String> {
    let reply = conn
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

/// Follows the unit until the connection drops. The state goes to `core.game`; when the game
/// closes, whatever was waiting in the notification queue is flushed.
pub async fn watch(conn: Connection, unit_name: String, core: Rc<RefCell<Core>>) {
    if let Err(e) = follow(&conn, &unit_name, &core).await {
        log(
            Priority::Warning,
            "core",
            "game.unavailable",
            &format!("no game state ({unit_name}): {e}; notifications do not wait for a game"),
        );
    }
    let mut c = core.borrow_mut();
    c.game = None;
    c.sync_panel_replay();
}

async fn follow(conn: &Connection, unit_name: &str, core: &Rc<RefCell<Core>>) -> zbus::Result<()> {
    let reply = conn
        .call_method(
            Some(SYSTEMD),
            MANAGER_PATH,
            Some(MANAGER),
            "LoadUnit",
            &(unit_name,),
        )
        .await?;
    let unit: OwnedObjectPath = reply.body().deserialize()?;
    // systemd only emits unit signals to whoever subscribed.
    featheryone::systemd::subscribe(conn).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(PROPERTIES)
        .member("PropertiesChanged")
        .path(unit.as_str())
        .build()?;
    // Subscribe before the first read so a change in between is not missed.
    let mut changes = MessageStream::for_match_rule(rule, conn, None).await?;
    set_game(core, is_open(&active_state(conn, &unit).await?)).await;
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
                active_state(conn, &unit).await?
            }
            None => continue,
        };
        let open = is_open(&state);
        set_game(core, open).await;
        if core.borrow().shadow {
            let fresh = is_open(&active_state(conn, &unit).await?);
            let comparison = if fresh == open {
                Comparison::Clean
            } else {
                Comparison::Undetermined("the game state changed during the check".into())
            };
            core.borrow_mut().record_comparison("game", comparison);
        }
    }
    Ok(())
}

async fn set_game(core: &Rc<RefCell<Core>>, open: bool) {
    let closed_now = {
        let mut c = core.borrow_mut();
        let was_open = c.game == Some(true);
        if c.game.is_some_and(|known| known != open) {
            c.game_changed = Some(std::time::Instant::now());
        }
        c.game = Some(open);
        c.sync_panel_replay();
        was_open && !open
    };
    if closed_now {
        notify_service::flush(core).await;
    }
}
