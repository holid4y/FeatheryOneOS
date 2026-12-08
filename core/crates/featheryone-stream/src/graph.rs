//! The PipeWire side: a thread with its own PipeWire loop that follows the registry and keeps
//! the bus links and capture targets in line with the [`Policy`].
//!
//! Links are created by this client and are not lingering, so they disappear with the daemon:
//! nothing is left behind in the graph, and local listening never depends on this thread. If
//! PipeWire restarts, the thread reconnects and rebuilds everything from the registry.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use featheryone::log::{log, Priority};
use pipewire as pw;
use pw::types::ObjectType;

pub use featheryone::stream::{AppStatus, BusStatus, CaptureStatus, Snapshot};

use crate::policy::{app_key, bus_channels, Policy};

const MODULE: &str = "stream";
const OUTPUT_CLASS: &str = "Stream/Output/Audio";
const INPUT_CLASS: &str = "Stream/Input/Audio";
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
const EPIPE: i32 = 32;

enum Command {
    Policy(Policy),
    Quit,
}

/// Commands to the thread: an mpsc queue plus an eventfd that wakes whichever wait the thread is
/// in (the PipeWire loop or a plain `poll` while PipeWire is away).
struct Inbox {
    queue: mpsc::Receiver<Command>,
    wake: Arc<OwnedFd>,
}

impl Inbox {
    /// Clears the wake counter and hands over everything queued.
    fn drain(&self) -> Vec<Command> {
        let mut counter = [0u8; 8];
        // SAFETY: reading 8 bytes from a valid eventfd into an 8-byte buffer.
        let _ = unsafe { libc::read(self.wake.as_raw_fd(), counter.as_mut_ptr().cast(), 8) };
        self.queue.try_iter().collect()
    }
}

/// The running thread. Dropping the handle stops it and removes its links.
pub struct Handle {
    sender: mpsc::Sender<Command>,
    wake: Arc<OwnedFd>,
    snapshot: Arc<Mutex<Snapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn spawn(policy: Policy) -> std::io::Result<Self> {
        // SAFETY: eventfd(2) with no shared state; the result is checked before use.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh descriptor owned by nobody else.
        let wake = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let (sender, queue) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let inbox = Inbox {
            queue,
            wake: wake.clone(),
        };
        let shared = snapshot.clone();
        let thread = std::thread::Builder::new()
            .name("stream-audio".into())
            .spawn(move || run(policy, inbox, shared))?;
        Ok(Self {
            sender,
            wake,
            snapshot,
            thread: Some(thread),
        })
    }

    fn send(&self, command: Command) {
        if self.sender.send(command).is_ok() {
            let one = 1u64.to_ne_bytes();
            // SAFETY: writing 8 bytes to a valid eventfd.
            let _ = unsafe { libc::write(self.wake.as_raw_fd(), one.as_ptr().cast(), 8) };
        }
    }

    pub fn set_policy(&self, policy: Policy) {
        self.send(Command::Policy(policy));
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Quit,
    Lost,
}

fn run(mut policy: Policy, inbox: Inbox, snapshot: Arc<Mutex<Snapshot>>) {
    let inbox = Rc::new(inbox);
    let mut initialised = false;
    let mut wait = RETRY_FIRST;
    let mut announced = false;
    loop {
        // No socket, no PipeWire: wait for it without loading anything of libpipewire.
        let present = socket_path().is_none_or(|path| path.exists());
        if present {
            if !initialised {
                pw::init();
                initialised = true;
            }
            let (exit, latest, connected) = session(policy, &inbox, &snapshot);
            policy = latest;
            if exit == Exit::Quit {
                return;
            }
            if let Ok(mut s) = snapshot.lock() {
                *s = Snapshot::default();
            }
            if connected {
                wait = RETRY_FIRST;
                log(
                    Priority::Warning,
                    MODULE,
                    "pipewire.lost",
                    "lost the PipeWire connection; reconnecting",
                );
            }
        } else if !announced {
            log(
                Priority::Warning,
                MODULE,
                "pipewire.unavailable",
                "PipeWire is unavailable; the bus will wait for it to come up",
            );
        }
        announced = true;
        match pause(if present { Some(wait) } else { None }, &inbox) {
            (Exit::Quit, _) => return,
            (Exit::Lost, Some(p)) => policy = p,
            (Exit::Lost, None) => {}
        }
        if present {
            wait = (wait * 2).min(RETRY_MAX);
        }
    }
}

/// The PipeWire socket this client connects to, as libpipewire resolves it.
fn socket_path() -> Option<PathBuf> {
    let name = std::env::var("PIPEWIRE_REMOTE").unwrap_or_else(|_| "pipewire-0".into());
    let name = PathBuf::from(name);
    if name.is_absolute() {
        return Some(name);
    }
    let dir =
        std::env::var_os("PIPEWIRE_RUNTIME_DIR").or_else(|| std::env::var_os("XDG_RUNTIME_DIR"))?;
    Some(PathBuf::from(dir).join(name))
}

/// Waits before reconnecting, still answering commands. `Some(wait)`: the socket exists but the
/// connection failed or dropped, retry after `wait`. `None`: no socket, sleep until it appears
/// (inotify, no polling), with a slow safety timeout. Returns the latest policy received.
fn pause(wait: Option<Duration>, inbox: &Inbox) -> (Exit, Option<Policy>) {
    let mut latest = None;
    let watcher = wait.is_none().then(|| {
        let path = socket_path()?;
        let inotify = inotify::Inotify::init().ok()?;
        inotify
            .watches()
            .add(
                path.parent()?,
                inotify::WatchMask::CREATE | inotify::WatchMask::MOVED_TO,
            )
            .ok()?;
        Some((inotify, path.file_name()?.to_owned()))
    });
    let mut watcher = watcher.flatten();
    let timeout = wait.unwrap_or(if watcher.is_some() {
        RETRY_MAX * 2
    } else {
        RETRY_MAX
    });
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return (Exit::Lost, latest);
        }
        let mut fds = vec![libc::pollfd {
            fd: inbox.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some((inotify, _)) = &watcher {
            fds.push(libc::pollfd {
                fd: inotify.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let ms = i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1);
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd structs for the whole call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if ready < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            std::thread::sleep(left.min(RETRY_FIRST));
            continue;
        }
        if fds[0].revents & libc::POLLIN != 0 {
            for command in inbox.drain() {
                match command {
                    Command::Policy(p) => latest = Some(p),
                    Command::Quit => return (Exit::Quit, latest),
                }
            }
        }
        if let (Some((inotify, name)), Some(entry)) = (&mut watcher, fds.get(1)) {
            if entry.revents & libc::POLLIN != 0 {
                let mut buffer = [0u8; 1024];
                if let Ok(events) = inotify.read_events(&mut buffer) {
                    if events.into_iter().any(|e| e.name == Some(name.as_os_str())) {
                        return (Exit::Lost, latest);
                    }
                }
            }
        }
    }
}

/// One connection to PipeWire, from connect to loss or quit. Returns the latest policy and
/// whether the connection was made.
fn session(
    policy: Policy,
    inbox: &Rc<Inbox>,
    snapshot: &Arc<Mutex<Snapshot>>,
) -> (Exit, Policy, bool) {
    let setup = || -> Result<_, pw::Error> {
        let mainloop = pw::main_loop::MainLoopRc::new(None)?;
        let context = pw::context::ContextRc::new(&mainloop, None)?;
        let core = context.connect_rc(None)?;
        let registry = core.get_registry_rc()?;
        Ok((mainloop, context, core, registry))
    };
    let (mainloop, _context, core, registry) = match setup() {
        Ok(parts) => parts,
        Err(_) => return (Exit::Lost, policy, false),
    };
    let state = Rc::new(RefCell::new(State::new(
        policy,
        core.clone(),
        registry.clone(),
        snapshot.clone(),
    )));
    state.borrow().publish();
    let exit = Rc::new(Cell::new(Exit::Lost));

    let _core_listener = {
        let (state, mainloop) = (Rc::downgrade(&state), mainloop.clone());
        core.add_listener_local()
            .error(move |id, _seq, res, message| {
                // Only a broken connection ends the session; other core errors are about
                // objects that went away between the registry event and the request.
                if id == pw::core::PW_ID_CORE && res == -EPIPE {
                    mainloop.quit();
                    return;
                }
                if id == pw::core::PW_ID_CORE {
                    return;
                }
                log(
                    Priority::Warning,
                    MODULE,
                    "pipewire.refused",
                    &format!("PipeWire refused object {id}: {message} ({res})"),
                );
                if let Some(state) = state.upgrade() {
                    if let Ok(mut s) = state.try_borrow_mut() {
                        s.errors += 1;
                    }
                }
            })
            .register()
    };
    let _registry_listener = {
        let (added, removed) = (Rc::downgrade(&state), Rc::downgrade(&state));
        registry
            .add_listener_local()
            .global(move |global| {
                if let Some(state) = added.upgrade() {
                    State::global(&state, global);
                }
            })
            .global_remove(move |id| {
                if let Some(state) = removed.upgrade() {
                    state.borrow_mut().removed(id);
                }
            })
            .register()
    };
    let commands = {
        let (state, exit, quit) = (state.clone(), exit.clone(), mainloop.clone());
        let (wake, inbox) = (inbox.wake.clone(), inbox.clone());
        mainloop
            .loop_()
            .add_io(wake, pw::spa::support::system::IoFlags::IN, move |_| {
                for command in inbox.drain() {
                    match command {
                        Command::Policy(p) => {
                            let mut s = state.borrow_mut();
                            s.policy = p;
                            s.reconcile();
                        }
                        Command::Quit => {
                            exit.set(Exit::Quit);
                            quit.quit();
                        }
                    }
                }
            })
    };
    log(
        Priority::Info,
        MODULE,
        "pipewire.connected",
        "stream bus is following PipeWire",
    );
    mainloop.run();
    drop(commands);
    let policy = {
        let mut s = state.borrow_mut();
        s.release();
        s.policy.clone()
    };
    if exit.get() == Exit::Quit {
        flush(&mainloop, &core);
    }
    (exit.get(), policy, true)
}

/// Runs the loop until the server has handled everything sent so far (or a second passes), so
/// the links and capture targets released on quit are really gone before the daemon exits.
fn flush(mainloop: &pw::main_loop::MainLoopRc, core: &pw::core::CoreRc) {
    let Ok(seq) = core.sync(0) else {
        return;
    };
    let _done = {
        let quit = mainloop.clone();
        core.add_listener_local()
            .done(move |id, done| {
                if id == pw::core::PW_ID_CORE && done == seq {
                    quit.quit();
                }
            })
            .register()
    };
    let timer = {
        let quit = mainloop.clone();
        mainloop.loop_().add_timer(move |_| quit.quit())
    };
    let _ = timer.update_timer(Some(Duration::from_secs(1)), None);
    mainloop.run();
}

struct Node {
    class: String,
    name: String,
    serial: Option<String>,
    /// Full properties, from the node's info event (the registry only carries a few).
    props: BTreeMap<String, String>,
    _proxy: Option<pw::node::Node>,
    _listener: Option<pw::node::NodeListener>,
}

struct Port {
    node: u32,
    output: bool,
    monitor: bool,
    channel: String,
    index: usize,
}

struct LinkInfo {
    output_node: u32,
    output_port: u32,
    input_node: u32,
    input_port: u32,
}

struct State {
    policy: Policy,
    core: pw::core::CoreRc,
    registry: pw::registry::RegistryRc,
    snapshot: Arc<Mutex<Snapshot>>,
    nodes: BTreeMap<u32, Node>,
    ports: BTreeMap<u32, Port>,
    links: BTreeMap<u32, LinkInfo>,
    /// Links this thread created, by (output port, input port).
    ours: BTreeMap<(u32, u32), pw::link::Link>,
    metadata: Option<(u32, pw::metadata::Metadata)>,
    redirected: BTreeSet<u32>,
    errors: u32,
}

fn dict(props: &pw::spa::utils::dict::DictRef) -> BTreeMap<String, String> {
    props
        .iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

impl State {
    fn new(
        policy: Policy,
        core: pw::core::CoreRc,
        registry: pw::registry::RegistryRc,
        snapshot: Arc<Mutex<Snapshot>>,
    ) -> Self {
        Self {
            policy,
            core,
            registry,
            snapshot,
            nodes: BTreeMap::new(),
            ports: BTreeMap::new(),
            links: BTreeMap::new(),
            ours: BTreeMap::new(),
            metadata: None,
            redirected: BTreeSet::new(),
            errors: 0,
        }
    }

    fn global(
        state: &Rc<RefCell<State>>,
        global: &pw::registry::GlobalObject<&pw::spa::utils::dict::DictRef>,
    ) {
        let Some(props) = global.props else {
            return;
        };
        let get = |key: &str| props.get(key).map(str::to_owned);
        let number = |key: &str| props.get(key).and_then(|v| v.parse::<u32>().ok());
        match global.type_ {
            ObjectType::Node => {
                let class = get("media.class").unwrap_or_default();
                let name = get("node.name").unwrap_or_default();
                let is_bus = name == state.borrow().policy.bus;
                let is_stream = class == OUTPUT_CLASS || class == INPUT_CLASS;
                if !is_bus && !is_stream {
                    return;
                }
                let (proxy, listener) = if is_stream {
                    match Self::watch_node(state, global) {
                        Some((proxy, listener)) => (Some(proxy), Some(listener)),
                        None => return,
                    }
                } else {
                    (None, None)
                };
                let mut s = state.borrow_mut();
                s.nodes.insert(
                    global.id,
                    Node {
                        class,
                        name,
                        serial: get("object.serial"),
                        props: BTreeMap::new(),
                        _proxy: proxy,
                        _listener: listener,
                    },
                );
                s.reconcile();
            }
            ObjectType::Port => {
                let (Some(node), Some(direction)) = (number("node.id"), get("port.direction"))
                else {
                    return;
                };
                let port = Port {
                    node,
                    output: direction == "out",
                    monitor: get("port.monitor").as_deref() == Some("true"),
                    channel: get("audio.channel").unwrap_or_default(),
                    index: number("port.id").unwrap_or(0) as usize,
                };
                let mut s = state.borrow_mut();
                s.ports.insert(global.id, port);
                s.reconcile();
            }
            ObjectType::Link => {
                let parts = (
                    number("link.output.node"),
                    number("link.output.port"),
                    number("link.input.node"),
                    number("link.input.port"),
                );
                if let (Some(output_node), Some(output_port), Some(input_node), Some(input_port)) =
                    parts
                {
                    let mut s = state.borrow_mut();
                    s.links.insert(
                        global.id,
                        LinkInfo {
                            output_node,
                            output_port,
                            input_node,
                            input_port,
                        },
                    );
                    s.publish();
                }
            }
            ObjectType::Metadata if props.get("metadata.name") == Some("default") => {
                let bound = state
                    .borrow()
                    .registry
                    .bind::<pw::metadata::Metadata, _>(global);
                if let Ok(metadata) = bound {
                    let mut s = state.borrow_mut();
                    s.metadata = Some((global.id, metadata));
                    s.redirected.clear();
                    s.reconcile();
                }
            }
            _ => {}
        }
    }

    /// Binds a stream node to read its full properties; they arrive (and change) by `info`.
    fn watch_node(
        state: &Rc<RefCell<State>>,
        global: &pw::registry::GlobalObject<&pw::spa::utils::dict::DictRef>,
    ) -> Option<(pw::node::Node, pw::node::NodeListener)> {
        let proxy: pw::node::Node = state.borrow().registry.bind(global).ok()?;
        let id = global.id;
        let weak: Weak<RefCell<State>> = Rc::downgrade(state);
        let listener = proxy
            .add_listener_local()
            .info(move |info| {
                // Later info events carry the properties only when they changed; the others
                // (state, ports) come with an empty dict that must not wipe what is known.
                if !info.change_mask().contains(pw::node::NodeChangeMask::PROPS) {
                    return;
                }
                let Some(props) = info.props() else {
                    return;
                };
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let mut s = state.borrow_mut();
                if let Some(node) = s.nodes.get_mut(&id) {
                    node.props = dict(props);
                    s.reconcile();
                }
            })
            .register();
        Some((proxy, listener))
    }

    fn removed(&mut self, id: u32) {
        // The metadata drops the keys of a removed subject itself (and refuses them after).
        if self.nodes.remove(&id).is_some() {
            self.redirected.remove(&id);
        }
        if self.ports.remove(&id).is_some() {
            // The server already removed the links on this port; drop our handles to them.
            self.ours
                .retain(|(output, input), _| *output != id && *input != id);
        }
        self.links.remove(&id);
        if self.metadata.as_ref().is_some_and(|(mid, _)| *mid == id) {
            self.metadata = None;
            self.redirected.clear();
        }
        self.reconcile();
    }

    fn bus(&self) -> Option<(u32, &Node)> {
        self.nodes
            .iter()
            .find(|(_, n)| {
                n.name == self.policy.bus && n.class != OUTPUT_CLASS && n.class != INPUT_CLASS
            })
            .map(|(id, n)| (*id, n))
    }

    /// The links the policy wants right now, by (output port, input port).
    fn wanted(&self, bus: u32) -> BTreeSet<(u32, u32)> {
        let inputs: BTreeMap<&str, u32> = self
            .ports
            .iter()
            .filter(|(_, p)| p.node == bus && !p.output)
            .map(|(id, p)| (p.channel.as_str(), *id))
            .collect();
        let mut wanted = BTreeSet::new();
        for (node_id, node) in &self.nodes {
            if node.class != OUTPUT_CLASS || node.props.is_empty() {
                continue;
            }
            if !self.policy.decide(&node.props).include {
                continue;
            }
            let mut outputs: Vec<(u32, &Port)> = self
                .ports
                .iter()
                .filter(|(_, p)| p.node == *node_id && p.output && !p.monitor)
                .map(|(id, p)| (*id, p))
                .collect();
            outputs.sort_by_key(|(_, p)| p.index);
            for (position, (port_id, port)) in outputs.iter().enumerate() {
                for channel in bus_channels(&port.channel, position) {
                    if let Some(input) = inputs.get(channel) {
                        wanted.insert((*port_id, *input));
                    }
                }
            }
        }
        wanted
    }

    fn reconcile(&mut self) {
        let bus = self.bus().map(|(id, n)| (id, n.serial.clone()));
        let wanted = bus
            .as_ref()
            .map(|(id, _)| self.wanted(*id))
            .unwrap_or_default();

        let stale: Vec<(u32, u32)> = self
            .ours
            .keys()
            .filter(|pair| !wanted.contains(pair))
            .copied()
            .collect();
        for pair in stale {
            if let Some(link) = self.ours.remove(&pair) {
                let _ = self.core.destroy_object(link);
            }
        }
        for (output, input) in wanted {
            if self.ours.contains_key(&(output, input)) {
                continue;
            }
            let exists = self
                .links
                .values()
                .any(|l| l.output_port == output && l.input_port == input);
            if exists {
                continue;
            }
            let (Some(out_port), Some(in_port)) = (self.ports.get(&output), self.ports.get(&input))
            else {
                continue;
            };
            let props = pw::properties::properties! {
                "link.output.node" => out_port.node.to_string(),
                "link.output.port" => output.to_string(),
                "link.input.node" => in_port.node.to_string(),
                "link.input.port" => input.to_string(),
                "object.linger" => "false",
                "link.passive" => "true",
            };
            match self
                .core
                .create_object::<pw::link::Link>("link-factory", &props)
            {
                Ok(link) => {
                    self.ours.insert((output, input), link);
                }
                Err(e) => {
                    self.errors += 1;
                    log(
                        Priority::Warning,
                        MODULE,
                        "link.failed",
                        &format!("could not create link {output} -> {input}: {e}"),
                    );
                }
            }
        }
        self.redirect(bus.and_then(|(_, serial)| serial));
        self.publish();
    }

    /// Points listed "system audio" captures at the bus, and gives back the ones no longer listed.
    fn redirect(&mut self, bus_serial: Option<String>) {
        let Some((_, metadata)) = &self.metadata else {
            return;
        };
        for (id, node) in &self.nodes {
            if node.class != INPUT_CLASS || node.props.is_empty() {
                continue;
            }
            let wants = bus_serial.is_some() && self.policy.redirects(&node.props);
            let has = self.redirected.contains(id);
            if wants && !has {
                metadata.set_property(*id, "target.object", Some("Spa:Id"), bus_serial.as_deref());
                self.redirected.insert(*id);
                log(
                    Priority::Info,
                    MODULE,
                    "capture.redirected",
                    &format!(
                        "system audio capture of {} now goes to the bus",
                        app_key(&node.props).unwrap_or_else(|| id.to_string())
                    ),
                );
            } else if !wants && has {
                metadata.set_property(*id, "target.object", None, None);
                self.redirected.remove(id);
            }
        }
    }

    fn publish(&self) {
        let bus = self.bus().map(|(id, node)| {
            let consumers = self
                .links
                .values()
                .filter(|l| l.output_node == id)
                .map(|l| {
                    self.nodes
                        .get(&l.input_node)
                        .and_then(|n| app_key(&n.props))
                        .unwrap_or_else(|| l.input_node.to_string())
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            BusStatus {
                node: id,
                name: node.name.clone(),
                inputs: self
                    .ports
                    .values()
                    .filter(|p| p.node == id && !p.output)
                    .count(),
                consumers,
            }
        });
        let bus_id = bus.as_ref().map(|b| b.node);
        let mut apps = Vec::new();
        let mut captures = Vec::new();
        for (id, node) in &self.nodes {
            if node.props.is_empty() {
                continue;
            }
            let app = app_key(&node.props).unwrap_or_else(|| node.name.clone());
            if node.class == OUTPUT_CLASS {
                let links = self
                    .links
                    .values()
                    .filter(|l| l.output_node == *id && Some(l.input_node) == bus_id)
                    .count();
                apps.push(AppStatus {
                    node: *id,
                    app,
                    media: node.props.get("media.name").cloned().unwrap_or_default(),
                    decision: self.policy.decide(&node.props),
                    links,
                });
            } else if node.class == INPUT_CLASS
                && node.props.get("stream.capture.sink").map(String::as_str) == Some("true")
            {
                captures.push(CaptureStatus {
                    node: *id,
                    app,
                    redirected: self.redirected.contains(id),
                });
            }
        }
        if let Ok(mut s) = self.snapshot.lock() {
            *s = Snapshot {
                connected: true,
                bus,
                apps,
                captures,
                errors: self.errors,
            };
        }
    }

    /// Drops every link and capture target this thread set, before the connection goes away.
    fn release(&mut self) {
        for (_, link) in std::mem::take(&mut self.ours) {
            let _ = self.core.destroy_object(link);
        }
        if let Some((_, metadata)) = &self.metadata {
            for id in std::mem::take(&mut self.redirected) {
                metadata.set_property(id, "target.object", None, None);
            }
        }
    }
}
