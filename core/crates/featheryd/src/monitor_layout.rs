//! Monitor roles for Hyprland: whenever a monitor is added or removed, resolves the main and
//! the top monitor (`featheryone::monitors`) and writes `$XDG_CONFIG_HOME/hypr/monitors.lua`,
//! which `hyprland.lua` loads, with the best mode of each (native resolution at the highest
//! refresh rate). It only reloads Hyprland when a role or a mode changes; a role with no
//! monitor connected stays with its previous holder (a TV that is switched off changes
//! nothing). Nothing did this before the core, so it runs in both modes.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use featheryone::log::{log, Priority};
use featheryone::monitors;
use serde_json::Value;

use crate::Core;

const MODULE: &str = "session";
/// Settling wait after a Hyprland reload before restarting Waywallen's display client so its
/// router registers the final native resolution instead of an initial EDID preferred mode.
const WAYWALLEN_SETTLE: Duration = Duration::from_millis(600);

pub fn layout_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default()
        .join("hypr/monitors.lua")
}

/// The new file contents, or `None` when nothing changes.
fn wanted(
    list: &[Value],
    config: &featheryone::manifest::Monitors,
    current: &str,
) -> Option<String> {
    let previous = monitors::parse_lua(current);
    let (main, top) = monitors::resolve(list, config, &previous);
    // Monitor connected: its description and mode; role without a monitor: what was stored.
    let slot = |m: Option<&Value>, description: Option<String>, mode: Option<String>| match m {
        Some(m) => (
            m["description"].as_str().map(str::to_owned),
            Some(monitors::best_mode(m)).filter(|mode| !mode.is_empty()),
        ),
        None => (description, mode),
    };
    let (main_desc, main_mode) = slot(main, previous.main, previous.main_mode);
    let (mut top_desc, mut top_mode) = slot(top, previous.top, previous.top_mode);
    // A top monitor that became the main one (the other was switched off) must not keep both
    // roles: both Hyprland rules would apply to the same screen and the top one would move its
    // position.
    if top_desc.is_some() && top_desc == main_desc {
        (top_desc, top_mode) = (None, None);
    }
    let text = monitors::render_lua(
        monitors::Slot {
            description: main_desc.as_deref(),
            mode: main_mode.as_deref(),
        },
        monitors::Slot {
            description: top_desc.as_deref(),
            mode: top_mode.as_deref(),
        },
    );
    (text != current).then_some(text)
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("lua.feathery-partial");
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path)
}

pub async fn sync(core: &Rc<RefCell<Core>>, requests: &Path) {
    let answer = match featheryone::hypr::ask(requests, "j/monitors").await {
        Ok(answer) => answer,
        Err(e) => {
            log(
                Priority::Warning,
                MODULE,
                "monitors.unreadable",
                &format!("monitors unreadable: {e}"),
            );
            return;
        }
    };
    let Ok(list) = serde_json::from_str::<Vec<Value>>(&answer) else {
        log(
            Priority::Warning,
            MODULE,
            "monitors.unreadable",
            "j/monitors reply is not JSON",
        );
        return;
    };
    let path = layout_path();
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let config = core.borrow().manifest.monitors.clone();
    let (main_live, top_live) = monitors::resolve(&list, &config, &monitors::parse_lua(&current));
    let both_names = main_live.zip(top_live).and_then(|(m, t)| {
        Some((
            m["name"].as_str()?.to_owned(),
            t["name"].as_str()?.to_owned(),
        ))
    });
    let Some(text) = wanted(&list, &config, &current) else {
        if let Some((main_name, top_name)) = both_names {
            place_default_workspaces(core, requests, &main_name, &top_name).await;
        }
        return;
    };
    if let Err(e) = write_atomic(&path, &text) {
        log(
            Priority::Error,
            MODULE,
            "monitors.write-failed",
            &format!("{} not written: {e}", path.display()),
        );
        return;
    }
    let summary = text
        .lines()
        .filter(|l| l.starts_with("MON_"))
        .collect::<Vec<_>>()
        .join("; ");
    log(
        Priority::Info,
        MODULE,
        "monitors.roles",
        &format!("monitor roles: {summary}"),
    );
    if let Err(e) = featheryone::hypr::ask(requests, "reload").await {
        log(
            Priority::Warning,
            MODULE,
            "monitors.reload-failed",
            &format!("Hyprland did not reload: {e}"),
        );
        return;
    }
    if let Some((main_name, top_name)) = both_names {
        place_default_workspaces(core, requests, &main_name, &top_name).await;
    }
    refresh_waywallen(core, requests.to_path_buf());
}

/// When both monitors are connected, ensures workspace 1 lives on the main screen and workspace 2
/// on the secondary screen (a workspace created while only one screen was active does not migrate
/// on `reload` alone).
async fn place_default_workspaces(
    core: &Rc<RefCell<Core>>,
    requests: &Path,
    main_name: &str,
    top_name: &str,
) {
    if core.borrow().shadow || core.borrow().game == Some(true) {
        return;
    }
    let main_q = featheryone::python_json::string(main_name, true);
    let top_q = featheryone::python_json::string(top_name, true);
    let lua = format!(
        "eval pcall(function() hl.dispatch(hl.dsp.workspace.move({{workspace=\"1\", monitor={main_q}}})) end); \
         pcall(function() hl.dispatch(hl.dsp.workspace.move({{workspace=\"2\", monitor={top_q}}})) end); \
         hl.dispatch(hl.dsp.focus({{monitor={top_q}}})); \
         hl.dispatch(hl.dsp.focus({{workspace=\"2\", on_current_monitor=true}})); \
         hl.dispatch(hl.dsp.focus({{monitor={main_q}}})); \
         hl.dispatch(hl.dsp.focus({{workspace=\"1\", on_current_monitor=true}}))"
    );
    let _ = featheryone::hypr::ask(requests, &lua).await;
}

/// Restarts Waywallen after a real role/mode change in `monitors.lua` so its display router
/// re-registers the output at the final resolution, preserving the paused state when game mode is
/// active.
fn refresh_waywallen(core: &Rc<RefCell<Core>>, requests: PathBuf) {
    if core.borrow().shadow {
        return;
    }
    let Some(bus) = core.borrow().bus.clone() else {
        return;
    };
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    tokio::task::spawn_local(async move {
        let quit = bus
            .call_method(
                Some("org.waywallen.waywallen.Daemon"),
                "/org/waywallen/waywallen/Daemon",
                Some("org.waywallen.waywallen.Daemon1"),
                "Quit",
                &(),
            )
            .await;
        if quit.is_err() {
            return;
        }
        tokio::time::sleep(WAYWALLEN_SETTLE).await;
        let cmd = format!(
            "dispatch hl.dsp.exec_cmd(\"{}/.local/bin/waywallen-start\")",
            home.display()
        );
        let _ = featheryone::hypr::ask(&requests, &cmd).await;
        let game_mode = tokio::process::Command::new("qs")
            .args(["-c", "caelestia", "ipc", "call", "gameMode", "isEnabled"])
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true");
        if game_mode {
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let paused = bus
                    .call_method(
                        Some("org.waywallen.waywallen.Daemon"),
                        "/org/waywallen/waywallen/Daemon",
                        Some("org.waywallen.waywallen.Daemon1"),
                        "Pause",
                        &(),
                    )
                    .await;
                if paused.is_ok() {
                    break;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn screen(name: &str, description: &str, refresh: f64) -> Value {
        json!({"name": name, "description": description, "refreshRate": refresh,
               "width": 1920, "height": 1080, "disabled": false})
    }

    #[test]
    fn writes_the_roles_once_and_keeps_the_top_while_it_is_off() {
        let config = Default::default();
        let both = [
            screen("DP-2", "Main 144", 144.0),
            screen("HDMI-A-1", "TV 60", 60.0),
        ];
        let first = wanted(&both, &config, "").unwrap();
        assert!(first.contains("MON_MAIN = \"desc:Main 144\""), "{first}");
        assert!(first.contains("MON_TOP = \"desc:TV 60\""), "{first}");
        assert_eq!(wanted(&both, &config, &first), None);
        // TV switched off: nothing changes.
        assert_eq!(wanted(&both[..1], &config, &first), None);
        // The 165 Hz ultrawide arrives: it becomes the main one, the TV stays on top.
        let new_desk = [
            screen("DP-1", "Wide 165", 165.0),
            screen("HDMI-A-1", "TV 60", 60.0),
        ];
        let second = wanted(&new_desk, &config, &first).unwrap();
        assert!(second.contains("MON_MAIN = \"desc:Wide 165\""), "{second}");
        assert!(second.contains("MON_TOP = \"desc:TV 60\""), "{second}");
    }

    #[test]
    fn the_tv_is_gone_and_the_ultrawide_arrives_at_60_hz() {
        let config = Default::default();
        // Before: only the desk monitor is on; the broken TV stays stored as the top one.
        let today = "MON_MAIN = \"desc:Desk 144\"\nMON_TOP = \"desc:TV 60\"\n";
        let mut lc = screen("DP-2", "Desk 144", 143.98);
        lc["availableModes"] = json!(["1920x1080@60.00Hz", "1920x1080@143.98Hz"]);
        let mut wide = screen("DP-1", "Ultrawide 165", 59.97);
        wide["width"] = json!(3440);
        wide["height"] = json!(1440);
        wide["availableModes"] = json!(["3440x1440@59.97Hz", "3440x1440@165.00Hz"]);
        let text = wanted(&[lc.clone(), wide], &config, today).unwrap();
        assert!(text.contains("MON_MAIN = \"desc:Ultrawide 165\""), "{text}");
        assert!(
            text.contains("MON_MAIN_MODE = \"3440x1440@165.00\""),
            "{text}"
        );
        assert!(text.contains("MON_TOP = \"desc:Desk 144\""), "{text}");
        assert!(
            text.contains("MON_TOP_MODE = \"1920x1080@143.98\""),
            "{text}"
        );
        // Ultrawide switched off (the DP link drops): the desk monitor becomes the main one and
        // leaves the top role.
        let alone = wanted(std::slice::from_ref(&lc), &config, &text).unwrap();
        assert!(alone.contains("MON_MAIN = \"desc:Desk 144\""), "{alone}");
        assert!(alone.contains("MON_TOP = \"\""), "{alone}");
        assert!(alone.contains("MON_TOP_MODE = \"\""), "{alone}");
        assert_eq!(wanted(std::slice::from_ref(&lc), &config, &alone), None);
        // Ultrawide back: everything as before.
        let mut wide = screen("DP-1", "Ultrawide 165", 165.0);
        wide["width"] = json!(3440);
        wide["height"] = json!(1440);
        assert_eq!(
            wanted(&[lc, wide], &config, &alone).as_deref(),
            Some(text.as_str())
        );
    }
}
