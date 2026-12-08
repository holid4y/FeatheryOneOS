//! feathery: the command line of the FeatheryOne core.

mod client;
mod doctor;
mod integrity_cmd;
mod launch;
mod log_cmd;
mod notify_cmd;
mod pc_health;
mod root_cmd;
mod shadow;
mod status;
mod stream_cmd;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: feathery <status [--json] [--only parts]|notify|doctor|root ...|log|manifest check [file]|integrity check|capture|stream [status|include APP|exclude APP|reset APP|test]|monitor main|top>";

/// The manifest the CLI and the launchers read: `$XDG_CONFIG_HOME/featheryone/manifest.toml`.
pub fn launch_manifest_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default()
        .join("featheryone")
        .join("manifest.toml")
}

fn manifest_check(path: Option<&String>) -> u8 {
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let config = std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
            match config {
                Some(dir) => dir.join("featheryone").join("manifest.toml"),
                None => {
                    eprintln!(
                        "feathery manifest check: neither HOME nor XDG_CONFIG_HOME is set; pass the file"
                    );
                    return 2;
                }
            }
        }
    };
    match featheryone::manifest::load(&path) {
        Ok(manifest) => {
            let n = manifest.launchers.len();
            println!(
                "{}: ok, {n} launcher{}",
                path.display(),
                if n == 1 { "" } else { "s" }
            );
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `pc-health` invoked by its link name: asks the daemon for a health round.
pub fn pc_health(args: &[String]) -> ExitCode {
    ExitCode::from(pc_health::run(args))
}

/// The CLI invoked as `feathery`: dispatches the subcommand and returns the exit code.
pub fn main(args: &[String]) -> ExitCode {
    let code = match args.first().map(String::as_str) {
        Some("launch") => match args.get(1) {
            Some(name) => launch::run(name, &args[2..]),
            None => {
                eprintln!("usage: feathery launch NAME [arguments...]");
                2
            }
        },
        Some("notify") => notify_cmd::run(&args[1..]),
        Some("integrity") => integrity_cmd::run(&args[1..]),
        Some("stream") => stream_cmd::run(&args[1..]),
        Some("monitor") => crate::session_tools::monitor_role(&args[1..]),
        Some("doctor") => doctor::run(),
        Some("root") => root_cmd::run(&args[1..]),
        Some("log") => log_cmd::run(&args[1..]),
        Some("status") => status::run(&args[1..]),
        Some("shadow") if args.get(1).map(String::as_str) == Some("report") => shadow::run(),
        Some("manifest") if args.get(1).map(String::as_str) == Some("check") => {
            manifest_check(args.get(2))
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    };
    ExitCode::from(code)
}

/// The launcher invoked by its link name (`mc-java`, `game-on-main`...): what `feathery` does
/// when it is not invoked as `feathery`.
pub fn launcher(name: &str, args: &[String]) -> ExitCode {
    ExitCode::from(launch::run(name, args))
}
