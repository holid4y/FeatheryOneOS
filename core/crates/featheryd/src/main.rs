mod cli;
mod game;
mod hyprland;
mod launch_watch;
mod notify_service;
mod notify_watch;
mod root_shadow;
mod session_game;
mod session_tools;
mod shadow;
mod socket;
mod watch;
mod windows;

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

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

pub struct Core {
    pub manifest_path: PathBuf,
    pub manifest: Manifest,
    pub loaded: bool,
    pub error: Option<String>,
    pub notifier: Notifier,

    pub game: Option<bool>,
    pub shadow: bool,
    pub bus: Option<zbus::Connection>,
    pub started: String,
    pub state: StateDir,
    pub shadow_history: ShadowHistory,

    pub game_changed: Option<Instant>,
    pub notify_queue: QueueReader,

    pub sounds: Option<featheryone_session::sounds::Sounds>,
}

impl Core {
    fn start(manifest_path: PathBuf, shadow: bool, state: StateDir, notify_queue: PathBuf) -> Self {
        let shadow_history = shadow::load_history(&state);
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
            game_changed: None,
            notify_queue: QueueReader::new(notify_queue),
            sounds: (!shadow).then(notification_sounds),
        };
        core.reload();
        core
    }

    pub fn reload(&mut self) {
        match manifest::load(&self.manifest_path) {
            Ok(manifest) => {
                if self.loaded && manifest.notify.game_unit != self.manifest.notify.game_unit {
                    log(
                        Priority::Warning,
                        "core",
                        "manifest.game-unit-changed",
                        "the game unit changed in the manifest; takes effect after featheryd restarts",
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
                    &format!("manifest rejected, keeping the previous one: {e}"),
                );
                self.error = Some(e.to_string());
            }
        }
    }
}

fn watch_status_sources(watch: &mut FileWatch) {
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

fn notification_sounds() -> featheryone_session::sounds::Sounds {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    featheryone_session::sounds::Sounds::new(home.join(".config/notif-sounds.conf"), home)
}

async fn run(options: Options) -> Result<(), DaemonError> {
    let listener = socket::bind(&options.socket)?;
    let core = Rc::new(RefCell::new(Core::start(
        options.manifest.clone(),
        options.shadow,
        StateDir::new(&options.state),
        options.state.join("notify-queue"),
    )));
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
    }
    let mut status_due: Option<Pin<Box<Sleep>>> = None;
    let mut term = signal(SignalKind::terminate()).map_err(DaemonError::io("SIGTERM"))?;
    let mut int = signal(SignalKind::interrupt()).map_err(DaemonError::io("SIGINT"))?;
    match zbus::Connection::session().await {
        Ok(bus) => {
            let unit = core.borrow().manifest.notify.game_unit.clone();
            core.borrow_mut().bus = Some(bus.clone());
            tokio::task::spawn_local(game::watch(bus.clone(), unit, core.clone()));

            tokio::task::spawn_local(notify_watch::follow_bus(core.clone()));
            if !options.shadow {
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

    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty());
    tokio::task::spawn_local(windows::follow(
        options.runtime.clone(),
        signature,
        core.clone(),
    ));
    if options.shadow {
        tokio::task::spawn_local(root_shadow::follow(core.clone()));
    }
    let mode = if options.shadow { "shadow" } else { "active" };
    log(
        Priority::Info,
        "core",
        "ready",
        &format!("ready at {} (mode {mode})", options.socket.display()),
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
                Ok(Watched::Manifest) => core.borrow_mut().reload(),
                Ok(Watched::NotifyQueue) => notify_watch::queue_changed(&core),
                Ok(Watched::StatusSource) => {
                    status_due = Some(Box::pin(sleep(STATUS_SETTLE)));
                }
                Err(e) => break Err(DaemonError::io("file watcher")(e)),
            },
            Some(()) = OptionFuture::from(status_due.as_mut()), if status_due.is_some() => {
                status_due = None;
                tokio::task::spawn_local(shadow::compare_status(core.clone()));
            },
            _ = term.recv() => break Ok(()),
            _ = int.recv() => break Ok(()),
        }
    };
    let _ = fs::remove_file(&options.socket);
    result
}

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
    let mut argv = std::env::args();
    let invoked = argv
        .next()
        .and_then(|a| Some(std::path::Path::new(&a).file_name()?.to_str()?.to_owned()))
        .unwrap_or_default();
    let args: Vec<String> = argv.collect();
    match invoked.as_str() {
        "featheryd" => match args.first().map(String::as_str) {
            Some("root") => root(&args[1..]),
            _ => daemon(),
        },
        "feathery" | "" => cli::main(&args),
        name => session_tools::run(name, &args).unwrap_or_else(|| cli::launcher(name, &args)),
    }
}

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
