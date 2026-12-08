//! Hyprland events: the event socket (`.socket2.sock`) delivers `openwindow`, `closewindow`,
//! `windowtitle` and `monitoradded`, and the window `pid` comes from the request socket
//! (`j/clients`). Every (re)connection becomes an `Event::Connected` carrying the request socket,
//! so the windows that are already open can be scanned. Without Hyprland, or after it exits, it
//! waits for the instance directory to reappear through inotify, with no periodic polling.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use featheryone::log::{log, Priority};
use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;

const EVENTS: &str = ".socket2.sock";
const REQUESTS: &str = ".socket.sock";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowOpened {
    /// As in `j/clients`: `0x` + hexadecimal.
    pub address: String,
    pub class: String,
    pub title: String,
    pub pid: Option<u32>,
}

/// An event from socket2 that the daemon uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// (Re)connected to a Hyprland instance; the value is the request socket path, used to scan
    /// the windows that were already open.
    Connected(PathBuf),
    Open(WindowOpened),
    Close(String),
    /// A window title changed: the game decision is redone while the window is re-checked (TF2's
    /// "Loader Authentication").
    Title(String),
    /// A monitor was added: monitors are queried again to route whatever was left without the
    /// main one.
    MonitorAdded,
    MonitorRemoved,
}

/// `openwindow>>ADDRESS,WORKSPACE,CLASS,TITLE` (the title may contain commas).
pub fn parse_open(line: &str) -> Option<(String, String, String)> {
    let data = line.strip_prefix("openwindow>>")?;
    let mut fields = data.splitn(4, ',');
    let address = fields.next()?;
    let _workspace = fields.next()?;
    let class = fields.next()?;
    let title = fields.next().unwrap_or_default();
    Some((format!("0x{address}"), class.to_owned(), title.to_owned()))
}

/// `closewindow>>ADDRESS`.
pub fn parse_close(line: &str) -> Option<String> {
    let address = line.strip_prefix("closewindow>>")?;
    Some(format!("0x{address}"))
}

/// `windowtitle>>ADDRESS,TITLE` and `windowtitlev2`: only the address matters, the rest of the
/// decision comes from `j/clients` at that moment.
pub fn parse_title(line: &str) -> Option<String> {
    let data = line
        .strip_prefix("windowtitle>>")
        .or_else(|| line.strip_prefix("windowtitlev2>>"))?;
    Some(format!("0x{}", data.split(',').next().unwrap_or("")))
}

/// Any `monitorremoved...`.
pub fn is_monitor_removed(line: &str) -> bool {
    line.split(">>")
        .next()
        .is_some_and(|name| name.starts_with("monitorremoved"))
}

/// Any `monitoradded...`.
pub fn is_monitor_added(line: &str) -> bool {
    line.split(">>")
        .next()
        .is_some_and(|name| name.starts_with("monitoradded"))
}

pub struct Hyprland {
    hypr_dir: PathBuf,
    signature: Option<OsString>,
    connected: Option<(PathBuf, Lines<BufReader<UnixStream>>)>,
    warned: bool,
}

impl Hyprland {
    /// `runtime` is `XDG_RUNTIME_DIR`; `signature` is the inherited `HYPRLAND_INSTANCE_SIGNATURE`.
    pub fn new(runtime: &Path, signature: Option<OsString>) -> Self {
        Self {
            hypr_dir: runtime.join("hypr"),
            signature,
            connected: None,
            warned: false,
        }
    }

    pub async fn next_event(&mut self) -> Event {
        loop {
            let Some((instance, events)) = self.connected.as_mut() else {
                self.connect().await;
                // The initial scan runs on every (re)connection, with the request socket at hand.
                let requests = self
                    .connected
                    .as_ref()
                    .map(|(instance, _)| instance.join(REQUESTS));
                if let Some(requests) = requests {
                    return Event::Connected(requests);
                }
                continue;
            };
            match events.next_line().await {
                Ok(Some(line)) => {
                    if let Some((address, class, title)) = parse_open(&line) {
                        let pid = client_pid(instance, &address).await;
                        return Event::Open(WindowOpened {
                            address,
                            class,
                            title,
                            pid,
                        });
                    }
                    if let Some(address) = parse_close(&line) {
                        return Event::Close(address);
                    }
                    if let Some(address) = parse_title(&line) {
                        return Event::Title(address);
                    }
                    if is_monitor_added(&line) {
                        return Event::MonitorAdded;
                    }
                    if is_monitor_removed(&line) {
                        return Event::MonitorRemoved;
                    }
                }
                Ok(None) | Err(_) => {
                    self.connected = None;
                    log(
                        Priority::Info,
                        "core",
                        "hyprland.disconnected",
                        "Hyprland closed the event socket; waiting for it to come back",
                    );
                }
            }
        }
    }

    async fn connect(&mut self) {
        loop {
            for instance in self.candidates() {
                if let Ok(stream) = UnixStream::connect(instance.join(EVENTS)).await {
                    log(
                        Priority::Info,
                        "core",
                        "hyprland.connected",
                        &format!("Hyprland events at {}", instance.display()),
                    );
                    self.warned = false;
                    self.connected = Some((instance, BufReader::new(stream).lines()));
                    return;
                }
            }
            if !self.warned {
                self.warned = true;
                log(
                    Priority::Warning,
                    "core",
                    "hyprland.unavailable",
                    &format!(
                        "no Hyprland at {}: windows are not tracked until it shows up",
                        self.hypr_dir.display()
                    ),
                );
            }
            if let Err(e) = self.wait_for_change().await {
                log(
                    Priority::Warning,
                    "core",
                    "hyprland.watch-failed",
                    &format!("cannot wait for Hyprland to show up: {e}"),
                );
                std::future::pending::<()>().await;
            }
        }
    }

    /// The inherited instance first; then the others, newest to oldest.
    fn candidates(&self) -> Vec<PathBuf> {
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&self.hypr_dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|dir| dir.join(EVENTS).exists())
            .map(|dir| {
                let modified = dir
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (modified, dir)
            })
            .collect();
        found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
        let mut ordered: Vec<PathBuf> = found.into_iter().map(|(_, dir)| dir).collect();
        if let Some(signature) = &self.signature {
            let inherited = self.hypr_dir.join(signature);
            if let Some(i) = ordered.iter().position(|d| *d == inherited) {
                let dir = ordered.remove(i);
                ordered.insert(0, dir);
            }
        }
        ordered
    }

    /// Waits for any change in the `hypr/` directory (or in the runtime directory, if it does
    /// not exist yet) and in the instance directories that already exist, where the sockets
    /// appear.
    async fn wait_for_change(&self) -> io::Result<()> {
        let inotify = Inotify::init()?;
        let mask = WatchMask::CREATE | WatchMask::MOVED_TO | WatchMask::DELETE_SELF;
        let mut watches = inotify.watches();
        if self.hypr_dir.is_dir() {
            watches.add(&self.hypr_dir, mask)?;
            for entry in std::fs::read_dir(&self.hypr_dir)?.flatten() {
                if entry.path().is_dir() {
                    watches.add(entry.path(), mask)?;
                }
            }
        } else if let Some(runtime) = self.hypr_dir.parent() {
            watches.add(runtime, mask)?;
        }
        let mut events = inotify.into_event_stream(vec![0u8; 1024])?;
        // Something may have appeared between the last attempt and the watch: check before sleeping.
        if !self.candidates().is_empty() {
            return Ok(());
        }
        match events.next().await {
            Some(event) => event.map(|_| ()),
            None => Err(io::Error::other("inotify ended")),
        }
    }
}

/// The window `pid` from `j/clients`; none if there is no reply or no such window.
async fn client_pid(instance: &Path, address: &str) -> Option<u32> {
    let mut stream = UnixStream::connect(instance.join(REQUESTS)).await.ok()?;
    stream.write_all(b"j/clients").await.ok()?;
    // Close the write side before reading, like hyprctl: the server replies and ends.
    stream.shutdown().await.ok()?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).await.ok()?;
    let clients: Value = serde_json::from_slice(&reply).ok()?;
    clients
        .as_array()?
        .iter()
        .find(|c| c["address"] == address)
        .and_then(|c| c["pid"].as_u64())
        .and_then(|pid| u32::try_from(pid).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::net::UnixListener;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    #[test]
    fn open_window_lines_are_parsed_and_others_ignored() {
        assert_eq!(
            parse_open("openwindow>>55d1a2b3,1,kitty,~"),
            Some(("0x55d1a2b3".into(), "kitty".into(), "~".into()))
        );
        assert_eq!(
            parse_open("openwindow>>aa,2,steam_app_440,Team Fortress 2, again"),
            Some((
                "0xaa".into(),
                "steam_app_440".into(),
                "Team Fortress 2, again".into()
            ))
        );
        assert_eq!(parse_open("closewindow>>55d1a2b3"), None);
        assert_eq!(parse_open("openwindow>>no-fields"), None);
    }

    #[test]
    fn close_window_lines_carry_the_address() {
        assert_eq!(
            parse_close("closewindow>>55d1a2b3"),
            Some("0x55d1a2b3".into())
        );
        assert_eq!(parse_close("openwindow>>55,1,kitty,~"), None);
        assert_eq!(parse_close("closewindow"), None);
    }

    #[test]
    fn title_and_monitor_lines_become_events() {
        assert_eq!(
            parse_title("windowtitle>>55d1,New title"),
            Some("0x55d1".into())
        );
        assert_eq!(
            parse_title("windowtitlev2>>55d1,1,New title"),
            Some("0x55d1".into())
        );
        assert_eq!(parse_title("openwindow>>55d1,1,kitty,~"), None);
        assert!(is_monitor_added("monitoradded>>DP-2"));
        assert!(is_monitor_added("monitoraddedv2>>2,DP-2,desc"));
        assert!(!is_monitor_added("monitorremoved>>DP-2"));
        assert!(is_monitor_removed("monitorremovedv2>>2,DP-2,desc"));
        assert!(!is_monitor_removed("monitoradded>>DP-2"));
        assert!(!is_monitor_added("windowtitle>>55d1,x"));
    }

    /// Fake Hyprland: answers `j/clients` with `clients` and sends the lines received on the
    /// channel to the event socket of whoever connects.
    struct FakeHyprland {
        lines: mpsc::UnboundedSender<String>,
        tasks: Vec<tokio::task::JoinHandle<()>>,
    }

    impl FakeHyprland {
        fn start(instance: &Path, clients: Value) -> Self {
            std::fs::create_dir_all(instance).unwrap();
            let requests = UnixListener::bind(instance.join(REQUESTS)).unwrap();
            let events = UnixListener::bind(instance.join(EVENTS)).unwrap();
            let (lines, mut rx) = mpsc::unbounded_channel::<String>();
            let answer = clients.to_string();
            let requests_task = tokio::spawn(async move {
                while let Ok((mut stream, _)) = requests.accept().await {
                    let mut buf = [0u8; 64];
                    let _ = stream.read(&mut buf).await;
                    let _ = stream.write_all(answer.as_bytes()).await;
                }
            });
            let events_task = tokio::spawn(async move {
                if let Ok((mut stream, _)) = events.accept().await {
                    while let Some(line) = rx.recv().await {
                        if stream
                            .write_all(format!("{line}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
            Self {
                lines,
                tasks: vec![requests_task, events_task],
            }
        }

        fn send(&self, line: &str) {
            self.lines.send(line.to_owned()).unwrap();
        }

        fn stop(self, instance: &Path) {
            for task in self.tasks {
                task.abort();
            }
            std::fs::remove_dir_all(instance).unwrap();
        }
    }

    async fn next(hypr: &mut Hyprland) -> Event {
        timeout(Duration::from_secs(5), hypr.next_event())
            .await
            .expect("no event arrived")
    }

    #[tokio::test]
    async fn connecting_delivers_the_requests_socket_then_the_windows() {
        let runtime = tempfile::tempdir().unwrap();
        let instance = runtime.path().join("hypr/abc");
        let fake = FakeHyprland::start(
            &instance,
            serde_json::json!([{"address": "0xbb20", "pid": 4242, "class": "helium"}]),
        );
        let mut hypr = Hyprland::new(runtime.path(), Some("abc".into()));
        assert_eq!(
            next(&mut hypr).await,
            Event::Connected(instance.join(REQUESTS))
        );
        fake.send("activewindow>>kitty,~");
        fake.send("openwindow>>bb20,2,helium,New tab");
        assert_eq!(
            next(&mut hypr).await,
            Event::Open(WindowOpened {
                address: "0xbb20".into(),
                class: "helium".into(),
                title: "New tab".into(),
                pid: Some(4242),
            })
        );
        fake.send("closewindow>>bb20");
        assert_eq!(next(&mut hypr).await, Event::Close("0xbb20".into()));
        fake.send("windowtitle>>bb20,Another title");
        assert_eq!(next(&mut hypr).await, Event::Title("0xbb20".into()));
        fake.send("monitoraddedv2>>2,HDMI-A-1");
        assert_eq!(next(&mut hypr).await, Event::MonitorAdded);
    }

    #[tokio::test]
    async fn it_reconnects_when_hyprland_comes_back() {
        let runtime = tempfile::tempdir().unwrap();
        let first = runtime.path().join("hypr/first");
        let fake = FakeHyprland::start(&first, serde_json::json!([]));
        let mut hypr = Hyprland::new(runtime.path(), None);
        assert!(matches!(next(&mut hypr).await, Event::Connected(_)));
        fake.send("openwindow>>1,1,kitty,a");
        assert!(matches!(next(&mut hypr).await, Event::Open(w) if w.class == "kitty"));
        fake.stop(&first);

        let second = runtime.path().join("hypr/second");
        let waiting = tokio::spawn(async move {
            assert!(matches!(next(&mut hypr).await, Event::Connected(_)));
            next(&mut hypr).await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let fake = FakeHyprland::start(&second, serde_json::json!([{"address": "0x2", "pid": 7}]));
        tokio::time::sleep(Duration::from_millis(200)).await;
        fake.send("openwindow>>2,1,steam,Steam");
        let Event::Open(window) = waiting.await.unwrap() else {
            panic!("expected a window");
        };
        assert_eq!((window.class.as_str(), window.pid), ("steam", Some(7)));
    }

    #[tokio::test]
    async fn without_hyprland_it_waits_for_the_runtime_dir_to_get_one() {
        let runtime = tempfile::tempdir().unwrap();
        let mut hypr = Hyprland::new(runtime.path(), None);
        let instance = runtime.path().join("hypr/late");
        let waiting = tokio::spawn(async move {
            assert!(matches!(next(&mut hypr).await, Event::Connected(_)));
            next(&mut hypr).await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let fake = FakeHyprland::start(&instance, serde_json::json!([]));
        tokio::time::sleep(Duration::from_millis(200)).await;
        fake.send("openwindow>>3,1,kitty,b");
        assert!(matches!(waiting.await.unwrap(), Event::Open(w) if w.class == "kitty"));
    }
}
