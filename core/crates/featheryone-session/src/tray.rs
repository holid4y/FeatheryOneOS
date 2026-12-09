use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::sync::Mutex;
use zbus::message::Type;
use zbus::object_server::SignalEmitter;
use zbus::{MatchRule, MessageStream};

pub const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";

pub const WATCHER_PATH: &str = "/StatusNotifierWatcher";

const ITEM_PATH: &str = "/StatusNotifierItem";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct OwnerGone {
    pub items: Vec<String>,

    pub host: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Registry {
    items: Vec<String>,
    hosts: Vec<String>,
}

impl Registry {
    pub fn item_id(sender: &str, service: &str) -> String {
        let mut item = if service.starts_with('/') {
            format!("{sender}{service}")
        } else {
            service.to_owned()
        };
        if !item.contains('/') {
            item.push_str(ITEM_PATH);
        }
        item
    }

    pub fn service_of(item: &str) -> &str {
        item.split('/').next().unwrap_or(item)
    }

    pub fn register_item(
        &mut self,
        sender: &str,
        service: &str,
        owner_exists: bool,
    ) -> Option<String> {
        let item = Self::item_id(sender, service);
        if self.items.contains(&item) || !owner_exists {
            return None;
        }
        self.items.push(item.clone());
        Some(item)
    }

    pub fn register_host(&mut self, service: &str, owner_exists: bool) -> bool {
        if self.hosts.iter().any(|h| h == service) || !owner_exists {
            return false;
        }
        self.hosts.push(service.to_owned());
        true
    }

    pub fn owner_gone(&mut self, name: &str) -> OwnerGone {
        let mut gone = Vec::new();
        self.items.retain(|item| {
            let is = Self::service_of(item) == name;
            if is {
                gone.push(item.clone());
            }
            !is
        });
        let host = self.hosts.iter().any(|h| h == name);
        self.hosts.retain(|h| h != name);
        OwnerGone { items: gone, host }
    }

    pub fn copy_item(&mut self, item: &str) {
        if !self.items.iter().any(|i| i == item) {
            self.items.push(item.to_owned());
        }
    }

    pub fn remove_item(&mut self, item: &str) -> bool {
        let len = self.items.len();
        self.items.retain(|i| i != item);
        self.items.len() < len
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }
}

struct Shared {
    registry: Mutex<Registry>,
    active: AtomicBool,
}

struct Watcher {
    shared: Arc<Shared>,
}

pub async fn name_has_owner(conn: &zbus::Connection, name: &str) -> bool {
    let args = (name,);
    let call = conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetNameOwner",
        &args,
    );
    tokio::time::timeout(Duration::from_secs(1), call)
        .await
        .is_ok_and(|reply| reply.is_ok())
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        #[zbus(header)] header: zbus::message::Header<'_>,
        service: String,
    ) {
        let sender = header.sender().map(ToString::to_string).unwrap_or_default();
        let id = Registry::item_id(&sender, &service);
        if self.shared.registry.lock().await.items().contains(&id) {
            return;
        }
        let owner = name_has_owner(conn, Registry::service_of(&id)).await;
        let entered = self
            .shared
            .registry
            .lock()
            .await
            .register_item(&sender, &service, owner);

        if let Some(item) = entered {
            let _ = Self::status_notifier_item_registered(&emitter, &item).await;
        }
    }

    async fn register_status_notifier_host(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        service: String,
    ) {
        let owner = name_has_owner(conn, &service).await;
        let entered = self
            .shared
            .registry
            .lock()
            .await
            .register_host(&service, owner);
        if entered {
            let _ = Self::status_notifier_host_registered(&emitter).await;
        }
    }

    #[zbus(property)]
    async fn registered_status_notifier_items(&self) -> Vec<String> {
        self.shared.registry.lock().await.items().to_vec()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        item: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        item: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_unregistered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

async fn items_of_today(conn: &zbus::Connection) -> Option<Vec<String>> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let reply = conn
            .call_method(
                Some(WATCHER_NAME),
                WATCHER_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(WATCHER_NAME, "RegisteredStatusNotifierItems"),
            )
            .await
            .ok()?;
        let value: zbus::OwnedVariant = reply.body().deserialize().ok()?;
        Vec::<String>::try_from(value).ok()
    })
    .await
    .ok()
    .flatten()
}

pub async fn serve(conn: zbus::Connection) -> zbus::Result<()> {
    let shared = Arc::new(Shared {
        registry: Mutex::new(Registry::default()),
        active: AtomicBool::new(false),
    });
    conn.object_server()
        .at(
            WATCHER_PATH,
            Watcher {
                shared: Arc::clone(&shared),
            },
        )
        .await?;
    let mut owners = MessageStream::for_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .build()?,
        &conn,
        None,
    )
    .await?;

    let mut watcher = MessageStream::for_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(WATCHER_NAME)
            .interface(WATCHER_NAME)
            .path(WATCHER_PATH)
            .build()?,
        &conn,
        None,
    )
    .await?;
    let reply: u32 = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "RequestName",
            &(WATCHER_NAME, 0u32),
        )
        .await?
        .body()
        .deserialize()?;
    if matches!(reply, 1 | 4) {
        shared.active.store(true, Ordering::SeqCst);
    } else if reply == 2 {
        if let Some(items) = items_of_today(&conn).await {
            let mut registry = shared.registry.lock().await;
            for item in items {
                registry.copy_item(&item);
            }
        }
    }
    let emitter = SignalEmitter::new(&conn, WATCHER_PATH)?;
    let ours = conn
        .unique_name()
        .map(ToString::to_string)
        .unwrap_or_default();
    loop {
        tokio::select! {
            message = owners.next() => {
                let Some(message) = message else { return Ok(()) };
                let message = message?;

                let Ok((name, _old, new)) = message.body().deserialize::<(String, String, String)>()
                else {
                    continue;
                };
                if name == WATCHER_NAME {
                    if new == ours {
                        shared.active.store(true, Ordering::SeqCst);
                    }
                    continue;
                }
                if !new.is_empty() {
                    continue;
                }
                let gone = shared.registry.lock().await.owner_gone(&name);


                if shared.active.load(Ordering::SeqCst) {
                    for item in &gone.items {
                        let _ = Watcher::status_notifier_item_unregistered(&emitter, item).await;
                    }
                }
                if gone.host {
                    let _ = Watcher::status_notifier_host_unregistered(&emitter).await;
                }
            }
            message = watcher.next() => {
                let Some(message) = message else { return Ok(()) };
                let message = message?;
                if shared.active.load(Ordering::SeqCst) {
                    continue;
                }
                let member = message.header().member().map(|m| m.as_str().to_owned());
                let mut registry = shared.registry.lock().await;


                match member.as_deref() {
                    Some("StatusNotifierItemRegistered") => {
                        if let Ok((item,)) = message.body().deserialize::<(String,)>() {
                            registry.copy_item(&item);
                        }
                    }
                    Some("StatusNotifierItemUnregistered") => {
                        if let Ok((item,)) = message.body().deserialize::<(String,)>() {
                            registry.remove_item(&item);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;
    use zbus::message::Type as MsgType;

    #[test]
    fn item_ids_follow_the_caller_or_the_default_path() {
        assert_eq!(
            Registry::item_id(":1.42", "/StatusNotifierItem"),
            ":1.42/StatusNotifierItem"
        );
        assert_eq!(
            Registry::item_id(":1.42", "org.kde.StatusNotifierItem-1234"),
            "org.kde.StatusNotifierItem-1234/StatusNotifierItem"
        );
        assert_eq!(
            Registry::item_id(":1.42", "org.foo.Bar"),
            "org.foo.Bar/StatusNotifierItem"
        );
        assert_eq!(Registry::service_of(":1.42/x/y"), ":1.42");
        assert_eq!(
            Registry::service_of("org.foo.Bar/StatusNotifierItem"),
            "org.foo.Bar"
        );
    }

    #[test]
    fn an_item_registers_once_and_only_with_an_owner() {
        let mut registry = Registry::default();
        assert_eq!(
            registry.register_item(":1.42", "/StatusNotifierItem", true),
            Some(":1.42/StatusNotifierItem".into())
        );
        assert_eq!(
            registry.register_item(":1.42", "/StatusNotifierItem", true),
            None
        );
        assert_eq!(
            registry.register_item(":1.43", "/StatusNotifierItem", false),
            None
        );
        assert_eq!(registry.items(), [":1.42/StatusNotifierItem"]);
    }

    #[test]
    fn a_host_registers_once_and_only_with_an_owner() {
        let mut registry = Registry::default();
        assert!(registry.register_host("org.caelestia.Host", true));
        assert!(!registry.register_host("org.caelestia.Host", true));
        assert!(!registry.register_host("org.sem.dono", false));
    }

    #[test]
    fn only_the_exact_owner_name_leaves_with_its_items() {
        let mut registry = Registry::default();
        registry.register_item(":1.2", "/StatusNotifierItem", true);
        registry.register_item(":1.22", "/StatusNotifierItem", true);
        registry.register_host(":1.2", true);

        let gone = registry.owner_gone(":1.2");
        assert_eq!(
            gone,
            OwnerGone {
                items: vec![":1.2/StatusNotifierItem".into()],
                host: true,
            }
        );
        assert_eq!(registry.items(), [":1.22/StatusNotifierItem"]);
        let nothing = registry.owner_gone(":1.99");
        assert_eq!(nothing, OwnerGone::default());
    }

    #[test]
    fn copied_items_merge_without_repeating_and_leave_when_the_other_says() {
        let mut registry = Registry::default();
        registry.register_item(":1.5", "/StatusNotifierItem", true);
        registry.copy_item("org.steam.Steam/StatusNotifierItem");
        registry.copy_item("org.steam.Steam/StatusNotifierItem");
        assert_eq!(
            registry.items(),
            [
                ":1.5/StatusNotifierItem",
                "org.steam.Steam/StatusNotifierItem"
            ]
        );
        assert!(registry.remove_item("org.steam.Steam/StatusNotifierItem"));
        assert!(!registry.remove_item("org.steam.Steam/StatusNotifierItem"));
        assert_eq!(registry.items(), [":1.5/StatusNotifierItem"]);
    }

    fn private_bus() -> (Child, String) {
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

    async fn connect(address: &str) -> zbus::Connection {
        zbus::connection::Builder::address(address)
            .build()
            .await
            .unwrap()
    }

    async fn connect_owning(address: &str, names: &[&str]) -> zbus::Connection {
        let mut builder = zbus::connection::Builder::address(address);
        for name in names {
            builder = builder.name(*name);
        }
        builder.build().await.unwrap()
    }

    async fn wait_for_the_name(address: &str) {
        let conn = connect(address).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let asked = conn
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetNameOwner",
                    &(WATCHER_NAME,),
                )
                .await;
            if asked.is_ok() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the watcher did not request the name"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn property(conn: &zbus::Connection, name: &str) -> zbus::OwnedVariant {
        let reply = conn
            .call_method(
                Some(WATCHER_NAME),
                WATCHER_PATH,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(WATCHER_NAME, name),
            )
            .await
            .unwrap();
        reply.body().deserialize().unwrap()
    }

    async fn items_of(conn: &zbus::Connection) -> Vec<String> {
        Vec::try_from(property(conn, "RegisteredStatusNotifierItems").await).unwrap()
    }

    async fn register_item(conn: &zbus::Connection, service: &str) {
        conn.call_method(
            Some(WATCHER_NAME),
            WATCHER_PATH,
            Some(WATCHER_NAME),
            "RegisterStatusNotifierItem",
            &(service,),
        )
        .await
        .unwrap();
    }

    async fn register_host(conn: &zbus::Connection, service: &str) {
        conn.call_method(
            Some(WATCHER_NAME),
            WATCHER_PATH,
            Some(WATCHER_NAME),
            "RegisterStatusNotifierHost",
            &(service,),
        )
        .await
        .unwrap();
    }

    async fn signal_stream(conn: &zbus::Connection, member: &str) -> MessageStream {
        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(WATCHER_NAME)
            .interface(WATCHER_NAME)
            .member(member)
            .path(WATCHER_PATH)
            .build()
            .unwrap();
        MessageStream::for_match_rule(rule, conn, None)
            .await
            .unwrap()
    }

    async fn next_on(stream: &mut MessageStream) -> zbus::Message {
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the signal did not arrive")
            .expect("the stream ended")
            .expect("erro no fluxo")
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_watcher_serves_the_name_and_the_properties() {
        let (mut bus, address) = private_bus();
        tokio::spawn(serve(connect(&address).await));
        wait_for_the_name(&address).await;
        let conn = connect(&address).await;
        let items = items_of(&conn).await;
        assert!(items.is_empty());
        let host = bool::try_from(property(&conn, "IsStatusNotifierHostRegistered").await).unwrap();
        assert!(host, "o sni-watcher responde sempre verdade");
        let version = i32::try_from(property(&conn, "ProtocolVersion").await).unwrap();
        assert_eq!(version, 0);
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn items_register_by_name_and_by_path_with_the_registered_signal() {
        let (mut bus, address) = private_bus();
        tokio::spawn(serve(connect(&address).await));
        wait_for_the_name(&address).await;
        let conn = connect_owning(&address, &["org.foo.Bar"]).await;
        let expected = format!(
            "{}/StatusNotifierItem",
            conn.unique_name()
                .map(ToString::to_string)
                .unwrap_or_default()
        );
        let mut registered = signal_stream(&conn, "StatusNotifierItemRegistered").await;
        register_item(&conn, "org.foo.Bar").await;
        let (item,): (String,) = next_on(&mut registered).await.body().deserialize().unwrap();
        assert_eq!(item, "org.foo.Bar/StatusNotifierItem");
        register_item(&conn, "/StatusNotifierItem").await;
        let (item,): (String,) = next_on(&mut registered).await.body().deserialize().unwrap();
        assert_eq!(item, expected);
        let items = items_of(&conn).await;
        assert_eq!(items, ["org.foo.Bar/StatusNotifierItem", expected.as_str()]);
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_item_does_not_register_twice() {
        let (mut bus, address) = private_bus();
        tokio::spawn(serve(connect(&address).await));
        wait_for_the_name(&address).await;
        let conn = connect_owning(&address, &["org.foo.Bar"]).await;
        let mut registered = signal_stream(&conn, "StatusNotifierItemRegistered").await;
        register_item(&conn, "org.foo.Bar").await;
        let (item,): (String,) = next_on(&mut registered).await.body().deserialize().unwrap();
        assert_eq!(item, "org.foo.Bar/StatusNotifierItem");
        register_item(&conn, "org.foo.Bar").await;
        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .sender(WATCHER_NAME)
            .member("StatusNotifierItemRegistered")
            .build()
            .unwrap();
        let mut stream = MessageStream::for_match_rule(rule, &conn, None)
            .await
            .unwrap();
        let none = tokio::time::timeout(Duration::from_millis(400), stream.next()).await;
        assert!(none.is_err(), "o item repetido gerou sinal de novo");
        let items = items_of(&conn).await;
        assert_eq!(items, ["org.foo.Bar/StatusNotifierItem"]);
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_owner_leaving_takes_its_items_and_host_away() {
        let (mut bus, address) = private_bus();
        tokio::spawn(serve(connect(&address).await));
        wait_for_the_name(&address).await;
        let app = connect_owning(&address, &["org.caelestia.Host"]).await;
        let expected = format!(
            "{}/StatusNotifierItem",
            app.unique_name()
                .map(ToString::to_string)
                .unwrap_or_default()
        );

        {
            let mut registered = signal_stream(&app, "StatusNotifierItemRegistered").await;
            register_item(&app, "/StatusNotifierItem").await;
            let (item,): (String,) = next_on(&mut registered).await.body().deserialize().unwrap();
            assert_eq!(item, expected);
            let mut host = signal_stream(&app, "StatusNotifierHostRegistered").await;
            register_host(&app, "org.caelestia.Host").await;
            next_on(&mut host).await;
        }
        let survivor = connect(&address).await;
        let mut unregistered = signal_stream(&survivor, "StatusNotifierItemUnregistered").await;
        let mut host_gone = signal_stream(&survivor, "StatusNotifierHostUnregistered").await;
        drop(app);
        let (item,): (String,) = next_on(&mut unregistered)
            .await
            .body()
            .deserialize()
            .unwrap();
        assert_eq!(item, expected);
        next_on(&mut host_gone).await;
        let items = items_of(&survivor).await;
        assert!(items.is_empty(), "{items:?}");
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stray_signal_from_the_current_watcher_does_not_kill_the_queue() {
        let (mut bus, address) = private_bus();
        let today = connect_owning(&address, &[WATCHER_NAME]).await;
        let ours = connect(&address).await;
        let ours_name = ours
            .unique_name()
            .map(ToString::to_string)
            .unwrap_or_default();
        tokio::spawn(serve(ours));
        let probe = connect(&address).await;
        let mut deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reply = probe
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ListQueuedOwners",
                    &(WATCHER_NAME,),
                )
                .await;
            let queued: Vec<String> = reply
                .expect("ListQueuedOwners")
                .body()
                .deserialize()
                .unwrap();
            if queued.contains(&ours_name) {
                break;
            }
            assert!(Instant::now() < deadline, "did not enter the name queue");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let stray =
            zbus::Message::signal(WATCHER_PATH, WATCHER_NAME, "StatusNotifierItemRegistered")
                .build(&(1i32,))
                .unwrap();
        today.send(&stray).await.unwrap();
        drop(today);
        deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let owner = probe
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetNameOwner",
                    &(WATCHER_NAME,),
                )
                .await;
            let owner = match owner {
                Ok(reply) => reply.body().deserialize::<String>().unwrap(),
                Err(_) => {
                    assert!(
                        Instant::now() < deadline,
                        "o nome ficou sem dono: a fila caiu"
                    );
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
            };
            if owner == ours_name {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the name did not return to the queued caller"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn behind_another_watcher_it_copies_the_list_and_takes_over() {
        let (mut bus, address) = private_bus();
        let first = tokio::spawn(serve(connect(&address).await));
        wait_for_the_name(&address).await;
        let app = connect_owning(&address, &["org.steam.Steam", "org.waywallen.App"]).await;
        let mut registered = signal_stream(&app, "StatusNotifierItemRegistered").await;
        register_item(&app, "org.steam.Steam").await;
        let (item,): (String,) = next_on(&mut registered).await.body().deserialize().unwrap();
        assert_eq!(item, "org.steam.Steam/StatusNotifierItem");

        let second_conn = connect(&address).await;
        let second = second_conn
            .unique_name()
            .map(ToString::to_string)
            .unwrap_or_default();
        tokio::spawn(serve(second_conn));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let reply = app
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "ListQueuedOwners",
                    &(WATCHER_NAME,),
                )
                .await;
            let queued: Vec<String> = reply
                .expect("ListQueuedOwners")
                .body()
                .deserialize()
                .unwrap();
            if queued.contains(&second) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the second watcher did not enter the queue"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        register_item(&app, "org.waywallen.App").await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        first.abort();
        let survivor = connect(&address).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let Ok(items) = survivor
                .call_method(
                    Some(WATCHER_NAME),
                    WATCHER_PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &(WATCHER_NAME, "RegisteredStatusNotifierItems"),
                )
                .await
            else {
                assert!(
                    Instant::now() < deadline,
                    "the second watcher did not take over the name"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            };
            let items: Vec<String> =
                Vec::try_from(items.body().deserialize::<zbus::OwnedVariant>().unwrap()).unwrap();
            if items.len() == 2 {
                assert!(items.contains(&"org.steam.Steam/StatusNotifierItem".to_owned()));
                assert!(items.contains(&"org.waywallen.App/StatusNotifierItem".to_owned()));
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the list did not arrive: {items:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = bus.kill();
        let _ = bus.wait();
    }
}
