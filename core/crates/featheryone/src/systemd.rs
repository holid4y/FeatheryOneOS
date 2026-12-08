//! The systemd manager on D-Bus, as the modules sharing one connection use it.

use zbus::Connection;

pub const SYSTEMD: &str = "org.freedesktop.systemd1";
pub const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
pub const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const ALREADY_SUBSCRIBED: &str = "org.freedesktop.systemd1.AlreadySubscribed";

/// Asks the manager for unit signals. The subscription belongs to the connection, and several
/// modules share one: only the first call is new, and systemd answers the others with
/// `AlreadySubscribed`, which counts as success.
pub async fn subscribe(conn: &Connection) -> zbus::Result<()> {
    let reply = conn
        .call_method(Some(SYSTEMD), MANAGER_PATH, Some(MANAGER), "Subscribe", &())
        .await;
    match reply {
        Ok(_) => Ok(()),
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == ALREADY_SUBSCRIBED => Ok(()),
        Err(e) => Err(e),
    }
}
