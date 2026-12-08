//! The game side of the session in the daemon: the decision comes from
//! `featheryone_session::game` (the `GameMonitor`, with the game-window set of the legacy
//! hypr-game-monitor), and from here come the actions (active mode only, through the executor)
//! and the shadow comparisons (kind `game`), each at the end of its deadline, with no periodic
//! polling. Each new window is re-examined while it is pending, because class, title and
//! contentType can arrive after the map.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use featheryone::log::{log, Priority};
use featheryone::monitors::{self, Role};
use featheryone::shadow::Comparison;
use featheryone_session::game::{
    self, Action, Closed, GameMonitor, COMPARE_SETTLE, PENDING, RECHECK, SETTLE, STOP_GRACE,
};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{notify_service, Core};

/// The clock wake-ups: they only exist while a window, a replay stop or a comparison is
/// pending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tick {
    /// A scan: decides the windows the decision has not seen yet.
    Scan,
    /// The end of the wait between scans of windows that are still pending.
    Recheck,
    /// The window's comparison deadline has arrived.
    CheckOpen(String),
    /// The no-game grace period is over: turn the replay off (active mode).
    Stop(u64),
    /// The grace period and deadline are over: check the end of the last game (shadow mode).
    CheckClose(u64),
}

/// Games in the daemon: feeds the `GameMonitor` with Hyprland events and does what the decision
/// says, according to the mode.
pub struct Watch {
    core: Rc<RefCell<Core>>,
    tx: mpsc::UnboundedSender<Tick>,
    monitor: GameMonitor,
    /// The request socket of the connected instance; `None` without Hyprland.
    requests: Option<PathBuf>,
    /// New windows awaiting a decision: how long each one stays under review.
    pending: HashMap<String, Instant>,
    /// A scan is already scheduled; anything new is decided in it.
    scan_scheduled: bool,
    /// The scan failed and has not succeeded yet: retries continue even with no pending
    /// window, like the legacy monitor.
    scan_retry: bool,
    /// Comparisons waiting for their deadline: window address, class for the message.
    open_checks: HashMap<String, String>,
    /// The pending stop and its token; a new game window cancels it.
    stop_token: Option<u64>,
    next_token: u64,
}

impl Watch {
    pub fn new(core: Rc<RefCell<Core>>, tx: mpsc::UnboundedSender<Tick>) -> Self {
        Self {
            core,
            tx,
            monitor: GameMonitor::new(),
            requests: None,
            pending: HashMap::new(),
            scan_scheduled: false,
            scan_retry: false,
            open_checks: HashMap::new(),
            stop_token: None,
            next_token: 0,
        }
    }

    /// (Re)connected to a Hyprland instance: windows from the previous instance no longer count.
    pub fn connected(&mut self, requests: PathBuf) {
        self.requests = Some(requests);
        self.monitor = GameMonitor::new();
        self.pending.clear();
        self.scan_scheduled = false;
        self.scan_retry = false;
        self.open_checks.clear();
        self.stop_token = None;
        self.schedule_scan();
    }

    /// A new window opened: it enters review, like in the legacy monitor.
    pub fn window_opened(&mut self, address: &str) {
        if self.requests.is_none() {
            return;
        }
        self.pending
            .insert(address.to_owned(), Instant::now() + PENDING);
        self.schedule_scan();
    }

    /// A window's title changed: the decision is redone while the window is under review, and the
    /// game name on the panel follows the title of a game window that is already placed.
    pub fn title_changed(&mut self, address: &str) {
        if self.pending.contains_key(address) || self.monitor.is_routed(address) {
            self.schedule_scan();
        }
    }

    /// A monitor was added: the monitors are queried again.
    pub fn monitor_added(&mut self) {
        self.schedule_scan();
    }

    /// A window closed: was it a game? The set may be left holding a window that no longer
    /// exists, so a scan follows, just as an opening brings one.
    pub async fn window_closed(&mut self, address: &str) {
        self.pending.remove(address);
        if let Some(class) = self.open_checks.remove(address) {
            self.core.borrow_mut().record_comparison(
                "game",
                Comparison::Undetermined(format!("window {class}: closed before the comparison")),
            );
        }
        match self.monitor.window_closed(address) {
            Closed::NotAGame => {}
            Closed::MoreGames => self.schedule_scan(),
            Closed::LastGame => {
                self.grace();
                self.schedule_scan();
            }
        }
    }

    /// The no-game grace period: when it ends, the replay is turned off (active mode) or the
    /// outcome is checked (shadow mode), provided the scan at that point finds no game window.
    fn grace(&mut self) {
        let token = self.next_token;
        self.next_token += 1;
        self.stop_token = Some(token);
        if self.core.borrow().shadow {
            // The legacy monitor stops the unit after its own grace period; the check waits for
            // the grace period too, so it does not report a difference in the middle of it.
            after(
                &self.tx,
                Tick::CheckClose(token),
                STOP_GRACE + COMPARE_SETTLE,
            );
        } else {
            after(&self.tx, Tick::Stop(token), STOP_GRACE);
        }
    }

    /// A clock wake-up; the ones that have gone stale (window closed, new game) are discarded
    /// by the state.
    pub async fn tick(&mut self, tick: Tick) {
        match tick {
            Tick::Scan => self.scan().await,
            Tick::Recheck => {
                self.prune();
                if !self.pending.is_empty() || self.scan_retry {
                    self.schedule_scan();
                }
            }
            Tick::CheckOpen(address) => self.check_open(&address).await,
            Tick::Stop(token) => {
                if self.stop_token != Some(token) {
                    return;
                }
                // The grace period is over: the scan right now decides, not the set the events
                // left behind.
                match self.decide().await {
                    Err(e) => {
                        log(
                            Priority::Warning,
                            "session",
                            "game.scan-failed",
                            &format!(
                                "could not list open windows: {e}; the stop waits for the scan"
                            ),
                        );
                        after(&self.tx, Tick::Stop(token), RECHECK);
                    }
                    Ok(still_games) => {
                        self.stop_token = None;
                        // The scan found a game and routed it again: the replay stays on.
                        if still_games {
                            return;
                        }
                        self.monitor.replay_stopped();
                        log(Priority::Info, "session", "replay.stop", "replay stopped");
                        if let Err(e) = self.execute(&Action::StopReplay).await {
                            log(
                                Priority::Warning,
                                "session",
                                "replay.stop-failed",
                                &format!("could not stop the replay: {e}"),
                            );
                        }
                        // Notices that were waiting for the game go out along with the stop request, even
                        // if it fails, like in the legacy monitor.
                        notify_service::flush(&self.core).await;
                    }
                }
            }
            Tick::CheckClose(token) => {
                if self.stop_token != Some(token) {
                    return;
                }
                match self.decide().await {
                    Err(e) => {
                        log(
                            Priority::Warning,
                            "session",
                            "game.scan-failed",
                            &format!(
                                "could not list open windows: {e}; the check waits for the scan"
                            ),
                        );
                        after(&self.tx, Tick::CheckClose(token), RECHECK);
                    }
                    Ok(still_games) => {
                        self.stop_token = None;
                        // The scan found a game and routed it again: the legacy replay is right.
                        if still_games {
                            return;
                        }
                        self.monitor.replay_stopped();
                        let comparison = {
                            let core = self.core.borrow();
                            let unit = &core.manifest.notify.game_unit;
                            match core.game {
                                Some(false) => Comparison::Clean,
                                Some(true) => Comparison::Differs(format!(
                                    "unit {unit} is still active after the last game ended"
                                )),
                                None => Comparison::Undetermined("no game unit state".into()),
                            }
                        };
                        self.core.borrow_mut().record_comparison("game", comparison);
                    }
                }
            }
        }
    }

    /// Windows whose review deadline has passed: the decision does not return to them.
    fn prune(&mut self) {
        let now = Instant::now();
        self.pending.retain(|_, until| *until > now);
    }

    /// Schedules a scan: only one at a time, anything new is decided in it.
    fn schedule_scan(&mut self) {
        if self.scan_scheduled {
            return;
        }
        self.scan_scheduled = true;
        after(&self.tx, Tick::Scan, SETTLE);
    }

    /// The scan decides the pending windows (and the ones the decision has not seen yet). A failed
    /// query flags a retry; a routed window leaves review, one whose dispatch failed stays in it.
    async fn scan(&mut self) {
        self.scan_scheduled = false;
        self.prune();
        if self.requests.is_none() {
            return;
        }
        match self.decide().await {
            Ok(_) => {
                self.scan_retry = false;
                if !self.pending.is_empty() {
                    after(&self.tx, Tick::Recheck, RECHECK);
                }
            }
            Err(e) => {
                log(
                    Priority::Warning,
                    "session",
                    "game.scan-failed",
                    &format!("could not list open windows: {e}; trying again"),
                );
                self.scan_retry = true;
                after(&self.tx, Tick::Recheck, RECHECK);
            }
        }
    }

    /// The scan right now: queries the windows, prunes the set down to the ones that really
    /// exist and routes whatever the decision says; the return value tells whether a game window
    /// remains. A scan that ends with an empty set schedules the stop, like the legacy monitor;
    /// one that finds a game cancels the pending stop.
    async fn decide(&mut self) -> Result<bool, String> {
        let requests = self.requests.clone().ok_or("no Hyprland")?;
        let (clients, monitors) = snapshot(&requests).await?;
        let config = self.core.borrow().manifest.monitors.clone();
        let had_games = self.monitor.has_games();
        let actions = self.monitor.scan(&clients, &monitors, &config);
        self.publish_game_name(&clients);
        for action in actions {
            let routed = if let Action::Route { address, .. } = &action {
                Some(address.clone())
            } else {
                None
            };
            if self.apply(action).await {
                if let Some(address) = routed {
                    self.pending.remove(&address);
                }
            } else if let Some(address) = routed {
                self.monitor.unroute(&address);
            }
        }
        if self.monitor.has_games() {
            self.stop_token = None;
        } else if had_games && self.stop_token.is_none() {
            self.grace();
        }
        Ok(self.monitor.has_games())
    }

    /// The open game's name for the tablet panel, taken from the game window's title (which can
    /// change after the map, like TF2's); without a game window, `None`.
    fn publish_game_name(&self, clients: &[Value]) {
        let core = self.core.borrow();
        let Some(panel) = &core.panel else { return };
        let name = if self.monitor.has_games() {
            crate::panel::game_name(clients, |address| self.monitor.is_routed(address))
        } else {
            None
        };
        panel.set_game(name.as_deref());
    }

    /// What the decision says: in active mode it executes, in shadow mode it only schedules the
    /// comparison. The return value tells whether the window ended up routed.
    async fn apply(&mut self, action: Action) -> bool {
        match &action {
            Action::Route {
                address,
                class,
                monitor,
                ..
            } => {
                if self.core.borrow().shadow {
                    self.open_checks.insert(address.clone(), class.clone());
                    after(&self.tx, Tick::CheckOpen(address.clone()), COMPARE_SETTLE);
                    return true;
                }
                log(
                    Priority::Info,
                    "session",
                    "game.routed",
                    &format!("game window {class}: on monitor {monitor}"),
                );
                match self.execute(&action).await {
                    Ok(()) => true,
                    Err(e) => {
                        log(
                            Priority::Warning,
                            "session",
                            "game.route-failed",
                            &format!("game window {class} was left out of place: {e}"),
                        );
                        false
                    }
                }
            }
            Action::StartReplay => {
                if !self.core.borrow().shadow {
                    log(Priority::Info, "session", "replay.start", "replay started");
                    if let Err(e) = self.execute(&action).await {
                        log(
                            Priority::Warning,
                            "session",
                            "replay.start-failed",
                            &format!("could not start the replay: {e}"),
                        );
                    }
                }
                true
            }
            // The stop is requested at the end of the grace period, not by a decision.
            Action::StopReplay => true,
        }
    }

    /// The comparison deadline for the window the decision called a game.
    async fn check_open(&mut self, address: &str) {
        let Some(class) = self.open_checks.remove(address) else {
            return;
        };
        let (game, unit) = {
            let core = self.core.borrow();
            (core.game, core.manifest.notify.game_unit.clone())
        };
        let comparison = match game {
            None => Comparison::Undetermined("no game unit state".into()),
            Some(false) => {
                Comparison::Differs(format!("window {class}: unit {unit} is not active"))
            }
            Some(true) => self.on_main(&self.requests, address, &class).await,
        };
        self.core.borrow_mut().record_comparison("game", comparison);
    }

    /// Is the window on the main monitor? A single query to Hyprland, at the comparison deadline.
    async fn on_main(&self, requests: &Option<PathBuf>, address: &str, class: &str) -> Comparison {
        let Some(requests) = requests else {
            return Comparison::Undetermined("no Hyprland at comparison time".into());
        };
        let (clients, monitors) = match snapshot(requests).await {
            Ok(found) => found,
            Err(_) => {
                return Comparison::Undetermined(
                    "no answer from Hyprland at comparison time".into(),
                )
            }
        };
        let config = self.core.borrow().manifest.monitors.clone();
        let Some(main) = monitors::find(&monitors, Role::Main, &config) else {
            return Comparison::Undetermined("no main monitor in Hyprland".into());
        };
        let Some(client) = clients
            .iter()
            .find(|c| c["address"].as_str() == Some(address))
        else {
            return Comparison::Undetermined("the window closed before the comparison".into());
        };
        if client["monitor"].as_i64() == main["id"].as_i64() {
            return Comparison::Clean;
        }
        let elsewhere = client["monitor"]
            .as_i64()
            .and_then(|id| monitors.iter().find(|m| m["id"].as_i64() == Some(id)))
            .and_then(|m| m["name"].as_str())
            .unwrap_or("unknown");
        Comparison::Differs(format!(
            "window {class}: on monitor {elsewhere} instead of the main one"
        ))
    }

    /// Runs the action through the session executor, with the current request socket and bus.
    async fn execute(&self, action: &Action) -> Result<(), String> {
        let Some(requests) = self.requests.clone() else {
            return Err("no Hyprland".into());
        };
        let Some(bus) = self.core.borrow().bus.clone() else {
            return Err("no session D-Bus".into());
        };
        let unit = self.core.borrow().manifest.notify.game_unit.clone();
        game::Executor::new(requests, bus, unit).run(action).await
    }
}

/// A wake-up after `delay`; the task ends by itself once delivered.
fn after(tx: &mpsc::UnboundedSender<Tick>, tick: Tick, delay: Duration) {
    let tx = tx.clone();
    tokio::task::spawn_local(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(tick);
    });
}

/// The current windows and monitors, via the request socket.
async fn snapshot(requests: &Path) -> Result<(Vec<Value>, Vec<Value>), String> {
    let clients = featheryone::hypr::ask(requests, "j/clients").await?;
    let clients: Vec<Value> =
        serde_json::from_str(&clients).map_err(|e| format!("j/clients: {e}"))?;
    let monitors = featheryone::hypr::ask(requests, "j/monitors").await?;
    let monitors: Vec<Value> =
        serde_json::from_str(&monitors).map_err(|e| format!("j/monitors: {e}"))?;
    Ok((clients, monitors))
}
