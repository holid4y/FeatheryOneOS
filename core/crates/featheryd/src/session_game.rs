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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tick {
    Scan,

    Recheck,

    CheckOpen(String),

    Stop(u64),

    CheckClose(u64),
}

pub struct Watch {
    core: Rc<RefCell<Core>>,
    tx: mpsc::UnboundedSender<Tick>,
    monitor: GameMonitor,

    requests: Option<PathBuf>,

    pending: HashMap<String, Instant>,

    scan_scheduled: bool,

    scan_retry: bool,

    open_checks: HashMap<String, String>,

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

    pub fn window_opened(&mut self, address: &str) {
        if self.requests.is_none() {
            return;
        }
        self.pending
            .insert(address.to_owned(), Instant::now() + PENDING);
        self.schedule_scan();
    }

    pub fn title_changed(&mut self, address: &str) {
        if self.pending.contains_key(address) {
            self.schedule_scan();
        }
    }

    pub fn monitor_added(&mut self) {
        self.schedule_scan();
    }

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

    fn grace(&mut self) {
        let token = self.next_token;
        self.next_token += 1;
        self.stop_token = Some(token);
        if self.core.borrow().shadow {
            after(
                &self.tx,
                Tick::CheckClose(token),
                STOP_GRACE + COMPARE_SETTLE,
            );
        } else {
            after(&self.tx, Tick::Stop(token), STOP_GRACE);
        }
    }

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

                match self.decide().await {
                    Err(e) => {
                        log(
                            Priority::Warning,
                            "session",
                            "game.scan-failed",
                            &format!("could not list open windows: {e}; the stop waits for the next scan"),
                        );
                        after(&self.tx, Tick::Stop(token), RECHECK);
                    }
                    Ok(still_games) => {
                        self.stop_token = None;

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
                                "could not list open windows: {e}; the check waits for the next scan"
                            ),
                        );
                        after(&self.tx, Tick::CheckClose(token), RECHECK);
                    }
                    Ok(still_games) => {
                        self.stop_token = None;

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
                                None => {
                                    Comparison::Undetermined("no state for the game unit".into())
                                }
                            }
                        };
                        self.core.borrow_mut().record_comparison("game", comparison);
                    }
                }
            }
        }
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.pending.retain(|_, until| *until > now);
    }

    fn schedule_scan(&mut self) {
        if self.scan_scheduled {
            return;
        }
        self.scan_scheduled = true;
        after(&self.tx, Tick::Scan, SETTLE);
    }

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

    async fn decide(&mut self) -> Result<bool, String> {
        let requests = self.requests.clone().ok_or("no Hyprland")?;
        let (clients, monitors) = snapshot(&requests).await?;
        let config = self.core.borrow().manifest.monitors.clone();
        let had_games = self.monitor.has_games();
        let actions = self.monitor.scan(&clients, &monitors, &config);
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
                            &format!("game window {class} ended up in the wrong place: {e}"),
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

            Action::StopReplay => true,
        }
    }

    async fn check_open(&mut self, address: &str) {
        let Some(class) = self.open_checks.remove(address) else {
            return;
        };
        let (game, unit) = {
            let core = self.core.borrow();
            (core.game, core.manifest.notify.game_unit.clone())
        };
        let comparison = match game {
            None => Comparison::Undetermined("no state for the game unit".into()),
            Some(false) => {
                Comparison::Differs(format!("window {class}: unit {unit} is not active"))
            }
            Some(true) => self.on_main(&self.requests, address, &class).await,
        };
        self.core.borrow_mut().record_comparison("game", comparison);
    }

    async fn on_main(&self, requests: &Option<PathBuf>, address: &str, class: &str) -> Comparison {
        let Some(requests) = requests else {
            return Comparison::Undetermined("no Hyprland during the comparison".into());
        };
        let (clients, monitors) = match snapshot(requests).await {
            Ok(found) => found,
            Err(_) => {
                return Comparison::Undetermined(
                    "no answer from Hyprland during the comparison".into(),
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

fn after(tx: &mpsc::UnboundedSender<Tick>, tick: Tick, delay: Duration) {
    let tx = tx.clone();
    tokio::task::spawn_local(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(tick);
    });
}

async fn snapshot(requests: &Path) -> Result<(Vec<Value>, Vec<Value>), String> {
    let clients = game::ask(requests, "j/clients").await?;
    let clients: Vec<Value> =
        serde_json::from_str(&clients).map_err(|e| format!("j/clients: {e}"))?;
    let monitors = game::ask(requests, "j/monitors").await?;
    let monitors: Vec<Value> =
        serde_json::from_str(&monitors).map_err(|e| format!("j/monitors: {e}"))?;
    Ok((clients, monitors))
}
