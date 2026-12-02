use std::fs;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::Duration;

use featheryone::launch_env::{self, MAX_HOPS};
use featheryone::manifest::{self, Launcher, Manifest, StartFirst};
use featheryone::notify::{self, Level, Notice};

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

fn expand(path: &Path) -> PathBuf {
    launch_env::expand(path, Path::new(&home()))
}

fn template(value: &str) -> String {
    launch_env::template(value, &home())
}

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
            eprintln!("{name}: no such launcher in {}", path.display());
            2
        }
    }
}

fn find<'m>(manifest: &'m Manifest, name: &str) -> Option<&'m Launcher> {
    manifest.launchers.iter().find(|l| l.name() == name)
}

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
    let all: Vec<String> = fixed
        .into_iter()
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
            return failed(l, Path::new("systemd-run"), cmd.exec());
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
    if let Some(first) = &l.start_first {
        if !all.is_empty() && all.iter().all(|a| a.starts_with(&first.args_prefix)) {
            start_clean(first, &program);
        }
    }
    if l.detach {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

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

    pid.is_some_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } == 0)
}

fn process_running(name: &str) -> bool {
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

fn start_clean(first: &StartFirst, program: &Path) {
    let pidfile = expand(&first.pidfile);
    if pid_alive(&pidfile) {
        return;
    }
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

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
