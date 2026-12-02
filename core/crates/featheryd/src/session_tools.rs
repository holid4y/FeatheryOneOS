use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use featheryone::launch_env::find_in_path;
use featheryone::manifest::Monitors;
use featheryone_session::{mic, peek, replay, screenshot, tf2_focus, window_audio};

pub fn run(name: &str, args: &[String]) -> Option<ExitCode> {
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    let code = match name {
        "mic-toggle" => mic::run(
            &mic::MicToggle::default(),
            args.first().map(String::as_str),
            &mut out,
            &mut err,
        ),
        "hypr-peek-desktop" => peek::run(
            args.first().map(String::as_str).unwrap_or_default(),
            &program("hyprctl"),
            &runtime_dir().join("hypr-peek-desktop.json"),
            &monitors(),
            &mut err,
        ),
        "hypr-window-audio" => window_audio::run(
            &window_audio::WindowAudio::default(),
            args,
            &mut out,
            &mut err,
        ),
        "swappy-screenshot" => screenshot::run(&screenshot::Screenshot::default(), args),
        "tf2-focus-guard" => tf2_focus::run_env(&mut out, &mut err),
        "gsr-replay" => replay_run(),
        "gsr-replay-saved" => replay_saved(args),
        _ => return None,
    };
    Some(ExitCode::from(code))
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn program(name: &str) -> PathBuf {
    find_in_path(Path::new(name)).unwrap_or_else(|| PathBuf::from(name))
}

fn monitors() -> Monitors {
    let path = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("featheryone/manifest.toml");
    featheryone::manifest::load(&path)
        .map(|m| m.monitors)
        .unwrap_or_default()
}

fn replay_env() -> replay::ReplayEnv {
    replay::ReplayEnv {
        home: home(),
        monitor_lookup: program("hypr-monitor"),
        gsr_notify: program("gsr-notify"),
    }
}

fn replay_run() -> u8 {
    let home = home();
    let result = replay::ReplayConf::load(&home.join(".config/gsr-replay/replay.conf"), &home)
        .and_then(|conf| replay::run(&conf, &replay_env()));
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("gsr-replay: {e}");
            1
        }
    }
}

fn replay_saved(args: &[String]) -> u8 {
    let (Some(clip), Some(kind)) = (args.first(), args.get(1)) else {
        eprintln!("usage: gsr-replay-saved <file> <type>");
        return 2;
    };
    let window = Command::new(program("hyprctl"))
        .args(["activewindow", "-j"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let scheme = home().join(".config/hypr/scheme/current.conf");
    match replay::saved(Path::new(clip), kind, &window, &scheme, &replay_env()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("gsr-replay-saved: {e}");
            1
        }
    }
}
