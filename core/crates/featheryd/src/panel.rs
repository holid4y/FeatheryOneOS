//! The tablet panel inside the daemon: connects the `featheryone-panel` crate to the session
//! sources (game, replay, notifications, palette, soundboard) and to the actions (media,
//! microphone, replay, soundboard, volume). It only runs in active mode: in shadow mode the legacy
//! pieces remain the only ones that act.
//!
//! The sources that cost something (media, volume, PC stats) live in the crate and only turn on
//! while a tablet is watching. The ones here are cheap and event-driven: `Core` signals when the
//! game and the replay change, the notification monitor hands over each notification and the
//! file watcher reports when the palette and the soundboard list changed.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use featheryone::launch_env::find_in_path;
use featheryone::log::{log, Priority};
use featheryone_panel::actions::{
    ActionError, ActionFuture, Actions, MediaAction, MicChange, WindowAction, WindowsFuture,
};
use featheryone_panel::adb::{self, PanelApp, SystemAdb, WatchConfig};
use featheryone_panel::admin::AdminAction;
use featheryone_panel::live::{self, LiveOptions};
use featheryone_panel::media::Mpris;
use featheryone_panel::server::{self, Context, ServerConfig};
use featheryone_panel::state::{Game, Hub, Replay};
use featheryone_panel::token::TokenStore;
use featheryone_panel::{audio, palette, soundboard};
use tokio::process::Command;
use zbus::Connection;

use crate::watch::{FileWatch, Watched};
use crate::Core;

const MODULE: &str = "panel";
/// Timeout for each program an action calls.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);
/// The game name on the panel: windows with a huge title do not fit on the tablet screen.
const MAX_GAME_NAME: usize = 120;

/// What the rest of the daemon sees of the panel: the shared state and the programs that the
/// sources and actions call.
#[derive(Clone)]
pub struct Panel {
    hub: Arc<Hub>,
    tools: Arc<Tools>,
}

struct Tools {
    pwsp_cli: PathBuf,
    scheme: PathBuf,
}

fn program(name: &str) -> PathBuf {
    find_in_path(Path::new(name)).unwrap_or_else(|| PathBuf::from(name))
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn home() -> PathBuf {
    env_path("HOME").unwrap_or_default()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Where PWSP keeps its slots: `$XDG_CONFIG_HOME/pwsp/hotkeys.json`.
fn pwsp_hotkeys() -> PathBuf {
    env_path("XDG_CONFIG_HOME")
        .unwrap_or_else(|| home().join(".config"))
        .join("pwsp/hotkeys.json")
}

/// The ADB server: the port `adb` itself uses (`ANDROID_ADB_SERVER_PORT`) or the default.
fn adb_server_port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(adb::DEFAULT_SERVER_PORT)
}

/// The files the panel watches: the Caelestia palette and the soundboard list.
pub fn watch_paths() -> [(PathBuf, Watched); 2] {
    [
        (scheme_path(), Watched::PanelPalette),
        (pwsp_hotkeys(), Watched::PanelSoundboard),
    ]
}

/// The local socket of the phone service (unit featheryone-link.socket).
fn link_socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        // SAFETY: getuid cannot fail and does not touch memory.
        .map_or_else(
            || PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })),
            PathBuf::from,
        )
        .join("featheryone-link.sock")
}

fn scheme_path() -> PathBuf {
    palette::scheme_path(env_path("XDG_STATE_HOME"), &home())
}

/// Registers the panel files with the watcher; a directory that does not exist is left out, like
/// the others.
pub fn watch_files(watch: &mut FileWatch<Watched>) {
    for (file, what) in watch_paths() {
        if let Err(e) = watch.add(&file, what) {
            log(
                Priority::Info,
                MODULE,
                "watch.skipped",
                &format!("not watching {}: {e}", file.display()),
            );
        }
    }
}

/// Starts the panel: loopback port, ADB, live sources and actions. `None` if it is disabled in
/// the manifest or the port did not open (the rest of the daemon carries on without it).
pub async fn start(core: &Rc<RefCell<Core>>, state_dir: &Path) -> Option<Panel> {
    let (settings, bus, game_unit) = {
        let c = core.borrow();
        (
            c.manifest.panel.clone(),
            c.bus.clone(),
            c.manifest.notify.game_unit.clone(),
        )
    };
    if !settings.enabled {
        log(
            Priority::Info,
            MODULE,
            "disabled",
            "panel disabled in the manifest",
        );
        return None;
    }
    let listener = match server::bind(settings.port, settings.lan).await {
        Ok(listener) => listener,
        Err(e) => {
            log(
                Priority::Warning,
                MODULE,
                "bind-failed",
                &format!("panel disabled: port {} did not open ({e})", settings.port),
            );
            return None;
        }
    };
    let devices = state_dir.join("panel/devices.json");
    let tokens = match TokenStore::open(&devices) {
        Ok(tokens) => tokens,
        Err(e) => {
            log(
                Priority::Warning,
                MODULE,
                "tokens.unreadable",
                &format!("{e}; devices will get a new token"),
            );
            TokenStore::empty(&devices)
        }
    };
    let tokens = Arc::new(Mutex::new(tokens));
    // The version counter starts from the current time: a tablet holding a version from before
    // a restart must not keep waiting for a state that already changed.
    let hub = Hub::new(unix_now());
    // The live sources' state only counts after the first read of each session.
    hub.set_live_ready(false);
    let tools = Arc::new(Tools {
        pwsp_cli: program("pwsp-cli"),
        scheme: scheme_path(),
    });
    let panel = Panel {
        hub: hub.clone(),
        tools: tools.clone(),
    };
    let hdd = core
        .borrow()
        .manifest
        .dual_boot
        .shared_disk()
        .map(Path::to_path_buf);
    let actions = Arc::new(SystemActions {
        admin: crate::panel_admin::Admin {
            hyprctl: program("hyprctl"),
            qs: program("qs"),
            systemctl: program("systemctl"),
            root: featheryone_health::root_client::Root::new(featheryone::root::root_socket()),
            hdd,
        },
        hub: hub.clone(),
        bus: bus.clone(),
        game_unit,
        mpris: tokio::sync::Mutex::new(Mpris::new()),
        wpctl: program("wpctl"),
        pw_dump: program("pw-dump"),
        pwsp_cli: tools.pwsp_cli.clone(),
    });
    let context = Context::new(
        hub.clone(),
        tokens.clone(),
        actions,
        ServerConfig {
            lan: settings.lan,
            link_socket: Some(link_socket()),
            ..ServerConfig::new(settings.rate_limit)
        },
    );
    if settings.lan {
        // Local network discovery: the tablet finds the PC when its IP changes.
        match tokio::net::UdpSocket::bind(("0.0.0.0", settings.port)).await {
            Ok(socket) => {
                let port = settings.port;
                tokio::task::spawn_local(async move {
                    let error = server::answer_discovery(socket, port).await;
                    log(
                        Priority::Warning,
                        MODULE,
                        "discovery-failed",
                        &format!("panel discovery stopped: {error}"),
                    );
                });
            }
            Err(e) => log(
                Priority::Warning,
                MODULE,
                "discovery-bind-failed",
                &format!("no network discovery (UDP {}): {e}", settings.port),
            ),
        }
    }
    tokio::task::spawn_local(async move {
        let error = server::serve(listener, context).await;
        log(
            Priority::Warning,
            MODULE,
            "accept-failed",
            &format!("the panel server stopped: {error}"),
        );
    });
    tokio::task::spawn_local(live::run(
        hub.clone(),
        bus,
        LiveOptions::system(program("pw-dump"), program("pactl"), program("wpctl")),
    ));
    let runner = Arc::new(SystemAdb {
        program: program("adb"),
        server_port: adb_server_port(),
    });
    tokio::task::spawn_local(adb::watch(
        runner,
        tokens,
        WatchConfig::new(
            adb_server_port(),
            PanelApp {
                package: settings.package.clone(),
                port: settings.port,
                lan_addresses: settings
                    .lan
                    .then(|| std::path::PathBuf::from("/proc/net/fib_trie")),
            },
        ),
    ));
    tokio::task::spawn_local(soundboard_follow(panel.clone()));
    panel.palette_changed();
    tokio::task::spawn_local(refresh_soundboard(panel.clone()));
    // The replay state the daemon already knew before the panel existed.
    panel.set_replay(core.borrow().game);
    log(
        Priority::Info,
        MODULE,
        "ready",
        &if settings.lan {
            format!(
                "panel on port {} (loopback and local network, with token)",
                settings.port
            )
        } else {
            format!("panel on 127.0.0.1:{}", settings.port)
        },
    );
    Some(panel)
}

impl Panel {
    /// The replay unit changed state (`None`: no way to know).
    pub fn set_replay(&self, state: Option<bool>) {
        self.hub
            .update(|s| s.replay = state.map(|active| Replay { active }));
    }

    /// The game open right now, by window title (or class, if the title is empty).
    pub fn set_game(&self, name: Option<&str>) {
        let name = name.map(|n| n.chars().take(MAX_GAME_NAME).collect::<String>());
        self.hub.update(|s| s.game = name.map(|name| Game { name }));
    }

    pub fn notification(&self, app: &str, summary: &str, body: &str) {
        self.hub.add_notification(app, summary, body, unix_now());
    }

    /// `scheme.json` changed: the new palette goes into the state (unreadable becomes `null`).
    pub fn palette_changed(&self) {
        let parsed = std::fs::read_to_string(&self.tools.scheme)
            .map_err(|e| e.to_string())
            .and_then(|text| palette::parse(&text));
        if let Err(e) = &parsed {
            log(
                Priority::Warning,
                MODULE,
                "palette.unreadable",
                &format!(
                    "panel palette unreadable ({}): {e}",
                    self.tools.scheme.display()
                ),
            );
        }
        self.hub.update(|s| s.palette = parsed.ok());
    }
}

/// The game name for the panel: the title and, without one, the class of the first game window.
pub fn game_name(
    clients: &[serde_json::Value],
    is_routed: impl Fn(&str) -> bool,
) -> Option<String> {
    clients
        .iter()
        .filter(|c| c["address"].as_str().is_some_and(&is_routed))
        .find_map(|c| {
            ["title", "class"]
                .iter()
                .find_map(|key| c[key].as_str().filter(|t| !t.is_empty()))
                .map(str::to_owned)
        })
}

/// The soundboard list from `pwsp-cli`; with PWSP not running, the list is empty.
pub async fn refresh_soundboard(panel: Panel) {
    let listed = run_tool(&panel.tools.pwsp_cli, &["get", "hotkeys"])
        .await
        .and_then(|out| soundboard::parse_hotkeys(&out));
    if let Err(e) = &listed {
        log(
            Priority::Info,
            MODULE,
            "soundboard.unavailable",
            &format!("no soundboard list: {e}"),
        );
    }
    panel
        .hub
        .update(|s| s.soundboard = listed.unwrap_or_default());
}

/// Rereads the list when a tablet arrives (PWSP may have started after the daemon).
async fn soundboard_follow(panel: Panel) {
    let mut interest = panel.hub.interest();
    let mut before = *interest.borrow_and_update();
    while interest.changed().await.is_ok() {
        let now = *interest.borrow_and_update();
        if before == 0 && now > 0 {
            refresh_soundboard(panel.clone()).await;
        }
        before = now;
    }
}

/// Runs a program and returns its output; an execution failure, a non-zero exit code and a
/// timeout all become the error text.
async fn run_tool(program: &Path, args: &[&str]) -> Result<String, String> {
    let name = program.file_name().map_or_else(
        || program.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TOOL_TIMEOUT, output)
        .await
        .map_err(|_| format!("{name} did not respond"))?
        .map_err(|e| format!("could not run {name}: {e}"))?;
    if !output.status.success() {
        return Err(format!("{name} exited with an error"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `pwsp-cli` answers `true : message` or `false : reason`, and exits with 0 in both cases.
fn pwsp_result(output: &str) -> Result<(), String> {
    match output.trim().split_once(" : ") {
        Some(("true", _)) => Ok(()),
        Some((_, reason)) => Err(reason.to_owned()),
        None => Err(format!("unknown reply from pwsp-cli: {}", output.trim())),
    }
}

struct SystemActions {
    admin: crate::panel_admin::Admin,
    hub: Arc<Hub>,
    bus: Option<Connection>,
    game_unit: String,
    mpris: tokio::sync::Mutex<Mpris>,
    wpctl: PathBuf,
    pw_dump: PathBuf,
    pwsp_cli: PathBuf,
}

impl SystemActions {
    async fn pwsp(&self, args: &[&str]) -> Result<(), ActionError> {
        let out = run_tool(&self.pwsp_cli, args)
            .await
            .map_err(ActionError::failed)?;
        pwsp_result(&out).map_err(|e| ActionError::failed(format!("The soundboard refused: {e}")))
    }

    /// Rereads PipeWire and puts into the state what the actions just changed, without waiting
    /// for the event.
    async fn republish_audio(&self) {
        if let Ok(dump) = audio::read_dump(&self.pw_dump).await {
            let mic = audio::read_mic(&self.wpctl, &dump).await;
            audio::publish(&self.hub, &dump, mic);
        }
    }
}

impl Actions for SystemActions {
    fn admin(&self, action: &'static AdminAction) -> ActionFuture<'_> {
        Box::pin(async move { self.admin.run(action).await })
    }

    fn windows(&self) -> WindowsFuture<'_> {
        Box::pin(async move { self.admin.windows().await })
    }

    fn window(&self, address: &str, action: WindowAction) -> ActionFuture<'_> {
        let address = address.to_owned();
        Box::pin(async move { self.admin.window(&address, action).await })
    }

    fn media(&self, action: MediaAction) -> ActionFuture<'_> {
        Box::pin(async move {
            let Some(bus) = &self.bus else {
                return Err(ActionError::failed(
                    "No session D-Bus to talk to the player.",
                ));
            };
            self.mpris.lock().await.control(bus, action).await
        })
    }

    /// The same `mic-toggle` as the hotkey, called as a process (argv[0] decides): the beep, the
    /// notification and the guard against double presses stay identical, and its children (beep,
    /// notification) do not become zombies inside the daemon.
    fn mic(&self, change: MicChange) -> ActionFuture<'_> {
        Box::pin(async move {
            let argument = match change {
                MicChange::Muted(true) => "mute",
                MicChange::Muted(false) => "unmute",
                MicChange::Toggle => "toggle",
            };
            let exe = std::env::current_exe().map_err(|e| {
                ActionError::failed(format!("Could not find its own executable: {e}"))
            })?;
            let status = Command::new(exe)
                .arg0("mic-toggle")
                .arg(argument)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status();
            let status = tokio::time::timeout(TOOL_TIMEOUT * 2, status)
                .await
                .map_err(|_| ActionError::failed("The microphone did not respond in time."))?
                .map_err(|e| ActionError::failed(format!("Could not run mic-toggle: {e}")))?;
            self.republish_audio().await;
            if status.success() {
                Ok(())
            } else {
                Err(ActionError::failed(
                    "The microphone did not change on every input.",
                ))
            }
        })
    }

    fn soundboard_play(&self, slot: &str) -> ActionFuture<'_> {
        let slot = slot.to_owned();
        Box::pin(async move { self.pwsp(&["action", "play-hotkey", &slot]).await })
    }

    fn soundboard_stop(&self) -> ActionFuture<'_> {
        Box::pin(async move { self.pwsp(&["action", "stop"]).await })
    }

    /// The same as F8, `systemctl --user kill -s USR1 --kill-whom=main gsr-replay`, through the
    /// systemd D-Bus API (`KillUnit`) instead of spawning another process.
    fn replay_save(&self) -> ActionFuture<'_> {
        Box::pin(async move {
            let Some(bus) = &self.bus else {
                return Err(ActionError::failed("No session D-Bus to talk to systemd."));
            };
            bus.call_method(
                Some(featheryone::systemd::SYSTEMD),
                featheryone::systemd::MANAGER_PATH,
                Some(featheryone::systemd::MANAGER),
                "KillUnit",
                &(self.game_unit.as_str(), "main", libc::SIGUSR1),
            )
            .await
            .map(|_| ())
            .map_err(|e| {
                ActionError::failed(format!("systemd refused the signal to the replay: {e}"))
            })
        })
    }

    /// `wpctl set-volume` (and `set-mute`) on each stream of the app that exists right now; the
    /// node id changes with every stream, so it comes from the current dump and not from the
    /// state.
    fn volume(&self, id: &str, volume: u32, muted: Option<bool>) -> ActionFuture<'_> {
        let id = id.to_owned();
        Box::pin(async move {
            let dump = audio::read_dump(&self.pw_dump)
                .await
                .map_err(ActionError::failed)?;
            let nodes = audio::nodes_of(&dump, &id);
            if nodes.is_empty() {
                return Err(ActionError::not_found(
                    "unknown-app",
                    "That app is not playing right now.",
                ));
            }
            let level = audio::wpctl_volume(volume);
            for node in nodes {
                let node = node.to_string();
                run_tool(&self.wpctl, &["set-volume", &node, &level])
                    .await
                    .map_err(ActionError::failed)?;
                if let Some(muted) = muted {
                    run_tool(
                        &self.wpctl,
                        &["set-mute", &node, if muted { "1" } else { "0" }],
                    )
                    .await
                    .map_err(ActionError::failed)?;
                }
            }
            self.republish_audio().await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_game_name_is_the_title_of_a_routed_window_or_its_class() {
        let clients = [
            json!({"address": "0x1", "title": "Browser", "class": "helium"}),
            json!({"address": "0x2", "title": "Team Fortress 2", "class": "tf_linux64"}),
            json!({"address": "0x3", "title": "", "class": "steam_app_1"}),
        ];
        assert_eq!(
            game_name(&clients, |a| a == "0x2").as_deref(),
            Some("Team Fortress 2")
        );
        assert_eq!(
            game_name(&clients, |a| a == "0x3").as_deref(),
            Some("steam_app_1")
        );
        assert_eq!(game_name(&clients, |a| a == "0x9"), None);
        assert_eq!(game_name(&[], |_| true), None);
    }

    #[test]
    fn pwsp_answers_are_true_or_false_with_a_message() {
        assert_eq!(pwsp_result("true : pong\n"), Ok(()));
        assert_eq!(
            pwsp_result("false : slot not found"),
            Err("slot not found".to_owned())
        );
        assert!(pwsp_result("").is_err());
        assert!(pwsp_result("garbage").is_err());
    }
}
