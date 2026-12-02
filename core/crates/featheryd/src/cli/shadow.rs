use std::process::Command;

use featheryone::protocol::{Reply, Request};
use featheryone::shadow::{
    compare_status, python_feathery, Comparison, ShadowHistory, CLEAN_DAYS_FOR_SWITCH, KEEP_DAYS,
};
use featheryone::status::Sources;

use super::client;

const MAX_RSS_KIB: u64 = 15 * 1024;

fn rss_kib(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

const SHOWN_DIFFERENCES: usize = 10;

fn print_history(today: &str, history: &ShadowHistory) -> u32 {
    let Some(since) = &history.since else {
        println!("history: no comparison recorded yet");
        return 0;
    };
    println!(
        "history: {} comparisons since {since}",
        history.total_comparisons()
    );
    let day = history.days.get(today).cloned().unwrap_or_default();
    println!(
        "today: {} clean, {} differences, {} undetermined",
        day.clean.values().sum::<u32>(),
        day.differences,
        day.undetermined
    );
    let streak = history.clean_streak(today);
    if history.criterion_met(today) {
        println!("ok: switch criterion met ({streak} full days in a row without a difference)");
    } else {
        println!("full days in a row without a difference: {streak} of {CLEAN_DAYS_FOR_SWITCH}");
    }
    if !history.differences.is_empty() {
        println!(
            "differences in the last {KEEP_DAYS} days: {} (most recent)",
            history.differences.len()
        );
        for d in history.differences.iter().rev().take(SHOWN_DIFFERENCES) {
            println!("  {} {}: {}", d.time, d.kind, d.detail);
        }
    }
    day.differences
}

pub fn run() -> u8 {
    let mut diffs = 0;
    let mut diff = |text: String| {
        diffs += 1;
        println!("difference: {text}");
    };
    let pid = match client::request(Request::DaemonInfo) {
        Ok(Reply::DaemonInfo {
            version,
            shadow,
            pid,
            started,
        }) => {
            let mode = if shadow { "shadow" } else { "active" };
            println!("ok: featheryd {version} running since {started} (mode {mode})");
            pid
        }
        Ok(other) => {
            println!("difference: unexpected response from featheryd: {other:?}");
            return 1;
        }
        Err(e) => {
            println!("difference: {e}");
            println!("  how to fix: systemctl --user start featheryd.service");
            return 1;
        }
    };
    match client::request(Request::ManifestStatus) {
        Ok(Reply::ManifestStatus {
            error: Some(error), ..
        }) => diff(format!("manifest rejected: {error}")),
        Ok(Reply::ManifestStatus {
            loaded, launchers, ..
        }) => println!(
            "ok: manifest {}, {} launcher(s)",
            if loaded {
                "loaded"
            } else {
                "absent (defaults)"
            },
            launchers.len()
        ),
        Ok(other) => diff(format!("unexpected response from featheryd: {other:?}")),
        Err(e) => diff(e.to_string()),
    }
    let unit = featheryone::manifest::load(&super::launch_manifest_path())
        .map(|m| m.notify.game_unit)
        .unwrap_or_else(|_| "gsr-replay.service".into());
    let systemd_open = Command::new("systemctl")
        .args(["--user", "-q", "is-active", &unit])
        .status()
        .is_ok_and(|s| s.success());
    match client::request(Request::GameStatus) {
        Ok(Reply::Game { known: true, open }) if open == systemd_open => println!(
            "ok: game state matches systemd ({})",
            if open { "game open" } else { "no game" }
        ),
        Ok(Reply::Game { known: true, open }) => diff(format!(
            "game state: featheryd says {open}, systemd says {systemd_open} ({unit})"
        )),
        Ok(Reply::Game { known: false, .. }) => {
            diff(format!("featheryd does not know the game state ({unit})"))
        }
        Ok(other) => diff(format!("unexpected response from featheryd: {other:?}")),
        Err(e) => diff(e.to_string()),
    }
    match Sources::from_env() {
        None => diff("HOME is missing, cannot build the status".into()),
        Some(sources) => match python_feathery(&sources.home) {
            None => println!("ok: no Python feathery to compare with (switch already done?)"),
            Some(python) => match compare_status(&sources, &python) {
                Comparison::Clean => println!("ok: status matches the Python feathery"),
                Comparison::Differs(detail) | Comparison::Undetermined(detail) => diff(detail),
            },
        },
    }
    match client::request(Request::ShadowHistory) {
        Ok(Reply::ShadowHistory { today, history }) => {
            let today_differences = print_history(&today, &history);
            if today_differences > 0 {
                diff(format!(
                    "{today_differences} difference(s) recorded today in the history"
                ));
            }
        }
        Ok(other) => diff(format!("unexpected response from featheryd: {other:?}")),
        Err(e) => diff(e.to_string()),
    }
    match rss_kib(pid) {
        Some(rss) if rss < MAX_RSS_KIB => println!("ok: featheryd using {rss} KiB of memory"),
        Some(rss) => diff(format!(
            "featheryd using {rss} KiB (the limit is {MAX_RSS_KIB})"
        )),
        None => diff(format!("could not read the memory of process {pid}")),
    }
    u8::from(diffs > 0)
}
