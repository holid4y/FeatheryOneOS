//! `os-switch` inside the single binary: the switch to Windows with a double tap of the numpad
//! Enter. The armed file and the time windows follow the original script (250 ms and 3 s),
//! notifications go through the daemon socket and fall back to stderr when it is not there,
//! the boot entry comes from the root service and the reboot from logind. A failing BootNext
//! reports the error and does not reboot (the script announced the reboot and died silently).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use featheryone::notify::Level;
use featheryone::protocol::{Envelope, Reply, Request};
use featheryone::root::{encode_root_request, windows_entry, RootAction, RootReply};

use crate::os_switch_sync::{self, SyncEnv};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// Window for the second tap: the numpad Enter has to come back within it to count.
pub const WINDOW_MS: u128 = 3000;
/// Key bounce below this does not count as a confirmation.
pub const MIN_MS: u128 = 250;

/// The app name for notifications, the same as the `-a` of the original `notify-send`.
const APP: &str = "Switch OS";
/// Deadline for each conversation with the daemon: the first-tap notice is just key feedback.
const DAEMON_DEADLINE_MS: u64 = 2000;
/// Deadline for each request to the root service.
const ROOT_DEADLINE_MS: u64 = 5000;

/// Milliseconds since the epoch, what `date +%s%3N` used to write.
pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0)
}

/// The armed file in the runtime dir (`$XDG_RUNTIME_DIR`), falling back to `/tmp` when it is missing.
pub fn armed_path(runtime: Option<PathBuf>) -> PathBuf {
    match runtime {
        Some(dir) => dir.join("os-switch.armed"),
        None => PathBuf::from("/tmp/os-switch.armed"),
    }
}

/// What a tap means, given the armed time in milliseconds and the current time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// Key bounce: ignore it and stay armed.
    Ignore,
    /// First tap (or expired armed state): arm and notify.
    Arm,
    /// Second tap within the window: disarm and go.
    Go,
}

/// The decision for a tap, with the original windows: bounce below 250 ms, window up to 3 s,
/// an expired armed state re-arms.
pub fn touch_decision(armed: Option<u128>, now_ms: u128) -> Touch {
    let Some(t0) = armed else {
        return Touch::Arm;
    };
    let dt = now_ms.saturating_sub(t0);
    if dt < MIN_MS {
        Touch::Ignore
    } else if dt <= WINDOW_MS {
        Touch::Go
    } else {
        Touch::Arm
    }
}

/// The `os-switch` environment: the paths, with an optional notification socket so tests can
/// pick the destination.
#[derive(Debug, Clone)]
pub struct OsSwitchEnv {
    /// The armed file for the double tap, in the runtime dir.
    pub armed: PathBuf,
    /// The daemon socket for notifications; with `None` the notice goes to stderr.
    pub daemon_socket: Option<PathBuf>,
    /// The root service socket.
    pub root_socket: PathBuf,
    /// The built-in sync, what the standalone `os-switch-sync` did.
    pub sync: SyncEnv,
    /// The `discord-vc` executable (`$HOME/.local/bin`).
    pub discord_vc: PathBuf,
    /// The system D-Bus address used for the reboot; `None` means the real one.
    pub reboot_address: Option<String>,
}

/// `os-switch` by argument: `windows [--now]`, `status`, `setup` and `sync`; wrong usage
/// exits 2, like the original script.
pub async fn run(
    env: &OsSwitchEnv,
    args: &[String],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    match args.first().map(String::as_str) {
        Some("windows") => windows(env, args.get(1).map(String::as_str), err).await,
        Some("status") => status(env, out, err).await,
        Some("setup") => setup(env, out, err).await,
        Some("sync") => os_switch_sync::run(&env.sync, err).await,
        _ => {
            let _ = writeln!(
                err,
                "usage: os-switch windows [--now] | status | setup | sync"
            );
            2
        }
    }
}

/// The switch: checks the boot entry first (so the error already shows on the first tap),
/// resolves the armed state and, on confirmation, syncs, saves the call, flushes the disks,
/// sets BootNext and reboots through logind.
async fn windows(env: &OsSwitchEnv, flag: Option<&str>, err: &mut dyn Write) -> u8 {
    let status = match root_request(env, RootAction::BootStatus).await {
        Ok(result) => result,
        Err(e) => {
            let _ = writeln!(err, "os-switch: boot.status failed: {e}");
            return 1;
        }
    };
    if windows_entry(&status).is_none() {
        notify(
            env,
            "dialog-error",
            "Windows not found",
            "No 'Windows Boot Manager' entry in the UEFI.",
            err,
        )
        .await;
        return 1;
    }
    if flag != Some("--now") {
        match touch_decision(read_armed(&env.armed), now_ms()) {
            Touch::Ignore => return 0,
            Touch::Arm => {
                let _ = fs::write(&env.armed, format!("{}\n", now_ms()));
                notify(
                    env,
                    "system-reboot",
                    "Go to Windows?",
                    "Press the numpad Enter again within 3 s to reboot.",
                    err,
                )
                .await;
                return 0;
            }
            Touch::Go => {
                let _ = fs::remove_file(&env.armed);
            }
        }
    }
    notify(env, "system-reboot", "Rebooting into Windows…", "", err).await;
    let _ = os_switch_sync::run(&env.sync, err).await;
    let _ = run_ignoring(&env.discord_vc, &["save", "windows"]);
    // Flush filesystem buffers to disk before setting BootNext, like the script's `sync`.
    rustix::fs::sync();
    if let Err(e) = root_request(env, RootAction::BootNextWindows).await {
        // BootNext failed: report the error and do NOT reboot.
        notify(
            env,
            "dialog-error",
            "Could not set the next boot to Windows",
            "Nothing rebooted; try again.",
            err,
        )
        .await;
        let _ = writeln!(err, "os-switch: boot.next-windows failed: {e}");
        return 1;
    }
    match reboot(env).await {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "os-switch: reboot failed: {e}");
            1
        }
    }
}

/// `status`: the raw `efibootmgr` text from the `boot.status` result, byte for byte, as
/// `sudo -n efibootmgr` used to print it.
async fn status(env: &OsSwitchEnv, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match root_request(env, RootAction::BootStatus).await {
        Ok(result) => {
            if let Some(raw) = result.get("raw").and_then(Value::as_str) {
                let _ = out.write_all(raw.as_bytes());
            }
            0
        }
        Err(e) => {
            let _ = writeln!(err, "os-switch: boot.status failed: {e}");
            1
        }
    }
}

/// `setup`: the root action rewrites the BootOrder and GRUB, and the output matches the
/// original script: the `grub2-mkconfig` lines that passed the filter and the current order.
async fn setup(env: &OsSwitchEnv, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match root_request(env, RootAction::BootSetupWindows).await {
        Ok(result) => {
            if let Some(grub) = result.get("grub").and_then(Value::as_str) {
                let _ = out.write_all(grub.as_bytes());
            }
            let fedora = result.get("fedora").and_then(Value::as_str).unwrap_or("");
            let windows = result
                .get("windows")
                .and_then(Value::as_str)
                .unwrap_or("missing");
            let order = result.get("order").and_then(Value::as_str).unwrap_or("");
            let _ = writeln!(
                out,
                "BootOrder: {order}  (Fedora={fedora}, Windows={windows})"
            );
            0
        }
        Err(e) => {
            let _ = writeln!(err, "os-switch: boot.setup-windows failed: {e}");
            1
        }
    }
}

/// A program that never blocks the switch, like the script's `|| true`.
fn run_ignoring(program: &Path, args: &[&str]) -> std::io::Result<std::process::ExitStatus> {
    Command::new(program).args(args).status()
}

/// The armed time in milliseconds; with no file or with garbage, `None` (the tap arms again,
/// as the script's `cat ... || echo 0` ended up re-arming).
fn read_armed(path: &Path) -> Option<u128> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The notification through the daemon socket, at level `warning` (the normal urgency of the
/// original `notify-send`, which does not wait for a game to close); without a daemon, an
/// echo on stderr, as the script did when `notify-send` failed.
async fn notify(env: &OsSwitchEnv, icon: &str, title: &str, body: &str, err: &mut dyn Write) {
    let sent = match &env.daemon_socket {
        Some(socket) => daemon_notify(socket, icon, title, body).await,
        None => false,
    };
    if !sent {
        let _ = writeln!(err, "{title} {body}");
    }
}

/// Asks the daemon for the notification; false when the socket does not answer, so the caller falls back to stderr.
async fn daemon_notify(socket: &Path, icon: &str, title: &str, body: &str) -> bool {
    let Ok(request) = serde_json::to_string(&Envelope::new(Request::Notify {
        level: Level::Warning,
        title: title.to_owned(),
        body: body.to_owned(),
        app: Some(APP.to_owned()),
        icon: Some(icon.to_owned()),
        cause: None,
    })) else {
        return false;
    };
    let asked = async {
        let mut stream = tokio::net::UnixStream::connect(socket).await.ok()?;
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .ok()?;
        let (read, _) = stream.into_split();
        let mut lines = tokio::io::BufReader::new(read).lines();
        let line = lines.next_line().await.ok()??;
        let reply: Envelope<Reply> = serde_json::from_str(&line).ok()?;
        matches!(reply.body, Reply::Notify { .. }).then_some(())
    };
    tokio::time::timeout(std::time::Duration::from_millis(DAEMON_DEADLINE_MS), asked)
        .await
        .ok()
        .flatten()
        .is_some()
}

/// A request to the root service: one line with the action; a `done` reply is the result and
/// anything else is an error carrying the service's own text.
async fn root_request(env: &OsSwitchEnv, action: RootAction) -> Result<Value, String> {
    let Ok(line) = encode_root_request(&action) else {
        return Err("the action did not encode".to_owned());
    };
    let asked = async {
        let mut stream = tokio::net::UnixStream::connect(&env.root_socket)
            .await
            .ok()?;
        stream
            .write_all(format!("{line}\n").as_bytes())
            .await
            .ok()?;
        let (read, _) = stream.into_split();
        let mut lines = tokio::io::BufReader::new(read).lines();
        loop {
            let line = lines.next_line().await.ok()??;
            let Ok(reply) = serde_json::from_str::<Envelope<RootReply>>(&line) else {
                return None;
            };
            match reply.body {
                RootReply::Done { result, .. } => return Some(result),
                RootReply::Failed { error, .. } => return Some(Value::String(error)),
                RootReply::Refused { reason } => return Some(Value::String(refusal_text(&reason))),
                RootReply::Accepted { .. } | RootReply::Progress { .. } => {}
                RootReply::Pong { .. } | RootReply::Jobs { .. } => return None,
            }
        }
    };
    let answer = tokio::time::timeout(std::time::Duration::from_millis(ROOT_DEADLINE_MS), asked)
        .await
        .ok()
        .flatten();
    match answer {
        Some(Value::String(text)) => Err(text),
        Some(result) => Ok(result),
        None => Err("the root service did not answer".to_owned()),
    }
}

/// The text of a root service refusal, so the caller can tell why.
fn refusal_text(reason: &featheryone::root::Refusal) -> String {
    use featheryone::root::Refusal;
    match reason {
        Refusal::Unauthorized => "not authorized".to_owned(),
        Refusal::Invalid { message } => message.clone(),
        Refusal::Busy { action, since } => format!("busy with {action} since {since}"),
        Refusal::Shadow { plan } => format!("in shadow mode; would do: {plan}"),
    }
}

/// The reboot through logind, the same path as `systemctl reboot`.
async fn reboot(env: &OsSwitchEnv) -> Result<(), String> {
    let connection = match &env.reboot_address {
        Some(address) => zbus::connection::Builder::address(address.as_str())
            .build()
            .await
            .map_err(|e| format!("no system D-Bus: {e}"))?,
        None => zbus::Connection::system()
            .await
            .map_err(|e| format!("no system D-Bus: {e}"))?,
    };
    connection
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "Reboot",
            &(),
        )
        .await
        .map_err(|e| format!("logind refused: {e}"))?;
    Ok(())
}
