//! Manifest launchers (`[[launcher]]`): `feathery launch <name> [args]`, or `feathery` itself
//! invoked through a link named after the launcher (`mc-java`, `helium`...).
//!
//! Each behaviour comes from a manifest field. The order: a link matching some route goes to the
//! target launcher; `via` applies this launcher's environment and arguments and continues to the
//! other one; without a program, an error notice; with NoNewPrivs, a dedicated systemd unit;
//! `start_first` starts the app clean before handing over the arguments; and then the app runs:
//! in place of the caller (exec), holding the screen lock (`inhibit_idle`), detached (`detach`)
//! or, with `inspect_inject`, as a child of a launcher that stays alive until the app exits so
//! it can inject the script through the inspector.

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::Duration;

use featheryone::launch_env::{self, MAX_HOPS};
use featheryone::log::{log, Priority};
use featheryone::manifest::{self, Launcher, Manifest, StartFirst};
use featheryone::notify::{self, Level, Notice};
use featheryone_dualboot::inspect::{self, Outcome};

const SCREENSAVER: &str = "org.freedesktop.ScreenSaver";
const SCREENSAVER_PATH: &str = "/org/freedesktop/ScreenSaver";

fn manifest_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|dir| dir.join("featheryone").join("manifest.toml"))
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// `~/...` becomes a path under HOME; anything else is left as is (absolute or a name for PATH).
fn expand(path: &Path) -> PathBuf {
    launch_env::expand(path, Path::new(&home()))
}

fn template(value: &str) -> String {
    launch_env::template(value, &home())
}

/// Exit code as the shell would give it: the program's own, or 128 + the signal that killed it.
fn exit_code(status: ExitStatus) -> u8 {
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    u8::try_from(code).unwrap_or(1)
}

pub fn run(name: &str, args: &[String]) -> u8 {
    let Some(path) = manifest_path() else {
        eprintln!("{name}: no HOME or XDG_CONFIG_HOME to find the manifest");
        return 2;
    };
    let manifest = match manifest::load(&path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{name}: {e}");
            return 2;
        }
    };
    match find(&manifest, name) {
        Some(launcher) => launch(&manifest, launcher, args, 0),
        None => {
            eprintln!("{name}: launcher is not in {}", path.display());
            2
        }
    }
}

fn find<'m>(manifest: &'m Manifest, name: &str) -> Option<&'m Launcher> {
    manifest.launchers.iter().find(|l| l.name() == name)
}

/// Variables this launcher sets, already with their final values (for the app and for the -E of
/// systemd-run).
fn env_changes(l: &Launcher) -> Vec<(String, String)> {
    let current = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut out = Vec::new();
    for (k, default) in &l.env_default {
        if !l.env_append.contains_key(k) && current(k).is_none() {
            out.push((k.clone(), template(default)));
        }
    }
    for (k, item) in &l.env_append {
        let base = current(k).or_else(|| l.env_default.get(k).map(|d| template(d)));
        match base {
            Some(list) if list.split(':').any(|i| i == item) => {}
            Some(list) => out.push((k.clone(), format!("{list}:{item}"))),
            None => out.push((k.clone(), item.clone())),
        }
    }
    out.extend(l.env.iter().map(|(k, v)| (k.clone(), template(v))));
    out
}

fn launch(m: &Manifest, l: &Launcher, args: &[String], hops: u8) -> u8 {
    if hops > MAX_HOPS {
        eprintln!("{}: routes and via form a loop in the manifest", l.name());
        return 2;
    }
    let next = |to: &str, args: &[String]| match find(m, to) {
        Some(target) => launch(m, target, args, hops + 1),
        None => {
            eprintln!("{}: launcher \"{to}\" is gone from the manifest", l.name());
            2
        }
    };
    if let Some((to, routed)) = l.route(args) {
        return next(to, &routed);
    }
    let changes = env_changes(l);
    let fixed: Vec<String> = l.args.iter().map(|a| template(a)).collect();
    if let Some(via) = &l.via {
        // The other launcher inherits this one's environment: the CLI is single-threaded up
        // to here.
        for (k, v) in &changes {
            std::env::set_var(k, v);
        }
        for k in &l.unset {
            std::env::remove_var(k);
        }
        let all: Vec<String> = fixed.iter().cloned().chain(args.iter().cloned()).collect();
        return next(via, &all);
    }
    let (program, passthrough) = match (&l.exec, l.exec_from_args) {
        (Some(exec), _) => (expand(exec), args),
        (None, true) => match args.split_first() {
            Some((program, rest)) => (PathBuf::from(program), rest),
            None => {
                eprintln!("usage: {} PROGRAM [arguments...]", l.name());
                return 2;
            }
        },
        (None, false) => {
            eprintln!("{}: launcher has no program in the manifest", l.name());
            return 2;
        }
    };
    if let Some(title) = &l.if_missing {
        if program.is_absolute() && !is_executable(&program) {
            missing_notice(m, title, &program);
            return 1;
        }
    }
    let inspection = prepare_inspection(l);
    // --inspect goes before the caller's arguments: the link (golive://...) stays last.
    let all: Vec<String> = fixed
        .into_iter()
        .chain(
            inspection
                .iter()
                .map(|i| format!("--inspect=127.0.0.1:{}", i.port)),
        )
        .chain(passthrough.iter().cloned())
        .collect();
    if let Some(unit) = &l.no_new_privs {
        if no_new_privs() {
            let mut cmd = Command::new("systemd-run");
            cmd.args(["--user", "--quiet", "--collect", "--slice=app.slice"])
                .arg(format!("--unit={}-{}", unit.unit, std::process::id()))
                .arg(format!("--description={}", unit.description));
            for (k, v) in &changes {
                cmd.arg("-E").arg(k).env(k, v);
            }
            cmd.arg("--").arg(&program).args(&all);
            return match &inspection {
                Some(inspection) => start_unit_and_inject(l, &mut cmd, inspection),
                None => failed(l, Path::new("systemd-run"), cmd.exec()),
            };
        }
    }
    let mut cmd = Command::new(&program);
    cmd.args(&all);
    for (k, v) in &changes {
        cmd.env(k, v);
    }
    for var in &l.unset {
        cmd.env_remove(var);
    }
    if let Some(inspection) = &inspection {
        return run_and_inject(l, &program, &mut cmd, inspection);
    }
    if let Some(first) = &l.start_first {
        if !all.is_empty() && all.iter().all(|a| a.starts_with(&first.args_prefix)) {
            start_clean(first, &program);
        }
    }
    if l.detach {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Like nohup: the app does not die along with the caller's terminal.
        // SAFETY: only changes a signal's action in the child, before the exec; nothing
        // that allocates.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGHUP, libc::SIG_IGN);
                Ok(())
            });
        }
        return match cmd.spawn() {
            Ok(_) => 0,
            Err(e) => failed(l, &program, e),
        };
    }
    if let Some(app) = &l.inhibit_idle {
        return holding_idle(app, &l.inhibit_reason, &mut cmd)
            .unwrap_or_else(|e| failed(l, &program, e));
    }
    failed(l, &program, cmd.exec())
}

/// The injection ready to run: the script already read, the inspector port and the deadline.
struct Inspection {
    port: u16,
    script: String,
    timeout: Duration,
}

/// Prepares `inspect_inject` at launch time: reads the script (edits take effect on the next
/// launch) and picks a free loopback port. Without either, the app opens as usual, without
/// `--inspect`: the app does not depend on the script.
fn prepare_inspection(l: &Launcher) -> Option<Inspection> {
    let spec = l.inspect_inject.as_ref()?;
    let path = expand(&spec.script);
    let name = l.name();
    let script = fs::read_to_string(&path)
        .map_err(|e| {
            log(
                Priority::Warning,
                "launch",
                "inject.script-unreadable",
                &format!(
                    "{name}: could not read {}: {e}; the app opens without the script",
                    path.display()
                ),
            );
        })
        .ok()?;
    let port = free_loopback_port()
        .map_err(|e| {
            log(
                Priority::Warning,
                "launch",
                "inject.no-port",
                &format!(
                    "{name}: no free port for the inspector: {e}; the app opens without the script"
                ),
            );
        })
        .ok()?;
    Some(Inspection {
        port,
        script,
        timeout: Duration::from_secs(spec.timeout),
    })
}

/// A free loopback port: the system picks one (port 0) and it is released right away for the
/// app to use. Someone may grab it in between; the injection only accepts a Node target, and the
/// app opens the same way without an inspector.
fn free_loopback_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

/// The app as a child of this process, which stays alive to inject the script while the app
/// starts and then waits for it to exit. The exit code is the app's.
fn run_and_inject(l: &Launcher, program: &Path, cmd: &mut Command, inspection: &Inspection) -> u8 {
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return failed(l, program, e),
    };
    // The injection stops on its own if the app exits before the inspector (single instance: the
    // new process hands its arguments to the one already running and exits).
    inject_and_log(l, inspection, &mut || !matches!(child.try_wait(), Ok(None)));
    match child.wait() {
        Ok(status) => exit_code(status),
        Err(e) => failed(l, program, e),
    }
}

/// The app in a systemd unit (the NoNewPrivs case): `systemd-run` exits as soon as the unit
/// starts, so the app process is not a child of this one and the injection only stops on a
/// timeout, a closed port or a lost connection.
fn start_unit_and_inject(l: &Launcher, cmd: &mut Command, inspection: &Inspection) -> u8 {
    match cmd.status() {
        Ok(status) if status.success() => {}
        Ok(status) => return exit_code(status),
        Err(e) => return failed(l, Path::new("systemd-run"), e),
    }
    inject_and_log(l, inspection, &mut || false);
    0
}

/// Runs the injection and logs how it ended. Nothing here kills or delays the app: a failure
/// becomes a log warning, and the app is already running.
fn inject_and_log(l: &Launcher, inspection: &Inspection, app_gone: &mut dyn FnMut() -> bool) {
    let name = l.name();
    let record = |priority, event: &str, message: String| {
        log(priority, "launch", event, &format!("{name}: {message}"));
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            record(
                Priority::Warning,
                "inject.failed",
                format!("no runtime to inject the script: {e}"),
            );
            return;
        }
    };
    let result = runtime.block_on(inspect::inject(
        inspection.port,
        &inspection.script,
        inspection.timeout,
        app_gone,
    ));
    match result {
        Ok(Outcome::Injected) => record(
            Priority::Info,
            "inject.done",
            "script injected through the inspector".into(),
        ),
        Ok(Outcome::NeverUp) => record(
            Priority::Info,
            "inject.never-up",
            format!(
                "the inspector did not show up within {} s; the app continues without the script",
                inspection.timeout.as_secs()
            ),
        ),
        Ok(Outcome::AppExited) => record(
            Priority::Info,
            "inject.app-exited",
            "the app exited before the inspector (single instance: the arguments went to the one already running)"
                .into(),
        ),
        Ok(Outcome::InspectorGone) => record(
            Priority::Info,
            "inject.inspector-gone",
            "the inspector disappeared mid-injection; the process went away".into(),
        ),
        Err(e) => record(
            Priority::Warning,
            "inject.failed",
            format!("the injection failed: {e}"),
        ),
    }
}

fn failed(l: &Launcher, program: &Path, e: std::io::Error) -> u8 {
    eprintln!("{}: {}: {e}", l.name(), program.display());
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        126
    } else {
        127
    }
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn no_new_privs() -> bool {
    fs::read_to_string("/proc/self/status").is_ok_and(|s| {
        s.lines()
            .any(|l| l.split_whitespace().collect::<Vec<_>>() == ["NoNewPrivs:", "1"])
    })
}

/// Error notice sent straight to the notification server (errors do not wait for a game, so
/// there is no need to go through the daemon). Without D-Bus, only the stderr message remains.
fn missing_notice(m: &Manifest, title: &str, program: &Path) {
    eprintln!("{title}: missing {}", program.display());
    let notice = Notice {
        level: Level::Error,
        title: title.to_owned(),
        body: format!("Missing {}", program.display()),
        app: m.notify.app.clone(),
        icon: None,
        cause: None,
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
    else {
        return;
    };
    runtime.block_on(async {
        if let Ok(bus) = zbus::Connection::session().await {
            let _ = notify::send(&bus, &notice).await;
        }
    });
}

fn pid_alive(pidfile: &Path) -> bool {
    let pid = fs::read_to_string(pidfile)
        .ok()
        .and_then(|s| s.trim().parse::<libc::pid_t>().ok());
    // SAFETY: kill with signal 0 only asks whether the process exists.
    pid.is_some_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } == 0)
}

/// Any process of the user with this name (like `pgrep -u $UID -x`).
fn process_running(name: &str) -> bool {
    // SAFETY: getuid neither fails nor touches memory.
    let uid = unsafe { libc::getuid() }.to_string();
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|e| {
        let Ok(status) = fs::read_to_string(e.path().join("status")) else {
            return false;
        };
        let field = |key: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(key))
                .map(str::trim)
        };
        field("Name:") == Some(name)
            && field("Uid:").and_then(|u| u.split_whitespace().next()) == Some(uid.as_str())
    })
}

/// The app is closed: starts it without arguments, detached, and waits for it to be ready
/// before returning.
fn start_clean(first: &StartFirst, program: &Path) {
    let pidfile = expand(&first.pidfile);
    if pid_alive(&pidfile) {
        return;
    }
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid in the child before the exec, like `setsid -f`: its own session,
    // detached from us.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if cmd.spawn().is_err() {
        return;
    }
    for _ in 0..first.timeout {
        if pid_alive(&pidfile) && process_running(&first.ready) {
            break;
        }
        sleep(Duration::from_secs(1));
    }
    sleep(Duration::from_secs(first.settle));
}

/// Holds the screen lock, runs the app until it exits and releases it. Without a lock server,
/// the app runs all the same.
fn holding_idle(app: &str, reason: &str, cmd: &mut Command) -> std::io::Result<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    runtime.block_on(async {
        let bus = zbus::Connection::session().await.ok();
        let cookie = match &bus {
            Some(bus) => bus
                .call_method(
                    Some(SCREENSAVER),
                    SCREENSAVER_PATH,
                    Some(SCREENSAVER),
                    "Inhibit",
                    &(app, reason),
                )
                .await
                .ok()
                .and_then(|reply| reply.body().deserialize::<u32>().ok()),
            None => None,
        };
        let status = cmd.status();
        if let (Some(bus), Some(cookie)) = (&bus, cookie) {
            let _ = bus
                .call_method(
                    Some(SCREENSAVER),
                    SCREENSAVER_PATH,
                    Some(SCREENSAVER),
                    "UnInhibit",
                    &(cookie,),
                )
                .await;
        }
        status.map(exit_code)
    })
}
