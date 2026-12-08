//! The panel's admin actions: a closed list (no free-form commands coming from the network).
//! This module only holds the catalog and the window parsing; `featheryd` executes the actions
//! through the [`crate::actions::Actions`] trait.

use serde::Serialize;
use serde_json::Value;

/// Where the action runs: in the user session or through FeatheryOne's root service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Runs {
    Session,
    Root,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AdminAction {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    /// Material Symbols icon name.
    pub icon: &'static str,
    /// Confirmation text; `None` runs immediately.
    pub confirm: Option<&'static str>,
    /// Paints the confirm button red.
    pub danger: bool,
    pub runs: Runs,
}

const fn action(
    id: &'static str,
    label: &'static str,
    group: &'static str,
    icon: &'static str,
    confirm: Option<&'static str>,
    danger: bool,
    runs: Runs,
) -> AdminAction {
    AdminAction {
        id,
        label,
        group,
        icon,
        confirm,
        danger,
        runs,
    }
}

pub const SESSION: &str = "Session";
pub const RESTART: &str = "Restart";
pub const SYSTEM: &str = "System (root)";

pub const CATALOG: &[AdminAction] = &[
    action(
        "lock",
        "Lock the screen",
        SESSION,
        "lock",
        None,
        false,
        Runs::Session,
    ),
    action(
        "dpms-off",
        "Turn off monitors",
        SESSION,
        "monitor",
        None,
        false,
        Runs::Session,
    ),
    action(
        "gamemode",
        "Game mode",
        SESSION,
        "bolt",
        None,
        false,
        Runs::Session,
    ),
    action(
        "workspace-next",
        "Next workspace",
        SESSION,
        "space_dashboard",
        None,
        false,
        Runs::Session,
    ),
    action(
        "hypr-reload",
        "Reload Hyprland",
        SESSION,
        "refresh",
        Some("Re-reads hyprland.lua. Open windows stay open."),
        false,
        Runs::Session,
    ),
    action(
        "restart-shell",
        "Caelestia",
        RESTART,
        "space_dashboard",
        Some("The bar, notifications and launcher disappear for a few seconds."),
        false,
        Runs::Session,
    ),
    action(
        "restart-audio",
        "Audio (PipeWire)",
        RESTART,
        "volume_up",
        Some("Sound cuts out for a few seconds and calls may drop."),
        true,
        Runs::Session,
    ),
    action(
        "restart-wallpaper",
        "Wallpaper (Waywallen)",
        RESTART,
        "wallpaper",
        Some("The wallpaper disappears for a few seconds."),
        false,
        Runs::Session,
    ),
    action(
        "restart-link",
        "Phone service",
        RESTART,
        "cable",
        None,
        false,
        Runs::Session,
    ),
    action(
        "restart-bluetooth",
        "Bluetooth",
        SYSTEM,
        "bluetooth",
        Some("Bluetooth headphones, controllers and keyboards disconnect and come back."),
        false,
        Runs::Root,
    ),
    action(
        "restart-network",
        "Network",
        SYSTEM,
        "wifi",
        Some("The PC loses network for a few seconds; the tablet reconnects on its own."),
        true,
        Runs::Root,
    ),
    action(
        "restart-tailscale",
        "Tailscale",
        SYSTEM,
        "vpn_lock",
        Some("The phone loses the PC for a few seconds."),
        false,
        Runs::Root,
    ),
    action(
        "hdd-fix",
        "Fix the HDD",
        SYSTEM,
        "hard_drive",
        Some("Runs ntfsfix on the HDD that failed to mount and mounts it again. Only acts if the HDD is unmounted."),
        true,
        Runs::Root,
    ),
    action(
        "journal-vacuum",
        "Clear old logs",
        SYSTEM,
        "cleaning_services",
        Some("Deletes system logs beyond 500 MB."),
        false,
        Runs::Root,
    ),
];

pub fn find(id: &str) -> Option<&'static AdminAction> {
    CATALOG.iter().find(|a| a.id == id)
}

/// An open window, to close or force-kill from the tablet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Window {
    pub address: String,
    pub title: String,
    pub class: String,
    pub pid: i64,
    pub workspace: i64,
}

/// The windows from `hyprctl -j clients` that have a class (skipping layers with no app).
pub fn windows(clients: &Value) -> Vec<Window> {
    clients
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let class = c["class"].as_str().filter(|s| !s.is_empty())?;
            Some(Window {
                address: c["address"].as_str()?.to_owned(),
                title: c["title"].as_str().unwrap_or_default().to_owned(),
                class: class.to_owned(),
                pid: c["pid"].as_i64().unwrap_or(-1),
                workspace: c["workspace"]["id"].as_i64().unwrap_or(0),
            })
        })
        .collect()
}

/// A Hyprland window address: `0x` followed by hex digits. Anything else is rejected before
/// reaching a dispatcher (an invalid selector acts on the ACTIVE window).
pub fn valid_address(address: &str) -> bool {
    address.strip_prefix("0x").is_some_and(|hex| {
        !hex.is_empty() && hex.len() <= 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_ids_are_unique_and_found() {
        for (i, a) in CATALOG.iter().enumerate() {
            assert!(
                CATALOG[i + 1..].iter().all(|b| b.id != a.id),
                "{} is duplicated",
                a.id
            );
            assert_eq!(find(a.id), Some(a));
        }
        assert!(find("rm -rf").is_none());
    }

    #[test]
    fn windows_keep_only_apps_with_class() {
        let list = windows(&json!([
            {"address": "0xa1", "title": "TF2", "class": "hl2_linux", "pid": 10,
             "workspace": {"id": 91}},
            {"address": "0xa2", "title": "", "class": "", "pid": 11, "workspace": {"id": 1}}
        ]));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].workspace, 91);
    }

    #[test]
    fn only_hex_addresses_pass() {
        assert!(valid_address("0x55d0c1e2f3a0"));
        assert!(!valid_address("0x"));
        assert!(!valid_address("activewindow"));
        assert!(!valid_address("0xzz"));
        assert!(!valid_address("0x12\")); os.exit()"));
    }
}
