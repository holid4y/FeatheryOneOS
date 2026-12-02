use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use featheryone::log::{log, Priority};
use featheryone::notify::Level;
use featheryone::shadow::{judge_notice, Comparison, NoticeSeen};
use featheryone_session::sounds::SeenNotice;
use featheryone_session::tray::{self, Registry};
use futures_util::future::OptionFuture;
use futures_util::StreamExt;
use tokio::time::Sleep;
use zbus::message::Type;
use zbus::{MessageStream, OwnedVariant};

use crate::Core;

const LEVEL_HINT: &str = "x-featheryone-level";
const RULE: &str = "type='method_call',interface='org.freedesktop.Notifications',member='Notify'";
const TRAY_RULE: &str = "type='method_call',interface='org.kde.StatusNotifierWatcher'";
const OWNERS_RULE: &str =
    "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'";

const TRAY_DEBOUNCE: Duration = Duration::from_secs(1);

const TRAY_ASK: Duration = Duration::from_secs(2);
const GAME_SETTLE: Duration = Duration::from_secs(2);

const MAX_NOTICE_BODY: usize = 64 * 1024;

const QUEUE_FIELD: char = '\u{1f}';

type NotifyArgs = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, OwnedVariant>,
    i32,
);

pub async fn follow_bus(core: Rc<RefCell<Core>>) {
    if let Err(e) = monitor(&core).await {
        log(
            Priority::Warning,
            "shadow",
            "notify.monitor-unavailable",
            &format!(
                "no notification monitor on D-Bus ({e}): shown notifications are not compared"
            ),
        );
    }
}

async fn monitor(core: &Rc<RefCell<Core>>) -> zbus::Result<()> {
    let conn = zbus::connection::Builder::session().build().await?;
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus.Monitoring"),
        "BecomeMonitor",
        &(vec![RULE, TRAY_RULE, OWNERS_RULE], 0u32),
    )
    .await?;
    let mut tray = TrayShadow::new();

    for item in items_of_today(core).await.unwrap_or_default() {
        tray.registry.copy_item(&item);
    }
    let mut messages = MessageStream::from(&conn);
    loop {
        tokio::select! {
            message = messages.next() => {
                let Some(message) = message else { return Ok(()) };
                let message = message?;
                if message.body().len() > MAX_NOTICE_BODY {
                    continue;
                }
                seen_message(&mut tray, message, core).await;
            }
            Some(()) = OptionFuture::from(tray.due.as_mut()), if tray.due.is_some() => {
                tray.due = None;
                tray.compare(core).await;
            }
        }
    }
}

async fn seen_message(tray: &mut TrayShadow, message: zbus::Message, core: &Rc<RefCell<Core>>) {
    let header = message.header();
    if header.message_type() != Type::MethodCall {
        if header.message_type() == Type::Signal
            && header.member().map(|m| m.as_str()) == Some("NameOwnerChanged")
        {
            if let Ok((name, _old, new)) = message.body().deserialize::<(String, String, String)>()
            {
                tray.owner_changed(&name, &new);
            } else {
                log(
                    Priority::Warning,
                    "session",
                    "tray.owner-change-unreadable",
                    "NameOwnerChanged without a readable body; the owner that left may stay in the registry",
                );
            }
        }
        return;
    }
    match header.member().map(|m| m.as_str()) {
        Some("Notify") => {
            let Ok((app, _, _, title, _, _, hints, _)) = message.body().deserialize::<NotifyArgs>()
            else {
                return;
            };
            play_sound(core, &app, &hints);
            if !core.borrow().shadow {
                return;
            }
            let Some(level) = hints
                .get(LEVEL_HINT)
                .and_then(|v| String::try_from(v.clone()).ok())
                .and_then(|v| v.parse::<Level>().ok())
            else {
                return;
            };
            let urgency = hints
                .get("urgency")
                .and_then(|v| u8::try_from(v.clone()).ok());
            judge(core, level, &title, NoticeSeen::Shown { urgency });
        }
        Some("RegisterStatusNotifierItem") => {
            let Some((sender, service)) = caller_and_arg(&message) else {
                return;
            };
            let name = Registry::service_of(&Registry::item_id(&sender, &service)).to_owned();
            let owner = owner_exists(core, &name).await;
            tray.register_item(&sender, &service, owner);
        }
        Some("RegisterStatusNotifierHost") => {
            let Some((_, service)) = caller_and_arg(&message) else {
                return;
            };
            let owner = owner_exists(core, &service).await;
            tray.register_host(&service, owner);
        }
        _ => {}
    }
}

fn caller_and_arg(message: &zbus::Message) -> Option<(String, String)> {
    let sender = message
        .header()
        .sender()
        .map(ToString::to_string)
        .unwrap_or_default();
    let (arg,) = message.body().deserialize::<(String,)>().ok()?;
    Some((sender, arg))
}

async fn owner_exists(core: &Rc<RefCell<Core>>, name: &str) -> bool {
    let bus = core.borrow().bus.clone();
    match bus {
        Some(bus) => tray::name_has_owner(&bus, name).await,
        None => false,
    }
}

struct TrayShadow {
    registry: Registry,
    due: Option<Pin<Box<Sleep>>>,
}

impl TrayShadow {
    fn new() -> Self {
        Self {
            registry: Registry::default(),
            due: None,
        }
    }

    fn register_item(&mut self, sender: &str, service: &str, owner_exists: bool) {
        if self
            .registry
            .register_item(sender, service, owner_exists)
            .is_some()
        {
            self.schedule();
        }
    }

    fn register_host(&mut self, service: &str, owner_exists: bool) {
        if self.registry.register_host(service, owner_exists) {
            self.schedule();
        }
    }

    fn owner_changed(&mut self, name: &str, new_owner: &str) {
        if !new_owner.is_empty() {
            return;
        }
        let gone = self.registry.owner_gone(name);
        if !gone.items.is_empty() || gone.host {
            self.schedule();
        }
    }

    fn schedule(&mut self) {
        self.due = Some(Box::pin(tokio::time::sleep(TRAY_DEBOUNCE)));
    }

    async fn compare(&self, core: &Rc<RefCell<Core>>) {
        if !core.borrow().shadow {
            return;
        }
        let comparison = match items_of_today(core).await {
            None => Comparison::Undetermined("no tray watcher on D-Bus".into()),
            Some(theirs) => {
                let ours: BTreeSet<&str> =
                    self.registry.items().iter().map(String::as_str).collect();
                let theirs: BTreeSet<&str> = theirs.iter().map(String::as_str).collect();
                if ours == theirs {
                    Comparison::Clean
                } else {
                    Comparison::Differs(format!(
                        "tray: only in the core [{}]; only in today's watcher [{}]",
                        only_in(&ours, &theirs),
                        only_in(&theirs, &ours),
                    ))
                }
            }
        };
        core.borrow_mut().record_comparison("tray", comparison);
    }
}

fn only_in(one: &BTreeSet<&str>, other: &BTreeSet<&str>) -> String {
    one.difference(other)
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

async fn items_of_today(core: &Rc<RefCell<Core>>) -> Option<Vec<String>> {
    let bus = core.borrow().bus.clone()?;
    tokio::time::timeout(TRAY_ASK, async {
        let reply = bus
            .call_method(
                Some(tray::WATCHER_NAME),
                tray::WATCHER_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(tray::WATCHER_NAME, "RegisteredStatusNotifierItems"),
            )
            .await
            .ok()?;
        let value: OwnedVariant = reply.body().deserialize().ok()?;
        Vec::<String>::try_from(value).ok()
    })
    .await
    .ok()
    .flatten()
}

fn play_sound(core: &Rc<RefCell<Core>>, app: &str, hints: &HashMap<String, OwnedVariant>) {
    let desktop_entry = hints
        .get("desktop-entry")
        .and_then(|v| String::try_from(v.clone()).ok());
    let notice = match desktop_entry {
        Some(entry) => SeenNotice::with_desktop_entry(app, entry),
        None => SeenNotice::new(app),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let file = match core.borrow_mut().sounds.as_mut() {
        Some(sounds) => sounds.decide(&notice, now),
        None => return,
    };
    let Some(file) = file else {
        return;
    };
    let pw_play = featheryone::launch_env::find_in_path(std::path::Path::new("pw-play"))
        .unwrap_or_else(|| "pw-play".into());
    if let Err(e) = featheryone_session::sounds::play(&pw_play, &file) {
        log(
            Priority::Warning,
            "session",
            "sound.failed",
            &format!("could not touch {}: {e}", file.display()),
        );
    }
}

fn judge(core: &Rc<RefCell<Core>>, level: Level, title: &str, seen: NoticeSeen) {
    let mut c = core.borrow_mut();
    let recent = c.game_changed.is_some_and(|at| at.elapsed() < GAME_SETTLE);
    let comparison = judge_notice(level, title, seen, c.game, recent);
    c.record_comparison("notify", comparison);
}

pub struct QueueReader {
    path: PathBuf,
    offset: u64,
}

impl QueueReader {
    pub fn new(path: PathBuf) -> Self {
        let offset = std::fs::metadata(&path).map_or(0, |m| m.len());
        Self { path, offset }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn new_lines(&mut self) -> io::Result<Vec<String>> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.offset = 0;
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let len = file.metadata()?.len();
        if len < self.offset {
            self.offset = 0;
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut added = String::new();
        file.read_to_string(&mut added)?;
        let complete = added.rfind('\n').map_or(0, |i| i + 1);
        self.offset += complete as u64;
        Ok(added[..complete].lines().map(str::to_owned).collect())
    }
}

pub fn queue_changed(core: &Rc<RefCell<Core>>) {
    let lines = core.borrow_mut().notify_queue.new_lines();
    let lines = match lines {
        Ok(lines) => lines,
        Err(e) => {
            let path = core.borrow().notify_queue.path().display().to_string();
            log(
                Priority::Warning,
                "shadow",
                "notify.queue-unreadable",
                &format!("could not read the notification queue {path}: {e}"),
            );
            return;
        }
    };
    for line in lines {
        let mut fields = line.split(QUEUE_FIELD);
        let Some(level) = fields.next().and_then(|l| l.parse::<Level>().ok()) else {
            continue;
        };
        let title = fields.next().unwrap_or_default();
        judge(core, level, title, NoticeSeen::Queued);
    }
}
