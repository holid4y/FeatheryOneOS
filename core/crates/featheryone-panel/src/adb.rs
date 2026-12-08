//! The ADB bridge: watches devices through the ADB server's `host:track-devices` and prepares
//! each device that has the panel app (port reverse, token, launching the app). The ADB server
//! is started by `adb` itself when it is down; with no polling, the daemon only wakes up when the
//! device list changes.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use featheryone::log::{log, Priority};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::token::TokenStore;

pub const DEFAULT_SERVER_PORT: u16 = 5037;
const MODULE: &str = "panel";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// adb sends messages of a few lines; an absurd size means a broken protocol.
const MAX_MESSAGE: usize = 16 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum AdbError {
    #[error("adb: {0}")]
    Protocol(String),
    #[error("adb: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Command(String),
    /// The `adb` program does not exist: without it there is nothing to watch or retry.
    #[error("{0}")]
    Missing(String),
    #[error("{0}")]
    Token(#[from] crate::token::TokenError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub state: String,
}

impl Device {
    pub fn is_ready(&self) -> bool {
        self.state == "device"
    }
}

/// The request to the server: the length as 4 hexadecimal digits, then the service.
pub fn encode_request(service: &str) -> Vec<u8> {
    format!("{:04x}{service}", service.len()).into_bytes()
}

/// The serial ends up in command arguments: only the characters adb uses.
fn valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 128
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-' | b'_'))
}

/// The `serial<TAB>state` lines of a `track-devices` message.
pub fn parse_devices(payload: &str) -> Vec<Device> {
    payload
        .lines()
        .filter_map(|line| {
            let (serial, state) = line.split_once('\t')?;
            valid_serial(serial).then(|| Device {
                serial: serial.to_owned(),
                state: state.trim().to_owned(),
            })
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Stage {
    Status,
    Messages,
}

/// Decodes the `track-devices` stream: `OKAY` (or `FAIL` and the reason) and then messages made
/// of a 4-digit hexadecimal length plus the text, in chunks of any size.
#[derive(Debug)]
pub struct TrackDecoder {
    buf: Vec<u8>,
    stage: Stage,
}

impl Default for TrackDecoder {
    fn default() -> Self {
        Self {
            buf: Vec::new(),
            stage: Stage::Status,
        }
    }
}

impl TrackDecoder {
    /// Each complete message the chunk finished, as a whole list of devices.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Vec<Device>>, AdbError> {
        self.buf.extend_from_slice(bytes);
        let mut lists = Vec::new();
        loop {
            if self.stage == Stage::Status {
                if self.buf.len() < 4 {
                    break;
                }
                let status: Vec<u8> = self.buf.drain(..4).collect();
                match status.as_slice() {
                    b"OKAY" => self.stage = Stage::Messages,
                    b"FAIL" => {
                        let reason = match self.take_message()? {
                            Some(text) => text,
                            None => {
                                // The reason has not fully arrived: put FAIL back in the buffer.
                                let mut again = b"FAIL".to_vec();
                                again.append(&mut self.buf);
                                self.buf = again;
                                break;
                            }
                        };
                        return Err(AdbError::Protocol(format!("the server refused: {reason}")));
                    }
                    other => {
                        return Err(AdbError::Protocol(format!(
                            "unexpected response: {:?}",
                            String::from_utf8_lossy(other)
                        )))
                    }
                }
            }
            match self.take_message()? {
                Some(text) => lists.push(parse_devices(&text)),
                None => break,
            }
        }
        Ok(lists)
    }

    /// A length + text message, if it has already arrived whole.
    fn take_message(&mut self) -> Result<Option<String>, AdbError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let length = std::str::from_utf8(&self.buf[..4])
            .ok()
            .and_then(|hex| usize::from_str_radix(hex, 16).ok())
            .ok_or_else(|| AdbError::Protocol("invalid message length".into()))?;
        if length > MAX_MESSAGE {
            return Err(AdbError::Protocol(format!("message of {length} bytes")));
        }
        if self.buf.len() < 4 + length {
            return Ok(None);
        }
        let body: Vec<u8> = self.buf.drain(..4 + length).skip(4).collect();
        Ok(Some(String::from_utf8_lossy(&body).into_owned()))
    }
}

/// The output of an `adb` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbOutput {
    pub success: bool,
    pub stdout: String,
}

pub type AdbFuture<'a> = Pin<Box<dyn Future<Output = Result<AdbOutput, AdbError>> + Send + 'a>>;

/// Whatever runs `adb` (the system client; in tests, a fake).
pub trait AdbRunner: Send + Sync {
    /// `adb [-s serial] args...`
    fn run<'a>(&'a self, serial: Option<&'a str>, args: &'a [&'a str]) -> AdbFuture<'a>;
}

pub struct SystemAdb {
    pub program: PathBuf,
    pub server_port: u16,
}

impl AdbRunner for SystemAdb {
    fn run<'a>(&'a self, serial: Option<&'a str>, args: &'a [&'a str]) -> AdbFuture<'a> {
        Box::pin(async move {
            let mut command = tokio::process::Command::new(&self.program);
            command
                .arg("-P")
                .arg(self.server_port.to_string())
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if let Some(serial) = serial {
                command.arg("-s").arg(serial);
            }
            command.args(args);
            let output = tokio::time::timeout(COMMAND_TIMEOUT, command.output())
                .await
                .map_err(|_| AdbError::Command(format!("adb {} took too long", args.join(" "))))?
                .map_err(|e| {
                    let why = format!("could not run {}: {e}", self.program.display());
                    if e.kind() == std::io::ErrorKind::NotFound {
                        AdbError::Missing(why)
                    } else {
                        AdbError::Command(why)
                    }
                })?;
            Ok(AdbOutput {
                success: output.status.success(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            })
        })
    }
}

/// The app the device needs to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelApp {
    pub package: String,
    pub port: u16,
    /// With the panel on the local network: the kernel's address table (`/proc/net/fib_trie`)
    /// the IPs the app uses over Wi-Fi come from. `None` = cable only (adb reverse).
    pub lan_addresses: Option<std::path::PathBuf>,
}

/// The private IPv4 addresses of this PC in the kernel's `fib_trie` table (a `|-- a.b.c.d` line
/// followed by `/32 host LOCAL`), without repeats: the home network (192.168/16) first, then
/// 10/8 and 172.16/12. Loopback and the tailnet are left out (the tablet does not use Tailscale).
pub fn lan_addresses(fib_trie: &str) -> Vec<std::net::Ipv4Addr> {
    let mut found: Vec<std::net::Ipv4Addr> = Vec::new();
    let mut last: Option<std::net::Ipv4Addr> = None;
    for line in fib_trie.lines() {
        let text = line.trim();
        if let Some(rest) = text.strip_prefix("|-- ") {
            last = rest.parse().ok();
        } else if text.starts_with("/32 host LOCAL") {
            if let Some(ip) = last.take() {
                if ip.is_private() && !found.contains(&ip) {
                    found.push(ip);
                }
            }
        }
    }
    found.sort_by_key(|ip| match ip.octets() {
        [192, 168, ..] => 0,
        [10, ..] => 1,
        _ => 2,
    });
    found
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The device does not have the app: nothing was done on it.
    NoApp,
    /// Reverse done and pairing delivered (Android hands it to the open panel, no restart).
    Ready,
}

/// Prepares a device in the `device` state: checks for the app, redoes the reverse, ensures a
/// token and launches the app.
pub async fn prepare_device(
    runner: &dyn AdbRunner,
    tokens: &Mutex<TokenStore>,
    app: &PanelApp,
    serial: &str,
) -> Result<Outcome, AdbError> {
    let path = runner
        .run(Some(serial), &["shell", "pm", "path", &app.package])
        .await?;
    // Old adbd does not pass the shell's exit code through: what counts is the `package:` text.
    if !path.stdout.contains("package:") {
        return Ok(Outcome::NoApp);
    }
    let port = format!("tcp:{}", app.port);
    let reverse = runner.run(Some(serial), &["reverse", &port, &port]).await?;
    if !reverse.success {
        return Err(AdbError::Command(format!(
            "adb reverse {port} failed on {serial}"
        )));
    }
    let token = {
        let mut store = tokens.lock().unwrap_or_else(PoisonError::into_inner);
        match store.current(serial) {
            Some(token) => token.to_owned(),
            None => {
                let created = featheryone::status::local_naive(SystemTime::now());
                store.rotate(serial, &created)?
            }
        }
    };
    // The pairing is always sent, even with the panel on screen: the app is singleTask and
    // receives the new data (port, token, network addresses) through onNewIntent, without
    // restarting. Checking the screen first cost a `dumpsys` that hangs adbd on some tablets.
    let component = format!("{}/.MainActivity", app.package);
    let port_text = app.port.to_string();
    // Over Wi-Fi the app needs the PC's IPs on the local network; they go along with the pairing.
    let hosts = app
        .lan_addresses
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|table| {
            lan_addresses(&table)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        })
        .filter(|hosts| !hosts.is_empty());
    let mut args = vec![
        "shell", "am", "start", "-n", &component, "--ei", "port", &port_text, "--es", "token",
        &token,
    ];
    if let Some(hosts) = &hosts {
        args.extend(["--es", "hosts", hosts]);
    }
    let started = runner.run(Some(serial), &args).await?;
    if started.stdout.contains("Error") {
        return Err(AdbError::Command(format!(
            "am start did not open the app on {serial}: {}",
            started.stdout.trim()
        )));
    }
    Ok(Outcome::Ready)
}

#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub server_port: u16,
    pub app: PanelApp,
    pub retry_first: Duration,
    pub retry_max: Duration,
}

impl WatchConfig {
    pub fn new(server_port: u16, app: PanelApp) -> Self {
        Self {
            server_port,
            app,
            retry_first: Duration::from_secs(2),
            retry_max: Duration::from_secs(300),
        }
    }
}

/// What each device has already received on this connection to the ADB server, and which failed.
#[derive(Default)]
struct Fleet {
    ready: HashSet<String>,
    /// Devices in `device` that failed: when to retry and the current wait.
    failed: HashMap<String, (Instant, Duration)>,
}

impl Fleet {
    fn due(&self) -> Option<Instant> {
        self.failed.values().map(|(at, _)| *at).min()
    }
}

/// Connects to the ADB server; if nobody answers, `adb start-server` starts it.
async fn connect_or_start(runner: &dyn AdbRunner, port: u16) -> Result<TcpStream, AdbError> {
    let connect = || async {
        tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
            .await
            .ok()
            .and_then(Result::ok)
    };
    if let Some(stream) = connect().await {
        return Ok(stream);
    }
    let started = runner.run(None, &["start-server"]).await?;
    if !started.success {
        return Err(AdbError::Command(
            "adb start-server exited with an error".into(),
        ));
    }
    log(
        Priority::Info,
        MODULE,
        "adb.server-started",
        "ADB server started",
    );
    connect().await.ok_or_else(|| {
        AdbError::Command("the ADB server did not accept connections after starting".into())
    })
}

/// Watches the ADB server: reconnects with growing backoff when it is down. Without the `adb`
/// program installed there is nothing to retry, and the watcher ends (one log line) instead of
/// waking the daemon up from time to time for nothing.
pub async fn watch(
    runner: Arc<dyn AdbRunner>,
    tokens: Arc<Mutex<TokenStore>>,
    config: WatchConfig,
) {
    let mut delay = config.retry_first;
    loop {
        match connect_or_start(runner.as_ref(), config.server_port).await {
            Ok(stream) => {
                delay = config.retry_first;
                session_on(stream, &runner, &tokens, &config).await;
            }
            Err(AdbError::Missing(why)) => {
                log(
                    Priority::Warning,
                    MODULE,
                    "adb.missing",
                    &format!("{why}; the panel will not open the tablet app"),
                );
                return;
            }
            Err(why) => log(
                Priority::Warning,
                MODULE,
                "adb.unavailable",
                &format!("no ADB server ({why}); retrying in {delay:?}"),
            ),
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(config.retry_max);
    }
}

/// One connection to the server: requests `track-devices` and follows the lists until it drops.
async fn session_on(
    mut stream: TcpStream,
    runner: &Arc<dyn AdbRunner>,
    tokens: &Arc<Mutex<TokenStore>>,
    config: &WatchConfig,
) {
    if let Err(e) = stream
        .write_all(&encode_request("host:track-devices"))
        .await
    {
        log(
            Priority::Warning,
            MODULE,
            "adb.request-failed",
            &format!("could not request the devices from ADB: {e}"),
        );
        return;
    }
    let result = follow(stream, runner.as_ref(), tokens, &config.app, config).await;
    match result {
        Ok(()) => log(
            Priority::Info,
            MODULE,
            "adb.disconnected",
            "the ADB server closed the connection",
        ),
        Err(e) => log(
            Priority::Warning,
            MODULE,
            "adb.stream-failed",
            &format!("the ADB device stream broke: {e}"),
        ),
    }
}

/// The loop of one connection: each new list prepares the newly arrived devices, and the ones that
/// failed are retried with growing backoff.
pub async fn follow<R: AsyncRead + Unpin>(
    mut reader: R,
    runner: &dyn AdbRunner,
    tokens: &Mutex<TokenStore>,
    app: &PanelApp,
    config: &WatchConfig,
) -> Result<(), AdbError> {
    let mut fleet = Fleet::default();
    let mut decoder = TrackDecoder::default();
    let mut chunk = [0u8; 4096];
    loop {
        let wait_for_retry = async {
            match fleet.due() {
                Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            read = reader.read(&mut chunk) => {
                let n = read?;
                if n == 0 {
                    return Ok(());
                }
                for list in decoder.feed(&chunk[..n])? {
                    apply_list(&mut fleet, list, runner, tokens, app, config).await;
                }
            }
            () = wait_for_retry => {
                retry_failed(&mut fleet, runner, tokens, app, config).await;
            }
        }
    }
}

async fn apply_list(
    fleet: &mut Fleet,
    list: Vec<Device>,
    runner: &dyn AdbRunner,
    tokens: &Mutex<TokenStore>,
    app: &PanelApp,
    config: &WatchConfig,
) {
    let present: HashSet<String> = list
        .iter()
        .filter(|d| d.is_ready())
        .map(|d| d.serial.clone())
        .collect();
    // Whatever left the list (or stopped being in `device`) is prepared again when it returns.
    fleet.ready.retain(|s| present.contains(s));
    fleet.failed.retain(|s, _| present.contains(s));
    for device in list.iter().filter(|d| d.is_ready()) {
        if fleet.ready.contains(&device.serial) || fleet.failed.contains_key(&device.serial) {
            continue;
        }
        prepare(fleet, &device.serial, runner, tokens, app, config).await;
    }
}

async fn retry_failed(
    fleet: &mut Fleet,
    runner: &dyn AdbRunner,
    tokens: &Mutex<TokenStore>,
    app: &PanelApp,
    config: &WatchConfig,
) {
    let now = Instant::now();
    let due: Vec<String> = fleet
        .failed
        .iter()
        .filter(|(_, (at, _))| *at <= now)
        .map(|(serial, _)| serial.clone())
        .collect();
    for serial in due {
        prepare(fleet, &serial, runner, tokens, app, config).await;
    }
}

async fn prepare(
    fleet: &mut Fleet,
    serial: &str,
    runner: &dyn AdbRunner,
    tokens: &Mutex<TokenStore>,
    app: &PanelApp,
    config: &WatchConfig,
) {
    let next_wait = |fleet: &Fleet| {
        fleet
            .failed
            .get(serial)
            .map_or(config.retry_first, |(_, previous)| {
                (*previous * 2).min(config.retry_max)
            })
    };
    match prepare_device(runner, tokens, app, serial).await {
        Ok(Outcome::Ready) => {
            fleet.failed.remove(serial);
            fleet.ready.insert(serial.to_owned());
            log(
                Priority::Info,
                MODULE,
                "adb.ready",
                &format!("panel paired on the device (port {})", app.port),
            );
        }
        // Right after boot the tablet's `pm` does not answer yet and the app looks missing; the
        // app may also be installed later. Look again, further apart each time.
        Ok(Outcome::NoApp) => {
            let wait = next_wait(fleet);
            if !fleet.failed.contains_key(serial) {
                log(
                    Priority::Info,
                    MODULE,
                    "adb.no-app",
                    &format!(
                        "device without the panel app ({}); checking again in {wait:?}",
                        app.package
                    ),
                );
            }
            fleet
                .failed
                .insert(serial.to_owned(), (Instant::now() + wait, wait));
        }
        Err(e) => {
            let wait = next_wait(fleet);
            log(
                Priority::Warning,
                MODULE,
                "adb.prepare-failed",
                &format!("could not prepare the device: {e}; retrying in {wait:?}"),
            );
            fleet
                .failed
                .insert(serial.to_owned(), (Instant::now() + wait, wait));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    fn frame(text: &str) -> Vec<u8> {
        format!("{:04x}{text}", text.len()).into_bytes()
    }

    fn okay(lists: &[&str]) -> Vec<u8> {
        let mut bytes = b"OKAY".to_vec();
        for list in lists {
            bytes.extend(frame(list));
        }
        bytes
    }

    #[test]
    fn requests_carry_a_four_digit_hex_length() {
        assert_eq!(
            encode_request("host:track-devices"),
            b"0012host:track-devices"
        );
        assert_eq!(encode_request("host:version"), b"000chost:version");
    }

    #[test]
    fn decoder_reads_okay_then_one_list_per_message() {
        let mut decoder = TrackDecoder::default();
        let lists = decoder
            .feed(&okay(&[
                "SER1\tdevice\nSER2\toffline\n",
                "",
                "SER1\tdevice\n",
            ]))
            .unwrap();
        assert_eq!(lists.len(), 3);
        assert_eq!(
            lists[0],
            vec![
                Device {
                    serial: "SER1".into(),
                    state: "device".into()
                },
                Device {
                    serial: "SER2".into(),
                    state: "offline".into()
                },
            ]
        );
        assert!(lists[1].is_empty(), "0000 is the empty list");
        assert_eq!(lists[2].len(), 1);
    }

    #[test]
    fn decoder_survives_any_split_of_the_stream() {
        let stream = okay(&["A1\tdevice\nB2\tunauthorized\n", "A1\tdevice\n"]);
        for cut in 0..=stream.len() {
            let mut decoder = TrackDecoder::default();
            let mut lists = decoder.feed(&stream[..cut]).unwrap();
            lists.extend(decoder.feed(&stream[cut..]).unwrap());
            assert_eq!(lists.len(), 2, "cut at {cut}");
        }
        let mut decoder = TrackDecoder::default();
        let mut lists = Vec::new();
        for byte in &stream {
            lists.extend(decoder.feed(&[*byte]).unwrap());
        }
        assert_eq!(lists.len(), 2, "byte by byte");
    }

    #[test]
    fn decoder_reports_fail_with_the_reason_even_when_it_arrives_late() {
        let mut bytes = b"FAIL".to_vec();
        bytes.extend(frame("no permission"));
        let mut decoder = TrackDecoder::default();
        let error = decoder.feed(&bytes).unwrap_err().to_string();
        assert!(error.contains("no permission"), "{error}");
        let mut decoder = TrackDecoder::default();
        assert!(decoder.feed(&bytes[..8]).unwrap().is_empty());
        assert!(decoder.feed(&bytes[8..]).is_err());
    }

    #[test]
    fn decoder_refuses_garbage() {
        assert!(TrackDecoder::default().feed(b"NOPE").is_err());
        assert!(TrackDecoder::default().feed(b"OKAYzzzz").is_err());
        assert!(
            TrackDecoder::default().feed(b"OKAYffff").is_err(),
            "absurd length"
        );
    }

    #[test]
    fn device_lines_keep_states_with_spaces_and_drop_unsafe_serials() {
        let list = parse_devices(
            "TABLET0001\tdevice\n198.51.100.7:5555\tdevice\nbad;rm\tdevice\nX9\tno permissions (user is not in plugdev)\nno-tab\n\n",
        );
        let pairs: Vec<(&str, &str)> = list
            .iter()
            .map(|d| (d.serial.as_str(), d.state.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("TABLET0001", "device"),
                ("198.51.100.7:5555", "device"),
                ("X9", "no permissions (user is not in plugdev)"),
            ]
        );
        assert!(list[0].is_ready() && !list[2].is_ready());
    }

    type Responder = Box<dyn Fn(&str) -> Result<AdbOutput, AdbError> + Send + Sync>;

    struct Fake {
        calls: Mutex<Vec<String>>,
        responder: Responder,
    }

    impl Fake {
        fn new(
            responder: impl Fn(&str) -> Result<AdbOutput, AdbError> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                responder: Box::new(responder),
            })
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl AdbRunner for Fake {
        fn run<'a>(&'a self, serial: Option<&'a str>, args: &'a [&'a str]) -> AdbFuture<'a> {
            let line = match serial {
                Some(serial) => format!("-s {serial} {}", args.join(" ")),
                None => args.join(" "),
            };
            self.calls.lock().unwrap().push(line.clone());
            let result = (self.responder)(&line);
            Box::pin(async move { result })
        }
    }

    fn out(success: bool, stdout: &str) -> Result<AdbOutput, AdbError> {
        Ok(AdbOutput {
            success,
            stdout: stdout.into(),
        })
    }

    #[test]
    fn the_lan_addresses_come_from_the_kernel_table_home_network_first() {
        // The tailnet (CGNAT) address is built from numbers: the test text has no literal address.
        let tailnet = std::net::Ipv4Addr::new(100, 90, 0, 1);
        let home = std::net::Ipv4Addr::new(192, 168, 7, 20);
        let table = format!(
            "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 0.0.0.0\n        /0 universe UNICAST\n     +-- 10.88.0.0/16 2 0 2\n        |-- 10.88.0.1\n           /32 host LOCAL\n     +-- {tailnet}/10 4 0 8\n        |-- {tailnet}\n           /32 host LOCAL\n     +-- 127.0.0.0/8 2 0 2\n        |-- 127.0.0.1\n           /32 host LOCAL\n     +-- {home}/24 2 0 2\n        |-- {home}\n           /32 host LOCAL\nLocal:\n        |-- {home}\n           /32 host LOCAL\n"
        );
        let found: Vec<String> = lan_addresses(&table)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found, [home.to_string(), "10.88.0.1".to_string()]);
        assert!(lan_addresses("").is_empty());
    }

    fn app() -> PanelApp {
        PanelApp {
            lan_addresses: None,
            package: "one.feathery.panel".into(),
            port: 47810,
        }
    }

    fn store() -> (tempfile::TempDir, Mutex<TokenStore>) {
        let dir = tempfile::tempdir().unwrap();
        let store = TokenStore::empty(&dir.path().join("devices.json"));
        (dir, Mutex::new(store))
    }

    /// A tablet with the app installed.
    fn tablet_with_app() -> Arc<Fake> {
        Fake::new(move |line| {
            if line.contains("pm path") {
                out(true, "package:/data/app/one.feathery.panel-1/base.apk\n")
            } else if line.contains("reverse") {
                out(true, "")
            } else if line.contains("am start") {
                out(
                    true,
                    "Starting: Intent { cmp=one.feathery.panel/.MainActivity }\n",
                )
            } else {
                out(false, "")
            }
        })
    }

    #[tokio::test]
    async fn a_device_without_the_app_is_ignored_with_no_reverse_and_no_launch() {
        let runner = Fake::new(|line| {
            if line.contains("pm path") {
                out(true, "")
            } else {
                out(true, "should not have been called")
            }
        });
        let (_dir, tokens) = store();
        let outcome = prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::NoApp);
        assert_eq!(runner.calls(), ["-s SER1 shell pm path one.feathery.panel"]);
        assert_eq!(
            tokens.lock().unwrap().current("SER1"),
            None,
            "no token was created either"
        );
    }

    #[tokio::test]
    async fn a_new_device_gets_reverse_a_fresh_token_and_the_app_launched() {
        let runner = tablet_with_app();
        let (_dir, tokens) = store();
        let outcome = prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .unwrap();
        assert_eq!(outcome, Outcome::Ready);
        let token = tokens.lock().unwrap().current("SER1").unwrap().to_owned();
        let calls = runner.calls();
        assert_eq!(calls[1], "-s SER1 reverse tcp:47810 tcp:47810");
        assert_eq!(
            calls.last().unwrap(),
            &format!("-s SER1 shell am start -n one.feathery.panel/.MainActivity --ei port 47810 --es token {token}")
        );
        assert_eq!(tokens.lock().unwrap().verify(&token), Some("SER1"));
        assert!(
            !calls.iter().any(|c| c.contains("dumpsys")),
            "with a new token the app opens without checking the screen: {calls:?}"
        );
    }

    #[tokio::test]
    async fn a_known_token_is_reused_and_the_pairing_reaches_the_open_panel_again() {
        let runner = tablet_with_app();
        let (_dir, tokens) = store();
        let first = prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .unwrap();
        assert_eq!(first, Outcome::Ready);
        let token = tokens.lock().unwrap().current("SER1").unwrap().to_owned();
        let second = prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .unwrap();
        assert_eq!(second, Outcome::Ready);
        assert_eq!(tokens.lock().unwrap().current("SER1"), Some(token.as_str()));
        let starts: Vec<String> = runner
            .calls()
            .into_iter()
            .filter(|c| c.contains("am start"))
            .collect();
        assert_eq!(starts.len(), 2, "the pairing is sent again: {starts:?}");
        assert!(
            starts[1].ends_with(&format!("--es token {token}")),
            "{starts:?}"
        );
        assert!(
            !runner.calls().iter().any(|c| c.contains("dumpsys")),
            "no dumpsys: it hangs adbd on some tablets"
        );
    }

    #[tokio::test]
    async fn with_the_lan_on_the_pairing_carries_the_pc_addresses() {
        let runner = tablet_with_app();
        let (dir, tokens) = store();
        let table = dir.path().join("fib_trie");
        std::fs::write(
            &table,
            "Main:\n        |-- 10.20.30.40\n           /32 host LOCAL\n        |-- 127.0.0.1\n           /32 host LOCAL\n",
        )
        .unwrap();
        let lan_app = PanelApp {
            lan_addresses: Some(table),
            ..app()
        };
        prepare_device(runner.as_ref(), &tokens, &lan_app, "SER1")
            .await
            .unwrap();
        let last = runner.calls().pop().unwrap();
        assert!(last.ends_with("--es hosts 10.20.30.40"), "{last}");
    }

    #[tokio::test]
    async fn a_failed_reverse_is_an_error_and_launches_nothing() {
        let runner = Fake::new(|line| {
            if line.contains("pm path") {
                out(true, "package:/x\n")
            } else {
                out(false, "")
            }
        });
        let (_dir, tokens) = store();
        let error = prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("reverse"), "{error}");
        assert!(!runner.calls().iter().any(|c| c.contains("am start")));
    }

    #[tokio::test]
    async fn am_start_errors_are_reported() {
        let runner = Fake::new(|line| {
            if line.contains("pm path") {
                out(true, "package:/x\n")
            } else if line.contains("am start") {
                out(
                    true,
                    "Error type 3\nError: Activity class does not exist.\n",
                )
            } else {
                out(true, "")
            }
        });
        let (_dir, tokens) = store();
        assert!(prepare_device(runner.as_ref(), &tokens, &app(), "SER1")
            .await
            .is_err());
    }

    fn quick_config() -> WatchConfig {
        WatchConfig {
            server_port: 0,
            app: app(),
            retry_first: Duration::from_millis(30),
            retry_max: Duration::from_millis(120),
        }
    }

    async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
        for _ in 0..200 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("did not happen in time: {what}");
    }

    #[tokio::test]
    async fn follow_prepares_only_ready_devices_and_again_after_they_return() {
        let runner = tablet_with_app();
        let (_dir, tokens) = store();
        let tokens = Arc::new(tokens);
        let (mut server, client) = tokio::io::duplex(4096);
        let task = {
            let runner = runner.clone();
            let tokens = tokens.clone();
            tokio::spawn(async move {
                follow(client, runner.as_ref(), &tokens, &app(), &quick_config()).await
            })
        };
        let starts = |r: &Fake| r.calls().iter().filter(|c| c.contains("am start")).count();
        server
            .write_all(&okay(&["AAA\tdevice\nBBB\tunauthorized\nCCC\toffline\n"]))
            .await
            .unwrap();
        wait_for("first device", || starts(&runner) == 1).await;
        assert!(runner.calls().iter().all(|c| c.starts_with("-s AAA")));
        // Repeated list: nothing new.
        server.write_all(&frame("AAA\tdevice\n")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(starts(&runner), 1);
        // The device leaves and comes back: the reverse was lost with it, so it is redone.
        server.write_all(&frame("")).await.unwrap();
        server.write_all(&frame("AAA\tdevice\n")).await.unwrap();
        wait_for("device comes back", || {
            runner
                .calls()
                .iter()
                .filter(|c| c.contains("reverse"))
                .count()
                == 2
        })
        .await;
        drop(server);
        assert!(task.await.unwrap().is_ok(), "server EOF is a normal end");
    }

    #[tokio::test]
    async fn follow_retries_a_failed_device_with_backoff() {
        let attempts = Arc::new(Mutex::new(0u32));
        let counter = attempts.clone();
        let runner = Fake::new(move |line| {
            if line.contains("pm path") {
                let mut n = counter.lock().unwrap();
                *n += 1;
                if *n < 3 {
                    return Err(AdbError::Command("adb went down".into()));
                }
                out(true, "package:/x\n")
            } else {
                out(true, "")
            }
        });
        let (_dir, tokens) = store();
        let tokens = Arc::new(tokens);
        let (mut server, client) = tokio::io::duplex(4096);
        let task = {
            let runner = runner.clone();
            tokio::spawn(async move {
                follow(client, runner.as_ref(), &tokens, &app(), &quick_config()).await
            })
        };
        server.write_all(&okay(&["AAA\tdevice\n"])).await.unwrap();
        wait_for("third attempt", || {
            runner.calls().iter().any(|c| c.contains("am start"))
        })
        .await;
        assert_eq!(*attempts.lock().unwrap(), 3);
        drop(server);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn follow_looks_again_when_the_app_was_missing_right_after_boot() {
        let attempts = Arc::new(Mutex::new(0u32));
        let counter = attempts.clone();
        let runner = Fake::new(move |line| {
            if line.contains("pm path") {
                let mut n = counter.lock().unwrap();
                *n += 1;
                // Just booted, `pm` finds nothing yet.
                if *n < 3 {
                    return out(true, "Error: Could not access the Package Manager.\n");
                }
                out(true, "package:/x\n")
            } else {
                out(true, "")
            }
        });
        let (_dir, tokens) = store();
        let tokens = Arc::new(tokens);
        let (mut server, client) = tokio::io::duplex(4096);
        let task = {
            let runner = runner.clone();
            tokio::spawn(async move {
                follow(client, runner.as_ref(), &tokens, &app(), &quick_config()).await
            })
        };
        server.write_all(&okay(&["AAA\tdevice\n"])).await.unwrap();
        wait_for("app found after boot", || {
            runner.calls().iter().any(|c| c.contains("am start"))
        })
        .await;
        assert_eq!(*attempts.lock().unwrap(), 3);
        drop(server);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn follow_ends_with_an_error_when_the_stream_breaks() {
        let runner = tablet_with_app();
        let (_dir, tokens) = store();
        let (mut server, client) = tokio::io::duplex(4096);
        server.write_all(b"FAIL0004nope").await.unwrap();
        let result = follow(client, runner.as_ref(), &tokens, &app(), &quick_config()).await;
        assert!(result.unwrap_err().to_string().contains("nope"));
    }

    /// A fake ADB server: checks the request, says OKAY and sends a list.
    async fn fake_adb_server(listener: TcpListener, list: &'static str) {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0u8; 22];
        stream.read_exact(&mut request).await.unwrap();
        assert_eq!(request, b"0012host:track-devices");
        stream.write_all(&okay(&[list])).await.unwrap();
        // The connection stays open, like the real server's.
        std::future::pending::<()>().await;
    }

    #[tokio::test]
    async fn watch_starts_the_server_when_refused_and_then_prepares_devices() {
        let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let started = Arc::new(Mutex::new(false));
        let flag = started.clone();
        let runner = Fake::new(move |line| {
            if line == "start-server" {
                *flag.lock().unwrap() = true;
                // The real `adb start-server` brings the server up: here the port starts answering.
                let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
                listener.set_nonblocking(true).unwrap();
                let listener = TcpListener::from_std(listener).unwrap();
                tokio::spawn(fake_adb_server(listener, "TAB1\tdevice\n"));
                out(true, "")
            } else if line.contains("pm path") {
                out(true, "package:/x\n")
            } else {
                out(true, "")
            }
        });
        let (_dir, tokens) = store();
        let config = WatchConfig {
            server_port: port,
            ..quick_config()
        };
        let task = tokio::spawn(watch(runner.clone(), Arc::new(tokens), config));
        wait_for("reverse after start-server", || {
            runner.calls().iter().any(|c| c.contains("reverse"))
        })
        .await;
        assert!(*started.lock().unwrap());
        assert_eq!(runner.calls()[0], "start-server");
        task.abort();
    }

    #[tokio::test]
    async fn watch_stops_for_good_when_adb_is_not_installed() {
        let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let runner = Fake::new(|_| Err(AdbError::Missing("no adb".into())));
        let (_dir, tokens) = store();
        let config = WatchConfig {
            server_port: port,
            ..quick_config()
        };
        let task = tokio::spawn(watch(runner.clone(), Arc::new(tokens), config));
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("the watcher finished")
            .unwrap();
        assert_eq!(runner.calls(), ["start-server"], "a single attempt");
    }

    #[tokio::test]
    async fn the_system_runner_reports_a_missing_program_and_a_real_one() {
        let missing = SystemAdb {
            program: "/does/not/exist/adb".into(),
            server_port: 5037,
        };
        assert!(matches!(
            missing.run(None, &["version"]).await,
            Err(AdbError::Missing(_))
        ));
        // `echo` ignores `-P port`: it shows the assembled arguments and the exit code.
        let echo = SystemAdb {
            program: "echo".into(),
            server_port: 6000,
        };
        let out = echo.run(Some("SER1"), &["shell", "ls"]).await.unwrap();
        assert!(out.success);
        assert_eq!(out.stdout.trim(), "-P 6000 -s SER1 shell ls");
        let none = echo.run(None, &["start-server"]).await.unwrap();
        assert_eq!(none.stdout.trim(), "-P 6000 start-server");
        let failing = SystemAdb {
            program: "false".into(),
            server_port: 1,
        };
        assert!(!failing.run(None, &["x"]).await.unwrap().success);
    }

    #[tokio::test]
    async fn watch_keeps_trying_with_backoff_when_adb_cannot_start() {
        let reserve = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let runner = Fake::new(|_| out(false, ""));
        let (_dir, tokens) = store();
        let config = WatchConfig {
            server_port: port,
            ..quick_config()
        };
        let task = tokio::spawn(watch(runner.clone(), Arc::new(tokens), config));
        wait_for("three start attempts", || runner.calls().len() >= 3).await;
        assert!(runner.calls().iter().all(|c| c == "start-server"));
        task.abort();
    }
}
