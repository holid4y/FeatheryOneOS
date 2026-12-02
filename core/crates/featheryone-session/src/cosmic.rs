use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use futures_util::StreamExt;
use inotify::{Inotify, WatchDescriptor, WatchMask, Watches};
use tokio::sync::Mutex;
use zbus::names::OwnedWellKnownName;
use zbus::object_server::{ObjectServer, SignalEmitter};
use zbus::{fdo, OwnedObjectPath};

pub const NAME: &str = "com.system76.CosmicSettingsDaemon";
const PATH: &str = "/com/system76/CosmicSettingsDaemon";
const CONFIG_IFACE: &str = "com.system76.CosmicSettingsDaemon.Config";
const FM_NAME: &str = "org.freedesktop.FileManager1";
const FM_PATH: &str = "/org/freedesktop/FileManager1";

pub struct CosmicOptions {
    pub config_home: PathBuf,
    pub state_home: PathBuf,
    pub systemd_run: PathBuf,
    pub cosmic_files: PathBuf,
}

#[derive(Default)]
struct Registry {
    paths: HashMap<(bool, String, u64), OwnedObjectPath>,

    watched: HashMap<WatchDescriptor, (String, OwnedObjectPath)>,
}

struct Daemon {
    watches: Mutex<Watches>,
    reg: Arc<Mutex<Registry>>,
    opts: Arc<CosmicOptions>,
}

impl Daemon {
    async fn watch(
        &self,
        server: &ObjectServer,
        is_state: bool,
        id: String,
        version: u64,
    ) -> fdo::Result<(OwnedObjectPath, OwnedWellKnownName)> {
        let name =
            OwnedWellKnownName::try_from(NAME).map_err(|e| fdo::Error::Failed(e.to_string()))?;
        if id.is_empty() || id.contains('/') || id.starts_with('.') {
            return Err(fdo::Error::InvalidArgs(format!("invalid id: {id}")));
        }

        let mut reg = self.reg.lock().await;
        let key = (is_state, id.clone(), version);
        if let Some(path) = reg.paths.get(&key) {
            return Ok((path.clone(), name));
        }
        let base = if is_state {
            &self.opts.state_home
        } else {
            &self.opts.config_home
        };
        let dir = base.join("cosmic").join(&id).join(format!("v{version}"));
        std::fs::create_dir_all(&dir).map_err(|e| fdo::Error::Failed(e.to_string()))?;
        let n = reg.paths.len();
        let path = OwnedObjectPath::try_from(format!(
            "{PATH}/{}/{n}",
            if is_state { "State" } else { "Config" }
        ))
        .map_err(|e| fdo::Error::Failed(e.to_string()))?;
        server
            .at(&path, ConfigObject)
            .await
            .map_err(|e| fdo::Error::Failed(e.to_string()))?;

        let wd = self
            .watches
            .lock()
            .await
            .add(
                &dir,
                WatchMask::MOVED_TO | WatchMask::CLOSE_WRITE | WatchMask::DELETE,
            )
            .map_err(|e| fdo::Error::Failed(e.to_string()))?;
        reg.watched.insert(wd, (id, path.clone()));
        reg.paths.insert(key, path.clone());
        Ok((path, name))
    }
}

#[zbus::interface(name = "com.system76.CosmicSettingsDaemon")]
impl Daemon {
    async fn watch_config(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        id: String,
        version: u64,
    ) -> fdo::Result<(OwnedObjectPath, OwnedWellKnownName)> {
        self.watch(server, false, id, version).await
    }

    async fn watch_state(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        id: String,
        version: u64,
    ) -> fdo::Result<(OwnedObjectPath, OwnedWellKnownName)> {
        self.watch(server, true, id, version).await
    }
}

struct ConfigObject;

#[zbus::interface(name = "com.system76.CosmicSettingsDaemon.Config")]
impl ConfigObject {
    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>, id: String, key: String) -> zbus::Result<()>;
}

struct FileManager {
    opts: Arc<CosmicOptions>,
    scopes: AtomicU64,
}

impl FileManager {
    fn open(&self, uris: Vec<String>, startup_id: String) {
        let n = self.scopes.fetch_add(1, Ordering::Relaxed);
        let unit = format!("app-cosmic-files-{}-{n}", std::process::id());
        let mut cmd = Command::new(&self.opts.systemd_run);
        cmd.args([
            "--user",
            "--scope",
            "--collect",
            "--quiet",
            "--unit",
            &unit,
            "--",
        ])
        .arg(&self.opts.cosmic_files)
        .args(uris);
        if !startup_id.is_empty() {
            cmd.env("XDG_ACTIVATION_TOKEN", startup_id);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => featheryone::log::log(
                featheryone::log::Priority::Warning,
                "session",
                "cosmic.file-manager-failed",
                &format!("could not open cosmic-files: {e}"),
            ),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, startup_id: String) {
        self.open(uris, startup_id)
    }

    fn show_items(&self, uris: Vec<String>, startup_id: String) {
        self.open(uris, startup_id)
    }

    fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        self.open(uris, startup_id)
    }
}

pub async fn serve(conn: &zbus::Connection, opts: CosmicOptions) -> zbus::Result<()> {
    let inotify = Inotify::init()?;
    let opts = Arc::new(opts);
    let reg = Arc::new(Mutex::new(Registry::default()));
    conn.object_server()
        .at(
            PATH,
            Daemon {
                watches: Mutex::new(inotify.watches()),
                reg: Arc::clone(&reg),
                opts: Arc::clone(&opts),
            },
        )
        .await?;
    conn.object_server()
        .at(
            FM_PATH,
            FileManager {
                opts: Arc::clone(&opts),
                scopes: AtomicU64::new(0),
            },
        )
        .await?;
    conn.request_name(NAME).await?;

    if let Err(e) = conn
        .request_name_with_flags(FM_NAME, zbus::fdo::RequestNameFlags::DO_NOT_QUEUE)
        .await
    {
        featheryone::log::log(
            featheryone::log::Priority::Warning,
            "session",
            "cosmic.file-manager-unavailable",
            &format!("{FM_NAME} unavailable, \"Show in folder\" stays with whoever has it: {e}"),
        );
    }

    let mut events = inotify.into_event_stream([0u8; 8192])?;
    while let Some(event) = events.next().await {
        let event = event?;
        let Some(key) = event.name.as_deref().and_then(|n| n.to_str()) else {
            continue;
        };
        if key.starts_with('.') {
            continue;
        }
        let target = reg.lock().await.watched.get(&event.wd).cloned();
        let Some((id, path)) = target else { continue };
        let _ = conn
            .emit_signal(
                None::<&str>,
                path.as_str(),
                CONFIG_IFACE,
                "Changed",
                &(id.as_str(), key),
            )
            .await;
    }
    Ok(())
}
