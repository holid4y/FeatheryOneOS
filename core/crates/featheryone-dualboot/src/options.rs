//! Production environments: the manifest's `[dual_boot]` section gives the paths (defaults
//! apply when it is missing) and programs are looked up in PATH, as the original scripts did.

use std::path::{Path, PathBuf};

use featheryone::launch_env::find_in_path;
use featheryone::manifest::DualBoot;

pub use crate::discord::DiscordEnv;
use crate::os_switch::OsSwitchEnv;

/// The manifest's `[dual_boot]` section; with no manifest, or a rejected one, the defaults.
pub fn dual_boot_section() -> DualBoot {
    let path = manifest_path();
    featheryone::manifest::load(&path)
        .map(|manifest| manifest.dual_boot)
        .unwrap_or_default()
}

/// The production manifest (`$XDG_CONFIG_HOME/featheryone/manifest.toml`).
fn manifest_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_default()
        .join("featheryone")
        .join("manifest.toml")
}

/// The program found through PATH, as the script would; when not found, the bare name (the
/// error shows up when it is run, as in the script).
pub fn program(name: &str) -> PathBuf {
    find_in_path(Path::new(name)).unwrap_or_else(|| PathBuf::from(name))
}

/// The discord-vc environment with the section's paths.
pub fn discord_env(section: &DualBoot) -> DiscordEnv {
    DiscordEnv {
        state: section.hdd.join("OsSwitch/discord.json"),
        port: section.discord_devtools_port,
        systemd_run: program("systemd-run"),
        gtk_launch: program("gtk-launch"),
    }
}

/// The `os-switch-sync` environment with the section's paths: the system `sqlite3` (the
/// database is read-only), the link under `$HOME/.local/bin` and the `windows-export` deadline.
pub fn os_switch_sync_env(section: &DualBoot) -> crate::os_switch_sync::SyncEnv {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    let featheryone_link = home.join(".local/bin/featheryone-link");
    crate::os_switch_sync::SyncEnv {
        home,
        hdd: section.hdd.clone(),
        windows: section.windows_mount.clone(),
        windows_user: section.windows_user.clone(),
        sqlite3: PathBuf::from("/usr/bin/sqlite3"),
        featheryone_link,
        export_deadline: crate::os_switch_sync::EXPORT_DEADLINE,
    }
}

/// The `os-switch` environment: the armed file in the runtime dir, the daemon socket for
/// notifications, the root service socket and the built-in sync with the section's paths.
pub fn os_switch_env() -> OsSwitchEnv {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let daemon_socket = runtime
        .clone()
        .map(|dir| featheryone::protocol::socket_path(&dir));
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    OsSwitchEnv {
        armed: crate::os_switch::armed_path(runtime),
        daemon_socket,
        root_socket: featheryone::root::root_socket(),
        sync: os_switch_sync_env(&dual_boot_section()),
        discord_vc: home.join(".local/bin/discord-vc"),
        reboot_address: None,
    }
}
