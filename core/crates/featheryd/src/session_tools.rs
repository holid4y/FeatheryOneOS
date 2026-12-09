//! The shortcuts and the replay invoked by their usual names (`mic-toggle`, `gsr-replay`...):
//! after the switch those names in `~/.local/bin` become links to the single binary, and the
//! Hyprland binds and the replay unit stay the same.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use featheryone::launch_env::find_in_path;
use featheryone::manifest::Monitors;
use featheryone_dualboot::discord::{self, RestoreTiming, StderrSink};
use featheryone_session::{
    game_mode, glass, hdr, mic, peek, replay, screenshot, tf2_focus, window_audio, workspace_cycle,
};

/// Runs the shortcut with that name; `None` when the name is not a session shortcut.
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
        "discord-vc" => discord_vc(args, &mut out),
        "os-switch" => os_switch(args, &mut out),
        "os-switch-sync" => os_switch_sync(),
        "hypr-monitor" => monitor_role(args),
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
        "glass" => glass::run(&glass::Glass::default(), args, &mut err),
        "hdr-toggle" => hdr::run(
            &hdr::HdrToggle {
                hyprctl: program("hyprctl"),
                qs: program("qs"),
                monitors: monitors(),
                ..hdr::HdrToggle::default()
            },
            args.first().map(String::as_str),
            &mut out,
            &mut err,
        ),
        "game-mode-hook" => game_mode::run(&game_mode::GameModeHook::default(), args, &mut err),
        "workspace-cycle" => {
            workspace_cycle::run(&workspace_cycle::WorkspaceCycle::default(), &mut err)
        }
        "gsr-replay" => replay_run(),
        "gsr-replay-saved" => replay_saved(args),
        _ => return None,
    };
    Some(ExitCode::from(code))
}

/// Refusal for the switch when the manifest has no shared disk.
fn no_shared_disk(command: &str) -> u8 {
    eprintln!(
        "{command}: the disk shared with Windows is not in the manifest; set `hdd` in the [dual_boot] section"
    );
    1
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// The `discord-vc` command (`save|restore|status`): paths come from the manifest.
fn discord_vc(args: &[String], out: &mut io::StdoutLock<'static>) -> u8 {
    let section = featheryone_dualboot::options::dual_boot_section();
    if section.shared_disk().is_none() {
        return no_shared_disk("discord-vc");
    }
    let env = featheryone_dualboot::options::discord_env(&section);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("discord-vc: could not start the single-thread runtime");
        return 1;
    };
    runtime.block_on(async {
        let mut sink = StderrSink::new(io::stderr());
        discord::run(&env, &RestoreTiming::default(), args, out, &mut sink).await
    })
}

/// `os-switch-sync` as a name of the single binary: the Linux state goes to Windows using the
/// section's paths; arguments are ignored (the original script ignored them too).
fn os_switch_sync() -> u8 {
    let section = featheryone_dualboot::options::dual_boot_section();
    if section.shared_disk().is_none() {
        return no_shared_disk("os-switch-sync");
    }
    let env = featheryone_dualboot::options::os_switch_sync_env(&section);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("os-switch-sync: could not start the single-thread runtime");
        return 1;
    };
    runtime.block_on(async {
        let mut err = io::stderr();
        featheryone_dualboot::os_switch_sync::run(&env, &mut err).await
    })
}

/// The `os-switch` command (`windows [--now]` | `status` | `setup` | `sync`): the production
/// paths come from `options`, the same ones the original script used.
fn os_switch(args: &[String], out: &mut io::StdoutLock<'static>) -> u8 {
    if featheryone_dualboot::options::dual_boot_section()
        .shared_disk()
        .is_none()
    {
        return no_shared_disk("os-switch");
    }
    let env = featheryone_dualboot::options::os_switch_env();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("os-switch: could not start the single-thread runtime");
        return 1;
    };
    runtime.block_on(async {
        let mut sink = io::stderr();
        featheryone_dualboot::os_switch::run(&env, args, out, &mut sink).await
    })
}

/// `hypr-monitor main|top` (and `feathery monitor`): the connector for each role right now.
pub fn monitor_role(args: &[String]) -> u8 {
    let role = match args.first().map(String::as_str) {
        Some("main") => featheryone::monitors::Role::Main,
        Some("top") => featheryone::monitors::Role::Top,
        _ => {
            eprintln!("usage: hypr-monitor main|top");
            return 2;
        }
    };
    let output = std::process::Command::new(program("hyprctl"))
        .args(["-j", "monitors"])
        .output();
    let list: Vec<serde_json::Value> = match output {
        Ok(out) if out.status.success() => serde_json::from_slice(&out.stdout).unwrap_or_default(),
        _ => {
            eprintln!("hypr-monitor: Hyprland did not answer");
            return 1;
        }
    };
    match featheryone::monitors::find(&list, role, &monitors()) {
        Some(monitor) => {
            println!("{}", monitor["name"].as_str().unwrap_or_default());
            0
        }
        None => {
            eprintln!("hypr-monitor: no connected monitor with that role");
            1
        }
    }
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// The program from PATH, as the script would find it; if not found, the bare name (the error
/// shows up when it runs, as in the script).
fn program(name: &str) -> PathBuf {
    find_in_path(Path::new(name)).unwrap_or_else(|| PathBuf::from(name))
}

/// The monitor models from the manifest; an unreadable manifest falls back to automatic.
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

/// The `gsr-replay` command: reads `replay.conf` and replaces the process with the recorder.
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

/// The `gsr-replay-saved` command: the recorder calls it with the clip path and the kind.
pub fn replay_saved(args: &[String]) -> u8 {
    let (Some(clip), Some(kind)) = (args.first(), args.get(1)) else {
        eprintln!("usage: gsr-replay-saved <file> <kind>");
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
