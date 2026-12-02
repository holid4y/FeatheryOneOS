mod rules;

use rules::{is_game, parse_event, Event};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PENDING: Duration = Duration::from_secs(15);
const RECHECK: Duration = Duration::from_secs(2);

const SETTLE: Duration = Duration::from_millis(80);
const RETRY_KEY: &str = "retry";

struct Options {
    main_model: String,
    systemctl: String,
    notify: Option<String>,
    stop_grace: Duration,
}

fn options() -> Result<Options, String> {
    let mut opts = Options {
        main_model: String::new(),
        systemctl: "systemctl".into(),
        notify: None,

        stop_grace: Duration::from_secs(20),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--main-model" => opts.main_model = value()?,
            "--systemctl" => opts.systemctl = value()?,
            "--notify" => opts.notify = Some(value()?),
            "--stop-grace" => {
                let secs: f64 = value()?
                    .parse()
                    .map_err(|_| "--stop-grace in seconds".to_string())?;
                opts.stop_grace = Duration::from_secs_f64(secs);
            }
            _ => return Err(format!("unknown option: {arg}")),
        }
    }
    if opts.main_model.is_empty() {
        return Err(
            "usage: hypr-game-monitor --main-model <monitor model> [--notify featheryone-notify] \
                    [--stop-grace s] [--systemctl path]"
                .into(),
        );
    }
    Ok(opts)
}

fn hypr_dir() -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR not set")?;
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")
        .ok_or("HYPRLAND_INSTANCE_SIGNATURE not set")?;
    Ok(PathBuf::from(runtime).join("hypr").join(signature))
}

struct Hypr {
    requests: PathBuf,
}

impl Hypr {
    fn ask(&self, request: &str) -> Result<String, String> {
        let mut stream =
            UnixStream::connect(&self.requests).map_err(|e| format!("Hyprland socket: {e}"))?;
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        stream
            .write_all(request.as_bytes())
            .map_err(|e| e.to_string())?;
        stream.shutdown(std::net::Shutdown::Write).ok();
        let mut answer = String::new();
        stream
            .read_to_string(&mut answer)
            .map_err(|e| format!("Hyprland reply: {e}"))?;
        Ok(answer)
    }

    fn json(&self, request: &str) -> Result<Value, String> {
        serde_json::from_str(&self.ask(request)?).map_err(|e| format!("{request}: {e}"))
    }

    fn dispatch(&self, lua: &str) -> Result<(), String> {
        match self.ask(&format!("eval hl.dispatch({lua})"))?.trim() {
            "ok" => Ok(()),
            other => Err(format!("{lua}: {other}")),
        }
    }
}

fn environ(pid: i64) -> Option<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/environ")).ok()
}

fn route(hypr: &Hypr, main_model: &str, routed: &mut HashSet<String>) -> Result<(), String> {
    let clients = hypr.json("j/clients")?;
    let clients = clients.as_array().ok_or("j/clients is not a list")?;
    let open: HashSet<&str> = clients
        .iter()
        .filter_map(|c| c["address"].as_str())
        .collect();
    routed.retain(|a| open.contains(a.as_str()));
    let monitors = hypr.json("j/monitors")?;
    let Some(target) = monitors
        .as_array()
        .and_then(|ms| ms.iter().find(|m| m["model"].as_str() == Some(main_model)))
    else {
        return Ok(());
    };
    let (target_id, workspace) = (
        target["id"].as_i64(),
        target["activeWorkspace"]["id"].as_i64(),
    );
    for client in clients {
        let Some(address) = client["address"].as_str() else {
            continue;
        };
        if routed.contains(address) || !is_game(client, environ) {
            continue;
        }

        if !address.starts_with("0x") || !address[2..].bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if client["monitor"].as_i64() != target_id {
            if let Some(ws) = workspace {
                hypr.dispatch(&format!(
                    "hl.dsp.window.move({{workspace=\"{ws}\", window=\"address:{address}\", follow=false}})"
                ))?;
                hypr.dispatch(&format!("hl.dsp.focus({{window=\"address:{address}\"}})"))?;
            }
        }
        hypr.dispatch(&format!(
            "hl.dsp.window.tag({{tag=\"+pc-game\", window=\"address:{address}\"}})"
        ))?;
        routed.insert(address.to_string());
        println!(
            "Game window {}: on monitor {}",
            client["class"].as_str().unwrap_or("?"),
            target["name"].as_str().unwrap_or("?")
        );
    }
    Ok(())
}

fn replay(opts: &Options, action: &str) {
    let spawned = Command::new(&opts.systemctl)
        .args(["--user", "--no-block", action, "gsr-replay.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            println!("Replay: {action}");
            std::thread::spawn(move || child.wait());
        }
        Err(e) => println!("Replay {action} failed: {e}"),
    }

    if action == "stop" {
        if let Some(notify) = &opts.notify {
            if let Ok(mut child) = Command::new(notify)
                .arg("--flush")
                .stdin(Stdio::null())
                .spawn()
            {
                std::thread::spawn(move || child.wait());
            }
        }
    }
}

fn run(opts: &Options) -> Result<(), String> {
    let dir = hypr_dir()?;
    let hypr = Hypr {
        requests: dir.join(".socket.sock"),
    };
    let mut events =
        UnixStream::connect(dir.join(".socket2.sock")).map_err(|e| format!("event socket: {e}"))?;
    let mut routed: HashSet<String> = HashSet::new();
    let mut pending: HashMap<String, Instant> = HashMap::new();
    let mut stop_at: Option<Instant> = None;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 16384];
    let mut scan = true;

    loop {
        if scan {
            scan = false;
            let had_games = !routed.is_empty();
            match route(&hypr, &opts.main_model, &mut routed) {
                Ok(()) => {
                    pending.remove(RETRY_KEY);
                }
                Err(e) => {
                    println!("Retrying: {e}");
                    pending.insert(RETRY_KEY.into(), Instant::now() + PENDING);
                }
            }
            for address in &routed {
                pending.remove(address);
            }
            if !routed.is_empty() {
                stop_at = None;
                if !had_games {
                    replay(opts, "start");
                }
            } else if had_games && stop_at.is_none() {
                stop_at = Some(Instant::now() + opts.stop_grace);
            }
        }

        let now = Instant::now();
        pending.retain(|_, until| *until > now);
        if stop_at.is_some_and(|t| now >= t) {
            stop_at = None;
            replay(opts, "stop");
        }

        let mut timeout = (!pending.is_empty()).then_some(RECHECK);
        if let Some(t) = stop_at {
            let left = t
                .saturating_duration_since(now)
                .max(Duration::from_millis(1));
            timeout = Some(timeout.map_or(left, |r| r.min(left)));
        }
        events
            .set_read_timeout(timeout)
            .map_err(|e| e.to_string())?;

        let read = match events.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                scan = !pending.is_empty();
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("event socket: {e}")),
        };
        buf.extend_from_slice(&chunk[..read]);
        while let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            match parse_event(String::from_utf8_lossy(&line[..line.len() - 1]).as_ref()) {
                Event::Open(address) => {
                    pending.insert(address, Instant::now() + PENDING);
                    scan = true;
                }

                Event::Title(address) => scan |= pending.contains_key(&address),
                Event::Close(address) => {
                    pending.remove(&address);
                    if routed.remove(&address) && routed.is_empty() && stop_at.is_none() {
                        stop_at = Some(Instant::now() + opts.stop_grace);
                    }
                }
                Event::MonitorAdded => scan = true,
                Event::Other => {}
            }
        }
        if scan {
            std::thread::sleep(SETTLE);
        }
    }
}

fn main() {
    let result = options().and_then(|opts| run(&opts));
    if let Err(e) = result {
        eprintln!("hypr-game-monitor: {e}");
        std::process::exit(1);
    }
}
