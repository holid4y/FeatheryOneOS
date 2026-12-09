//! featheryd: the single binary of the FeatheryOne core. The name in `argv[0]` picks the role:
//! `featheryd` is the session daemon (and `featheryd root` the root service, with the boot
//! stage under `featheryd root boot`), `feathery` is the CLI and any other name is a launcher
//! from the manifest.
//!
//! The daemon is a single-threaded event loop: the CLI and inter-module socket, a watcher on
//! the manifest directory, the game state over D-Bus and shutdown signals. When idle, it does
//! not wake up.
//!
//! By default it runs in shadow mode (decides and logs, does not act); `--active` makes it
//! act for real.

mod cli;
mod dual_boot;
mod game;
mod health;
mod hyprland;
mod integrity_daily;
mod integrity_shadow;
mod integrity_watch;
mod launch_watch;
mod monitor_layout;
mod notify_service;
mod notify_watch;
mod panel;
mod panel_admin;
mod root_shadow;
mod session_game;
mod session_tools;
mod shadow;
mod socket;
mod stream_audio;
mod watch;
mod windows;

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use featheryone::log::{log, Priority};
use featheryone::manifest::{self, Manifest, ManifestError};
use featheryone::notify::Notifier;
use featheryone::shadow::ShadowHistory;
use featheryone::state::StateDir;
use featheryone::status::Sources;
use futures_util::future::OptionFuture;
use notify_watch::QueueReader;
use tokio::signal::unix::{signal, SignalKind};
use tokio::time::{sleep, Sleep};
use watch::{FileWatch, Watched};

/// How long to wait after the last change to a status file before comparing: whoever writes
/// them tends to touch more than one file in a row.
const STATUS_SETTLE: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("missing environment variable {0}")]
    MissingEnv(&'static str),
    #[error("unknown argument: {0} (usage: featheryd [--active])")]
    BadArgument(String),
    #[error("already running (socket {})", .0.display())]
    AlreadyRunning(PathBuf),
    #[error("{what}: {source}")]
    Io {
        what: String,
        #[source]
        source: io::Error,
    },
}

impl DaemonError {
    pub fn io(what: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let what = what.into();
        move |source| DaemonError::Io { what, source }
    }
}

struct Options {
    manifest: PathBuf,
    socket: PathBuf,
    state: PathBuf,
    runtime: PathBuf,
    shadow: bool,
}

impl Options {
    fn from_env() -> Result<Self, DaemonError> {
        let var = |name: &'static str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let home = var("HOME").ok_or(DaemonError::MissingEnv("HOME"))?;
        let config = var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let runtime = var("XDG_RUNTIME_DIR").ok_or(DaemonError::MissingEnv("XDG_RUNTIME_DIR"))?;
        let state = var("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
        let mut shadow = true;
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--active" => shadow = false,
                _ => return Err(DaemonError::BadArgument(arg)),
            }
        }
        Ok(Self {
            manifest: config.join("featheryone").join("manifest.toml"),
            socket: featheryone::protocol::socket_path(&runtime),
            state: state.join("featheryone"),
            runtime,
            shadow,
        })
    }
}

/// What the daemon knows right now. Only the main loop and the watchers change it; connections
/// only read.
pub struct Core {
    pub manifest_path: PathBuf,
    pub manifest: Manifest,
    pub loaded: bool,
    pub error: Option<String>,
    pub notifier: Notifier,
    /// `None` while it cannot be known (no D-Bus, or no unit).
    pub game: Option<bool>,
    pub shadow: bool,
    pub bus: Option<zbus::Connection>,
    pub started: String,
    pub state: StateDir,
    pub shadow_history: ShadowHistory,
    /// The daily integrity check: when it ran, the findings and the attempts per rule.
    pub integrity_daily: featheryone_integrity::daily::DailyState,
    /// An icon reload in progress: new index events do not restart the wait.
    pub reload_running: bool,
    /// When the game state last changed.
    pub game_changed: Option<Instant>,
    pub notify_queue: QueueReader,
    /// The sound for each notification; only exists in active mode (in shadow mode the legacy
    /// script plays it).
    pub sounds: Option<featheryone_session::sounds::Sounds>,
    /// The health state: the 20 h window, the unclean shutdowns and the last round.
    pub health: featheryone_health::state::HealthState,
    /// When the last health round finished, so the 6 h timer counts from the latest one (CLI
    /// runs included).
    pub health_last_round: Option<Instant>,
    /// The notice decision of the last round of the legacy script, waiting for its notice.
    pub health_notice: Option<health::PendingNotice>,
    /// The stream audio bus thread, while `[stream] enabled`.
    pub stream: Option<featheryone_stream::graph::Handle>,
    pub stream_choices: std::collections::BTreeMap<String, featheryone::stream::Choice>,
    /// The tablet panel; only exists in active mode, with `[panel] enabled` and the port open.
    pub panel: Option<panel::Panel>,
}

impl Core {
    fn start(manifest_path: PathBuf, shadow: bool, state: StateDir, notify_queue: PathBuf) -> Self {
        let shadow_history = shadow::load_history(&state);
        let health_state = health::load_state(&state, shadow);
        let integrity_daily = integrity_daily::load(&state);
        let mut core = Self {
            manifest_path,
            manifest: Manifest::default(),
            loaded: false,
            error: None,
            notifier: Notifier::default(),
            game: None,
            shadow,
            bus: None,
            started: featheryone::status::local_naive(std::time::SystemTime::now()),
            state,
            shadow_history,
            integrity_daily,
            reload_running: false,
            game_changed: None,
            notify_queue: QueueReader::new(notify_queue),
            sounds: (!shadow).then(notification_sounds),
            health: health_state,
            health_last_round: None,
            health_notice: None,
            stream: None,
            stream_choices: Default::default(),
            panel: None,
        };
        core.stream_choices = stream_audio::load_choices(&core);
        core.reload();
        core
    }

    /// The game state (the replay unit) changed: the tablet panel sees the same value.
    pub fn sync_panel_replay(&self) {
        if let Some(panel) = &self.panel {
            panel.set_replay(self.game);
        }
    }

    /// A valid new version replaces the current one; an invalid one is refused and the current
    /// one stays.
    pub fn reload(&mut self) {
        match manifest::load(&self.manifest_path) {
            Ok(manifest) => {
                if self.loaded && manifest.notify.game_unit != self.manifest.notify.game_unit {
                    log(
                        Priority::Warning,
                        "core",
                        "manifest.game-unit-changed",
                        "the game unit changed in the manifest; takes effect after restarting featheryd",
                    );
                }
                if self.loaded && manifest.panel != self.manifest.panel {
                    log(
                        Priority::Warning,
                        "core",
                        "manifest.panel-changed",
                        "the [panel] section changed in the manifest; takes effect after restarting featheryd",
                    );
                }
                self.manifest = manifest;
                self.loaded = true;
                self.error = None;
                log(
                    Priority::Info,
                    "core",
                    "manifest.loaded",
                    &format!("manifest loaded: {}", self.manifest_path.display()),
                );
            }
            Err(ManifestError::Missing { .. }) if !self.loaded => {
                self.error = None;
            }
            Err(e) => {
                log(
                    Priority::Warning,
                    "core",
                    "manifest.refused",
                    &format!("manifest refused, the previous one stays: {e}"),
                );
                self.error = Some(e.to_string());
            }
        }
    }
}

/// The files that `feathery status` reads; when one changes, the status is compared with the
/// Python one.
fn watch_status_sources(watch: &mut FileWatch<Watched>) {
    let Some(src) = Sources::from_env() else {
        return;
    };
    let files = [
        src.home.join(".local/state/featheryone/backup.json"),
        src.home.join(".local/state/featheryone/home-backup.json"),
        src.home
            .join(".local/state/desktop-auto-update/pending.json"),
        src.home.join(".config/featheryone/settings.json"),
        src.snapshots.clone(),
    ];
    for file in &files {
        if let Err(e) = watch.add(file, Watched::StatusSource) {
            log(
                Priority::Info,
                "shadow",
                "watch.skipped",
                &format!("not watching {}: {e}", parent_of(file).display()),
            );
        }
    }
}

fn parent_of(file: &Path) -> &Path {
    file.parent().unwrap_or(file)
}

/// The `notif-sounds.conf` in HOME, as the legacy `notif-sound-daemon` reads it.
fn notification_sounds() -> featheryone_session::sounds::Sounds {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    featheryone_session::sounds::Sounds::new(home.join(".config/notif-sounds.conf"), home)
}

async fn run(options: Options) -> Result<(), DaemonError> {
    // The manifest watcher is created before the socket accepts connections: whoever connects
    // and writes right away does not miss the reload (listening before the watcher lost the
    // write in that window).
    let mut watch = FileWatch::new()?;
    if let Some(dir) = options.manifest.parent() {
        fs::create_dir_all(dir).map_err(DaemonError::io(format!("create {}", dir.display())))?;
    }
    watch
        .add(&options.manifest, Watched::Manifest)
        .map_err(DaemonError::io(format!(
            "watch {}",
            options.manifest.display()
        )))?;
    let listener = socket::bind(&options.socket)?;
    let core = Rc::new(RefCell::new(Core::start(
        options.manifest.clone(),
        options.shadow,
        StateDir::new(&options.state),
        options.state.join("notify-queue"),
    )));
    if options.shadow {
        watch_status_sources(&mut watch);
        fs::create_dir_all(&options.state).map_err(DaemonError::io(format!(
            "create {}",
            options.state.display()
        )))?;
        let queue = core.borrow().notify_queue.path().to_owned();
        watch
            .add(&queue, Watched::NotifyQueue)
            .map_err(DaemonError::io(format!("watch {}", queue.display())))?;
        // Every round of the legacy pc-health is compared: the findings in problems.json and, up
        // to 60 s later, the notice its featheryone-notify delivered.
        if let Some(problems) = health::script_problems() {
            if let Err(e) = watch.add(&problems, Watched::HealthProblems) {
                log(
                    Priority::Info,
                    "shadow",
                    "watch.skipped",
                    &format!("not watching {}: {e}", parent_of(&problems).display()),
                );
            }
        }
    }
    let mut status_due: Option<Pin<Box<Sleep>>> = None;
    let mut health_event_due: Option<Pin<Box<Sleep>>> = None;
    let mut health_notice_due: Option<Pin<Box<Sleep>>> = None;
    // The internal timer only exists in active mode; in shadow mode the legacy timer schedules
    // the rounds and the daemon only compares.
    let mut health_timer_due: Option<Pin<Box<Sleep>>> = (!options.shadow).then(|| {
        let since_last = {
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            core.borrow().health.last_run.map(|last| now - last)
        };
        Box::pin(sleep(health::first_round_delay(since_last)))
    });
    let mut reload_due: Option<Pin<Box<Sleep>>> = None;
    let integrity_paths = featheryone_integrity::rule::Paths::from_env();
    let mut integrity_watch = integrity_paths
        .as_ref()
        .and_then(|paths| integrity_watch::arm(&core, paths));
    let mut term = signal(SignalKind::terminate()).map_err(DaemonError::io("SIGTERM"))?;
    let mut int = signal(SignalKind::interrupt()).map_err(DaemonError::io("SIGINT"))?;
    match zbus::Connection::session().await {
        Ok(bus) => {
            let unit = core.borrow().manifest.notify.game_unit.clone();
            core.borrow_mut().bus = Some(bus.clone());
            tokio::task::spawn_local(game::watch(bus.clone(), unit, core.clone()));
            if options.shadow {
                // Shadow mode for the integrity pieces: every run of the legacy units compared
                // against the rules' plan.
                tokio::task::spawn_local(integrity_shadow::follow(bus.clone(), core.clone()));
            }
            // The Discord call resumes the moment the session target is reached, once per boot.
            tokio::task::spawn_local(dual_boot::follow(bus.clone(), core.clone()));
            // Shadow: compares notifications and the tray. Active: plays each notification's
            // sound.
            tokio::task::spawn_local(notify_watch::follow_bus(core.clone()));
            if !options.shadow {
                // In active mode the daemon is the tray watcher and the COSMIC apps bridge; in
                // shadow mode none of those names is requested.
                tokio::task::spawn_local(tray_serve(core.clone()));
                tokio::task::spawn_local(cosmic_serve(bus.clone()));
                tokio::task::spawn_local(bluetooth_serve(bus.clone()));
            }
        }
        Err(e) => log(
            Priority::Warning,
            "core",
            "dbus.unavailable",
            &format!("no session D-Bus ({e}): no notifications and no game state"),
        ),
    }
    if !options.shadow {
        let panel = panel::start(&core, &options.state).await;
        if panel.is_some() {
            panel::watch_files(&mut watch);
        }
        core.borrow_mut().panel = panel;
    }
    // Hyprland events feed the launcher shadow and the game decision, in both modes, over a
    // single connection.
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty());
    tokio::task::spawn_local(windows::follow(
        options.runtime.clone(),
        signature,
        core.clone(),
    ));
    // The daily integrity check: catches up at startup, then runs every 24 h.
    tokio::task::spawn_local(integrity_daily::daily_loop(core.clone()));
    if options.shadow {
        integrity_shadow::login(&core);
        tokio::task::spawn_local(root_shadow::follow(core.clone()));
    } else {
        // On load and at login, in active mode: checks everything and reapplies deviations.
        tokio::task::spawn_local(integrity_watch::sweep(core.clone()));
    }
    stream_audio::sync(&mut core.borrow_mut());
    let mode = if options.shadow { "shadow" } else { "active" };
    log(
        Priority::Info,
        "core",
        "ready",
        &format!("ready at {} ({mode} mode)", options.socket.display()),
    );
    let result = loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    tokio::task::spawn_local(socket::serve(stream, core.clone()));
                }
                Err(e) => log(
                    Priority::Warning,
                    "core",
                    "socket.accept-failed",
                    &format!("connection refused: {e}"),
                ),
            },
            changed = watch.next() => match changed {
                Ok(Watched::Manifest) => {
                    core.borrow_mut().reload();
                    stream_audio::sync(&mut core.borrow_mut());
                    // The rule watcher follows the new manifest.
                    integrity_watch = integrity_paths
                        .as_ref()
                        .and_then(|paths| integrity_watch::arm(&core, paths));
                    if !core.borrow().shadow {
                        tokio::task::spawn_local(integrity_watch::sweep(core.clone()));
                    }
                }
                Ok(Watched::NotifyQueue) => notify_watch::queue_changed(&core),
                Ok(Watched::PanelPalette) => {
                    if let Some(panel) = core.borrow().panel.clone() {
                        panel.palette_changed();
                    }
                }
                Ok(Watched::PanelSoundboard) => {
                    if let Some(panel) = core.borrow().panel.clone() {
                        tokio::task::spawn_local(panel::refresh_soundboard(panel));
                    }
                }
                Ok(Watched::StatusSource) => {
                    status_due = Some(Box::pin(sleep(STATUS_SETTLE)));
                }
                Ok(Watched::HealthProblems) => {
                    // The usual settling time before comparing; the notice window opens too.
                    health_event_due = Some(Box::pin(sleep(STATUS_SETTLE)));
                    health_notice_due = Some(Box::pin(sleep(health::NOTICE_WINDOW)));
                    core.borrow_mut().health_notice = Some(health::PendingNotice::new());
                }
                Err(e) => break Err(DaemonError::io("file watcher")(e)),
            },
            Some(()) = OptionFuture::from(status_due.as_mut()), if status_due.is_some() => {
                status_due = None;
                tokio::task::spawn_local(shadow::compare_status(core.clone()));
            },
            Some(()) = OptionFuture::from(health_event_due.as_mut()), if health_event_due.is_some() => {
                health_event_due = None;
                tokio::task::spawn_local(health::round(core.clone(), health::Trigger::ScriptRound));
            },
            Some(()) = OptionFuture::from(health_notice_due.as_mut()), if health_notice_due.is_some() => {
                health_notice_due = None;
                health::notice_window_passed(&core);
            },
            Some(()) = OptionFuture::from(health_timer_due.as_mut()), if health_timer_due.is_some() => {
                // A round that already ran (CLI included) pushes the next one to 6 h after it.
                let pushed = core
                    .borrow()
                    .health_last_round
                    .map(|at| at.elapsed())
                    .filter(|elapsed| *elapsed < health::ROUND_INTERVAL);
                match pushed {
                    Some(elapsed) => {
                        health_timer_due =
                            Some(Box::pin(sleep(health::ROUND_INTERVAL - elapsed)));
                    }
                    None => {
                        tokio::task::spawn_local(health::round(
                            core.clone(),
                            health::Trigger::Timer,
                        ));
                        health_timer_due = Some(Box::pin(sleep(health::ROUND_INTERVAL)));
                    }
                }
            }
            Some(()) = OptionFuture::from(reload_due.as_mut()), if reload_due.is_some() => {
                reload_due = None;
                if !core.borrow().reload_running {
                    core.borrow_mut().reload_running = true;
                    tokio::task::spawn_local(integrity_watch::reload_shell(core.clone()));
                }
            },
            token = async {
                match integrity_watch.as_mut() {
                    Some(watch) => watch.next().await.ok(),
                    None => std::future::pending().await,
                }
            }, if integrity_watch.is_some() => {
                if let Some(token) = token {
                    // In shadow mode the reload does not act (the legacy unit is what restarts
                    // the shell); the event only reaches `on_event`, which does nothing with
                    // it in shadow mode.
                    if integrity_watch::is_reload_rule(&core, token) && !core.borrow().shadow {
                        // Settling restarts: a dnf burst rewrites the index several times.
                        if !core.borrow().reload_running {
                            reload_due = Some(Box::pin(sleep(integrity_watch::RELOAD_SETTLE)));
                        }
                    } else {
                        integrity_watch::on_event(&core, token).await;
                    }
                }
            },
            _ = term.recv() => break Ok(()),
            _ = int.recv() => break Ok(()),
        }
    };
    // Tear down the PipeWire bus, panel and D-Bus connection explicitly before dropping local
    // tasks (which hold `Rc<RefCell<Core>>` clones and would otherwise delay `Drop`).
    {
        let mut c = core.borrow_mut();
        c.stream = None;
        c.panel = None;
        c.bus = None;
    }
    let _ = fs::remove_file(&options.socket);
    result
}

/// Bluetooth pairing in place of `blueman-applet`: registers with the system BlueZ and asks
/// through this session's notifications.
async fn bluetooth_serve(session: zbus::Connection) {
    let result = async {
        let system = zbus::Connection::system().await?;
        let kdialog = featheryone::launch_env::find_in_path(Path::new("kdialog"))
            .unwrap_or_else(|| "kdialog".into());
        featheryone_session::bluetooth::serve(
            &system,
            &session,
            featheryone_session::bluetooth::BluetoothOptions { kdialog },
        )
        .await
    }
    .await;
    if let Err(e) = result {
        log(
            Priority::Warning,
            "session",
            "bluetooth.failed",
            &format!("Bluetooth pairing did not start: {e}"),
        );
    }
}

/// The COSMIC apps bridge (live theme and "Show in folder"), in place of `cosmic-bridge`.
async fn cosmic_serve(bus: zbus::Connection) {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let dir = |var: &str, fallback: &str| {
        std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(fallback))
    };
    let program = |name: &str| {
        featheryone::launch_env::find_in_path(Path::new(name)).unwrap_or_else(|| name.into())
    };
    let options = featheryone_session::cosmic::CosmicOptions {
        config_home: dir("XDG_CONFIG_HOME", ".config"),
        state_home: dir("XDG_STATE_HOME", ".local/state"),
        systemd_run: program("systemd-run"),
        cosmic_files: program("cosmic-files"),
    };
    if let Err(e) = featheryone_session::cosmic::serve(&bus, options).await {
        log(
            Priority::Warning,
            "session",
            "cosmic.failed",
            &format!("the COSMIC bridge exited: {e}"),
        );
    }
}

/// The tray in active mode: serves `org.kde.StatusNotifierWatcher` on the session connection. In
/// shadow mode the legacy piece serves it and the daemon only compares.
async fn tray_serve(core: Rc<RefCell<Core>>) {
    let Some(bus) = core.borrow().bus.clone() else {
        return;
    };
    if let Err(e) = featheryone_session::tray::serve(bus).await {
        log(
            Priority::Warning,
            "session",
            "tray.failed",
            &format!("the tray exited: {e}"),
        );
    }
}

fn main() -> ExitCode {
    // The file name in argv[0] decides what runs: daemon, CLI or launcher.
    let mut argv = std::env::args();
    let invoked = argv
        .next()
        .and_then(|a| Some(std::path::Path::new(&a).file_name()?.to_str()?.to_owned()))
        .unwrap_or_default();
    let args: Vec<String> = argv.collect();
    match invoked.as_str() {
        "featheryd"
            if std::env::var_os(featheryone_session::replay::HOOK_ENV)
                .is_some_and(|hook| hook == featheryone_session::replay::SAVED_HOOK) =>
        {
            ExitCode::from(session_tools::replay_saved(&args))
        }
        "featheryd" => match args.first().map(String::as_str) {
            Some("root") => root(&args[1..]),
            _ => daemon(),
        },
        "feathery" | "" => cli::main(&args),
        "pc-health" => cli::pc_health(&args),
        name => session_tools::run(name, &args).unwrap_or_else(|| cli::launcher(name, &args)),
    }
}

/// `featheryd root [boot] [--active]`: the on-demand root service, or the boot stage. An
/// unknown argument is a usage error, as in the daemon.
fn root(args: &[String]) -> ExitCode {
    let mut shadow = true;
    let mut boot = false;
    for arg in args {
        match arg.as_str() {
            "boot" if !boot => boot = true,
            "--active" => shadow = false,
            other => {
                eprintln!("unknown argument: {other} (usage: featheryd root [boot] [--active])");
                return ExitCode::from(2);
            }
        }
    }
    if boot {
        featheryone_root::boot_main(shadow)
    } else {
        featheryone_root::service_main(shadow)
    }
}

/// The session daemon, invoked by its own name.
fn daemon() -> ExitCode {
    let outcome = Options::from_env().and_then(|options| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(DaemonError::io("runtime"))?;
        tokio::task::LocalSet::new().block_on(&runtime, run(options))
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(Priority::Error, "core", "fatal", &e.to_string());
            ExitCode::FAILURE
        }
    }
}
