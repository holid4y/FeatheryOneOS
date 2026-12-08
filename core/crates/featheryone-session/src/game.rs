//! The games part of the session: the decision for each window (is it a game? does it go to the
//! main monitor? does the replay start?) follows the steps of `hypr-game-monitor`, and the
//! executor only acts in active mode, with the same dispatches and the same unit.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use featheryone::games;
use featheryone::hypr::ask;
use featheryone::manifest::Monitors;
use featheryone::monitors::{self, Role};

/// The tag that the Hyprland rules recognise as a game window.
pub const GAME_TAG: &str = "+pc-game";
/// Medal-style replay: it only stops after this long without a game, so switching launchers or
/// reopening the game does not reset the buffer.
pub const STOP_GRACE: Duration = Duration::from_secs(20);
/// Lets the compositor finish mapping the window before it is queried.
pub const SETTLE: Duration = Duration::from_millis(80);
/// How long a new window keeps being re-checked: class, title and contentType can arrive after
/// the map (TF2's "Loader Authentication").
pub const PENDING: Duration = Duration::from_secs(15);
/// How often a pending window is re-checked.
pub const RECHECK: Duration = Duration::from_secs(2);
/// Time allowed for the shadow comparison after the decision about the window.
pub const COMPARE_SETTLE: Duration = Duration::from_secs(5);

/// What the core does with a game window (active mode only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Move the window to the main monitor, focus it and tag it.
    Route {
        address: String,
        class: String,
        /// Name of the target monitor, for the log.
        monitor: String,
        /// Active workspace of the main monitor; `None` when the window is already on it.
        move_to: Option<i64>,
    },
    StartReplay,
    StopReplay,
}

/// What closing a window means for the set of games.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// It was the last game window in the set: the replay stops after the grace period.
    LastGame,
    /// It was a game and others remain in the set: the replay stays on, and the scan prunes what no longer exists.
    MoreGames,
    /// It was not a game window.
    NotAGame,
}

/// The game decision: the open game windows (the `routed` set of hypr-game-monitor) and whether
/// the replay is on because of them.
#[derive(Debug, Default)]
pub struct GameMonitor {
    routed: HashSet<String>,
    replay_on: bool,
}

impl GameMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Initial scan: games that were already open when the service starts go to the main
    /// monitor, and the replay starts if any remain.
    pub fn scan(
        &mut self,
        clients: &[Value],
        monitors: &[Value],
        config: &Monitors,
    ) -> Vec<Action> {
        let open: HashSet<&str> = clients
            .iter()
            .filter_map(|c| c["address"].as_str())
            .collect();
        self.routed.retain(|a| open.contains(a.as_str()));
        let mut actions = Vec::new();
        for client in clients {
            if let Some(action) = self.route(client, monitors, config) {
                actions.push(action);
            }
        }
        self.start_replay_once(&mut actions);
        actions
    }

    /// A new window: moves it to the main monitor and applies the tag; the replay starts on the first game.
    pub fn window_opened(
        &mut self,
        client: &Value,
        monitors: &[Value],
        config: &Monitors,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(action) = self.route(client, monitors, config) {
            actions.push(action);
            self.start_replay_once(&mut actions);
        }
        actions
    }

    /// The window closed: was it a game, and was it the last one?
    pub fn window_closed(&mut self, address: &str) -> Closed {
        if !self.routed.remove(address) {
            return Closed::NotAGame;
        }
        if self.routed.is_empty() {
            Closed::LastGame
        } else {
            Closed::MoreGames
        }
    }

    /// Is this window in the set of games?
    pub fn is_routed(&self, address: &str) -> bool {
        self.routed.contains(address)
    }

    /// Is there a game window in the set?
    pub fn has_games(&self) -> bool {
        !self.routed.is_empty()
    }

    /// The dispatch failed: the window becomes a candidate again on the next scan, as in the
    /// shell monitor, which only marks it after moving.
    pub fn unroute(&mut self, address: &str) {
        self.routed.remove(address);
    }

    /// The replay stopped: the grace period passed with no new game.
    pub fn replay_stopped(&mut self) {
        self.replay_on = false;
    }

    /// The same per-window decision as `route` in hypr-game-monitor: a game not seen yet gets
    /// the tag, and the move with focus follows if it is not on the main monitor. `None` when
    /// it is not a game, was already routed, the address is not usable in Lua or the main
    /// monitor is missing.
    fn route(&mut self, client: &Value, monitors: &[Value], config: &Monitors) -> Option<Action> {
        let address = client["address"].as_str()?;
        if self.routed.contains(address) {
            return None;
        }
        if !games::is_game(client, |pid| {
            std::fs::read(format!("/proc/{pid}/environ")).ok()
        }) {
            return None;
        }
        if !valid_address(address) {
            return None;
        }
        let main = monitors::find(monitors, Role::Main, config)?;
        let move_to = (client["monitor"].as_i64() != main["id"].as_i64())
            .then(|| main["activeWorkspace"]["id"].as_i64())
            .flatten();
        self.routed.insert(address.to_owned());
        Some(Action::Route {
            address: address.to_owned(),
            class: client["class"].as_str().unwrap_or_default().to_owned(),
            monitor: main["name"].as_str().unwrap_or_default().to_owned(),
            move_to,
        })
    }

    /// The replay starts once, when a game window first appears.
    fn start_replay_once(&mut self, actions: &mut Vec<Action>) {
        if !self.routed.is_empty() && !self.replay_on {
            self.replay_on = true;
            actions.push(Action::StartReplay);
        }
    }
}

/// The address comes from Hyprland (0x + hexadecimal) and goes into Lua: no free text.
fn valid_address(address: &str) -> bool {
    address
        .strip_prefix("0x")
        .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The game actions: the same dispatches as hypr-game-monitor through the request socket, and
/// the replay unit through the user systemd D-Bus, without spawning a process.
pub struct Executor {
    requests: PathBuf,
    bus: zbus::Connection,
    unit: String,
}

impl Executor {
    pub fn new(requests: PathBuf, bus: zbus::Connection, unit: String) -> Self {
        Self {
            requests,
            bus,
            unit,
        }
    }

    pub async fn run(&self, action: &Action) -> Result<(), String> {
        match action {
            Action::Route {
                address,
                move_to: Some(workspace),
                ..
            } => {
                self.dispatch(&format!(
                    "hl.dsp.window.move({{workspace=\"{workspace}\", window=\"address:{address}\", follow=false}})"
                ))
                .await?;
                self.dispatch(&format!("hl.dsp.focus({{window=\"address:{address}\"}})"))
                    .await?;
                self.dispatch(&format!(
                    "hl.dsp.window.tag({{tag=\"{GAME_TAG}\", window=\"address:{address}\"}})"
                ))
                .await
            }
            Action::Route { address, .. } => {
                self.dispatch(&format!(
                    "hl.dsp.window.tag({{tag=\"{GAME_TAG}\", window=\"address:{address}\"}})"
                ))
                .await
            }
            Action::StartReplay => self.unit("StartUnit").await,
            Action::StopReplay => self.unit("StopUnit").await,
        }
    }

    /// An `eval hl.dispatch(...)`: Hyprland answers `ok` or the error.
    async fn dispatch(&self, lua: &str) -> Result<(), String> {
        let reply = ask(&self.requests, &format!("eval hl.dispatch({lua})")).await?;
        match reply.trim() {
            "ok" => Ok(()),
            other => Err(format!("{lua}: {other}")),
        }
    }

    /// Starts or stops the replay unit, like `systemctl --user --no-block`.
    async fn unit(&self, member: &str) -> Result<(), String> {
        self.bus
            .call_method(
                Some("org.freedesktop.systemd1"),
                "/org/freedesktop/systemd1",
                Some("org.freedesktop.systemd1.Manager"),
                member,
                &(self.unit.as_str(), "replace"),
            )
            .await
            .map(|_| ())
            .map_err(|e| format!("{member} {}: {e}", self.unit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};

    fn config() -> Monitors {
        Monitors::default()
    }

    fn monitors() -> Vec<Value> {
        vec![
            json!({
                "id": 0, "name": "DP-2", "model": "MainDisplay-144",
                "description": "Monitor Co MainDisplay-144",
                "refreshRate": 143.98, "width": 1920, "height": 1080,
                "activeWorkspace": {"id": 1, "name": "1"},
            }),
            json!({
                "id": 1, "name": "HDMI-A-1", "model": "TopTV-60",
                "description": "Display Co TopTV-60",
                "refreshRate": 60.0, "width": 1920, "height": 1080,
                "activeWorkspace": {"id": 2, "name": "2"},
            }),
        ]
    }

    fn game_client(address: &str, monitor: i64) -> Value {
        json!({
            "address": address, "class": "steam_app_1172470", "title": "ARC Raiders",
            "mapped": true, "monitor": monitor, "pid": 4242,
        })
    }

    fn route_of(actions: &[Action]) -> &Action {
        actions
            .iter()
            .find(|a| matches!(a, Action::Route { .. }))
            .expect("no routing action")
    }

    #[test]
    fn the_startup_scan_routes_a_game_to_the_main_monitor_and_starts_the_replay() {
        let mut monitor = GameMonitor::new();
        let actions = monitor.scan(&[game_client("0x55", 1)], &monitors(), &config());
        assert_eq!(
            route_of(&actions),
            &Action::Route {
                address: "0x55".into(),
                class: "steam_app_1172470".into(),
                monitor: "DP-2".into(),
                move_to: Some(1),
            }
        );
        assert_eq!(actions[actions.len() - 1], Action::StartReplay);
    }

    #[test]
    fn a_window_already_on_the_main_monitor_only_gets_the_tag() {
        let mut monitor = GameMonitor::new();
        let actions = monitor.window_opened(&game_client("0x66", 0), &monitors(), &config());
        assert_eq!(
            route_of(&actions),
            &Action::Route {
                address: "0x66".into(),
                class: "steam_app_1172470".into(),
                monitor: "DP-2".into(),
                move_to: None,
            }
        );
    }

    #[test]
    fn the_second_game_does_not_start_the_replay_again() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        let actions = monitor.window_opened(&game_client("0x77", 1), &monitors(), &config());
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert!(matches!(actions[0], Action::Route { .. }));
    }

    #[test]
    fn launchers_and_non_games_produce_no_action() {
        let mut monitor = GameMonitor::new();
        let steam = json!({"address": "0x11", "class": "steam", "mapped": true, "monitor": 1});
        let loader = json!({
            "address": "0x22", "class": "steam_app_440", "title": "Loader Authentication",
            "mapped": true, "monitor": 1,
        });
        let unmapped = json!({"address": "0x33", "class": "steam_app_730", "mapped": false});
        assert!(monitor
            .window_opened(&steam, &monitors(), &config())
            .is_empty());
        assert!(monitor
            .window_opened(&loader, &monitors(), &config())
            .is_empty());
        assert!(monitor
            .window_opened(&unmapped, &monitors(), &config())
            .is_empty());
    }

    #[test]
    fn an_unrouted_window_comes_back_for_the_next_scan() {
        let mut monitor = GameMonitor::new();
        let actions = monitor.scan(&[game_client("0x55", 1)], &monitors(), &config());
        assert_eq!(actions.len(), 2, "{actions:?}");
        monitor.unroute("0x55");
        // The next scan routes it again, without restarting the replay.
        let again = monitor.scan(&[game_client("0x55", 1)], &monitors(), &config());
        assert_eq!(
            route_of(&again),
            &Action::Route {
                address: "0x55".into(),
                class: "steam_app_1172470".into(),
                monitor: "DP-2".into(),
                move_to: Some(1),
            }
        );
        assert_eq!(again.len(), 1, "{again:?}");
    }

    fn child_with_game_env() -> Child {
        Command::new("/usr/bin/sleep")
            .env_clear()
            .env("HYPR_GAME", "1")
            .args(["30"])
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep")
    }

    #[test]
    fn the_process_environment_decides_when_the_class_does_not() {
        let mut child = child_with_game_env();
        let mut plain = Command::new("/usr/bin/sleep")
            .env_clear()
            .args(["30"])
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep");
        // Between fork and exec /proc still shows the test's environment: wait for HYPR_GAME.
        let has_game_env = |pid: u32| {
            std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
                env.windows(b"HYPR_GAME=1".len())
                    .any(|w| w == b"HYPR_GAME=1")
            })
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !has_game_env(child.id()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the child did not start with HYPR_GAME"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let game = json!({
            "address": "0x44", "class": "hl2_linux", "mapped": true, "monitor": 1,
            "pid": child.id(),
        });
        let tool = json!({
            "address": "0x45", "class": "hl2_linux", "mapped": true, "monitor": 1,
            "pid": plain.id(),
        });
        let mut monitor = GameMonitor::new();
        assert!(!monitor
            .window_opened(&game, &monitors(), &config())
            .is_empty());
        assert!(monitor
            .window_opened(&tool, &monitors(), &config())
            .is_empty());
        let _ = plain.kill();
        let _ = plain.wait();
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn the_scan_does_not_repeat_windows_it_already_routed() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        let actions = monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn windows_that_closed_since_the_last_scan_leave_the_routed_set() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        let actions = monitor.scan(&[game_client("0x77", 0)], &monitors(), &config());
        assert!(matches!(route_of(&actions), Action::Route { address, .. } if address == "0x77"));
        assert_eq!(monitor.window_closed("0x55"), Closed::NotAGame);
    }

    #[test]
    fn closing_the_last_game_window_is_the_stop_signal_and_a_new_game_restarts() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        assert!(monitor.has_games());
        assert_eq!(monitor.window_closed("0x66"), Closed::NotAGame);
        assert_eq!(monitor.window_closed("0x55"), Closed::LastGame);
        assert!(!monitor.has_games());
        monitor.replay_stopped();
        let actions = monitor.window_opened(&game_client("0x99", 1), &monitors(), &config());
        assert_eq!(actions[actions.len() - 1], Action::StartReplay);
    }

    #[test]
    fn is_routed_follows_the_windows_the_scan_took_and_the_ones_that_closed() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        assert!(monitor.is_routed("0x55"));
        assert!(!monitor.is_routed("0x66"));
        monitor.window_closed("0x55");
        assert!(!monitor.is_routed("0x55"));
    }

    #[test]
    fn closing_one_of_two_games_leaves_the_other_and_the_replay_on() {
        let mut monitor = GameMonitor::new();
        monitor.scan(
            &[game_client("0x55", 0), game_client("0x66", 0)],
            &monitors(),
            &config(),
        );
        assert_eq!(monitor.window_closed("0x55"), Closed::MoreGames);
        assert!(monitor.has_games());
        assert_eq!(monitor.window_closed("0x66"), Closed::LastGame);
        assert!(!monitor.has_games());
    }

    #[test]
    fn a_routed_window_opening_again_without_closing_does_nothing() {
        let mut monitor = GameMonitor::new();
        monitor.scan(&[game_client("0x55", 0)], &monitors(), &config());
        // The user may have moved the window after the first placement: it stays where it is.
        let actions = monitor.window_opened(&game_client("0x55", 1), &monitors(), &config());
        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn without_monitors_nothing_is_routed() {
        let mut monitor = GameMonitor::new();
        let actions = monitor.scan(&[game_client("0x55", 1)], &[], &config());
        assert!(actions.is_empty(), "{actions:?}");
    }

    #[test]
    fn an_address_that_is_not_hex_is_ignored() {
        let mut monitor = GameMonitor::new();
        let client = json!({
            "address": "0xzz; rm -rf", "class": "steam_app_1172470", "mapped": true, "monitor": 1,
        });
        assert!(monitor
            .window_opened(&client, &monitors(), &config())
            .is_empty());
    }

    /// Fake request socket: records what it received and answers `reply`.
    struct FakeRequests {
        seen: Arc<Mutex<Vec<String>>>,
        tasks: Vec<tokio::task::JoinHandle<()>>,
    }

    impl FakeRequests {
        fn start(dir: &Path, reply: &'static str) -> Self {
            let listener = tokio::net::UnixListener::bind(dir.join("socket.sock")).unwrap();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&seen);
            let task = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut request = String::new();
                    use tokio::io::AsyncReadExt;
                    if stream.read_to_string(&mut request).await.is_ok() {
                        recorded.lock().unwrap().push(request);
                        use tokio::io::AsyncWriteExt;
                        let _ = stream.write_all(reply.as_bytes()).await;
                    }
                }
            });
            Self {
                seen,
                tasks: vec![task],
            }
        }

        fn stop(self) -> Vec<String> {
            for task in self.tasks {
                task.abort();
            }
            self.seen.lock().unwrap().clone()
        }
    }

    struct FakeManager(Arc<Mutex<Vec<String>>>);

    #[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
    impl FakeManager {
        fn start_unit(
            &self,
            name: String,
            mode: String,
        ) -> zbus::fdo::Result<zbus::OwnedObjectPath> {
            self.0
                .lock()
                .unwrap()
                .push(format!("StartUnit {name} {mode}"));
            Ok(zbus::OwnedObjectPath::try_from("/job").unwrap())
        }

        fn stop_unit(
            &self,
            name: String,
            mode: String,
        ) -> zbus::fdo::Result<zbus::OwnedObjectPath> {
            self.0
                .lock()
                .unwrap()
                .push(format!("StopUnit {name} {mode}"));
            Ok(zbus::OwnedObjectPath::try_from("/job").unwrap())
        }
    }

    /// Private session D-Bus, the same as in the daemon tests.
    fn private_bus() -> (std::process::Child, String) {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.as_mut().unwrap()),
            &mut address,
        )
        .unwrap();
        (child, address.trim().to_owned())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn routing_dispatches_move_focus_and_tag_in_the_same_order() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeRequests::start(dir.path(), "ok");
        let (mut bus, address) = private_bus();
        let conn = zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .unwrap();
        let executor = Executor::new(
            dir.path().join("socket.sock"),
            conn,
            "gsr-replay.service".into(),
        );
        let action = Action::Route {
            address: "0x55".into(),
            class: "steam_app_1172470".into(),
            monitor: "DP-2".into(),
            move_to: Some(4),
        };
        executor.run(&action).await.unwrap();
        let seen = fake.stop();
        assert_eq!(
            seen,
            vec![
                "eval hl.dispatch(hl.dsp.window.move({workspace=\"4\", window=\"address:0x55\", follow=false}))",
                "eval hl.dispatch(hl.dsp.focus({window=\"address:0x55\"}))",
                "eval hl.dispatch(hl.dsp.window.tag({tag=\"+pc-game\", window=\"address:0x55\"}))",
            ]
        );
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_window_on_the_main_monitor_gets_only_the_tag() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeRequests::start(dir.path(), "ok");
        let (mut bus, address) = private_bus();
        let conn = zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .unwrap();
        let executor = Executor::new(
            dir.path().join("socket.sock"),
            conn,
            "gsr-replay.service".into(),
        );
        executor
            .run(&Action::Route {
                address: "0x66".into(),
                class: "gamescope".into(),
                monitor: "DP-2".into(),
                move_to: None,
            })
            .await
            .unwrap();
        let seen = fake.stop();
        assert_eq!(
            seen,
            vec![
                "eval hl.dispatch(hl.dsp.window.tag({tag=\"+pc-game\", window=\"address:0x66\"}))"
            ]
        );
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_replay_starts_and_stops_through_the_systemd_bus() {
        let (mut bus, address) = private_bus();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let systemd = zbus::connection::Builder::address(address.as_str())
            .name("org.freedesktop.systemd1")
            .serve_at("/org/freedesktop/systemd1", FakeManager(calls.clone()))
            .build()
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let conn = zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .unwrap();
        let executor = Executor::new(
            dir.path().join("socket.sock"),
            conn,
            "gsr-replay.service".into(),
        );
        executor.run(&Action::StartReplay).await.unwrap();
        executor.run(&Action::StopReplay).await.unwrap();
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                "StartUnit gsr-replay.service replace".to_owned(),
                "StopUnit gsr-replay.service replace".to_owned(),
            ]
        );
        drop(systemd);
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reply_other_than_ok_fails_the_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeRequests::start(dir.path(), "error here");
        let (mut bus, address) = private_bus();
        let conn = zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .unwrap();
        let executor = Executor::new(
            dir.path().join("socket.sock"),
            conn,
            "gsr-replay.service".into(),
        );
        let error = executor
            .run(&Action::Route {
                address: "0x66".into(),
                class: "gamescope".into(),
                monitor: "DP-2".into(),
                move_to: None,
            })
            .await
            .unwrap_err();
        assert!(error.contains("pc-game"), "{error}");
        assert!(error.contains("error here"), "{error}");
        fake.stop();
        let _ = bus.kill();
        let _ = bus.wait();
    }
}
