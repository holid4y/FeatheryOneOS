//! `workspace-cycle` (numpad 2): on the monitor where the mouse is, switches to the next
//! workspace that is not showing on another monitor, bringing it to this monitor, and announces
//! which one it landed on through Caelestia. The cycle goes through the bar's workspaces (1 up
//! to `bar.workspaces.shown` in Caelestia's shell.json), empty ones included, and through any
//! that exist beyond them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

/// Caelestia's default for `bar.workspaces.shown`.
const SHOWN_DEFAULT: i64 = 5;

#[derive(Debug, Clone)]
pub struct WorkspaceCycle {
    pub hyprctl: PathBuf,
    pub qs: PathBuf,
    /// Caelestia's shell.json (how many workspaces the bar shows).
    pub shell_config: PathBuf,
}

impl Default for WorkspaceCycle {
    fn default() -> Self {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
            });
        Self {
            hyprctl: "hyprctl".into(),
            qs: "qs".into(),
            shell_config: config.join("caelestia/shell.json"),
        }
    }
}

/// `bar.workspaces.shown` from shell.json; with no file or no key, Caelestia's default.
pub fn shown_workspaces(shell_json: Option<&str>) -> i64 {
    shell_json
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|c| c["bar"]["workspaces"]["shown"].as_i64())
        .filter(|n| *n > 0)
        .unwrap_or(SHOWN_DEFAULT)
}

/// The workspaces in the cycle: 1 up to `shown` (empty ones too) plus any regular ones beyond.
pub fn cycle_ids(existing: &[i64], shown: i64) -> Vec<i64> {
    let mut ids: Vec<i64> = (1..=shown).chain(existing.iter().copied()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub active: i64,
    pub focused: bool,
}

impl Monitor {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// The monitors from `hyprctl -j monitors`, with the logical size (divided by the scale and
/// rotated when the transform swaps the sides).
pub fn monitors(json: &Value) -> Vec<Monitor> {
    json.as_array()
        .into_iter()
        .flatten()
        .filter(|m| !m["disabled"].as_bool().unwrap_or(false))
        .filter_map(|m| {
            let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
            let (mut width, mut height) = (m["width"].as_f64()?, m["height"].as_f64()?);
            if m["transform"].as_i64().unwrap_or(0) % 2 == 1 {
                std::mem::swap(&mut width, &mut height);
            }
            Some(Monitor {
                name: m["name"].as_str()?.to_owned(),
                x: m["x"].as_f64()?,
                y: m["y"].as_f64()?,
                width: width / scale,
                height: height / scale,
                active: m["activeWorkspace"]["id"].as_i64()?,
                focused: m["focused"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// The ids of the regular workspaces (special ones have a negative id).
pub fn workspace_ids(json: &Value) -> Vec<i64> {
    let mut ids: Vec<i64> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["id"].as_i64())
        .filter(|id| *id > 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// The monitor under the mouse; with no mouse position or outside all of them, the focused one.
pub fn target_monitor(monitors: &[Monitor], cursor: Option<(f64, f64)>) -> Option<&Monitor> {
    cursor
        .and_then(|(x, y)| monitors.iter().find(|m| m.contains(x, y)))
        .or_else(|| monitors.iter().find(|m| m.focused))
        .or_else(|| monitors.first())
}

/// The next workspace after the monitor's current one, in id order and wrapping around,
/// skipping those showing on another monitor. `None` when there is no other.
pub fn next_workspace(monitors: &[Monitor], target: &Monitor, ids: &[i64]) -> Option<i64> {
    let shown_elsewhere: Vec<i64> = monitors
        .iter()
        .filter(|m| m.name != target.name)
        .map(|m| m.active)
        .collect();
    let candidates: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| *id != target.active && !shown_elsewhere.contains(id))
        .collect();
    candidates
        .iter()
        .copied()
        .find(|id| *id > target.active)
        .or_else(|| candidates.first().copied())
}

fn query(hyprctl: &Path, what: &str) -> Option<Value> {
    let output = Command::new(hyprctl).args(["-j", what]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn eval(hyprctl: &Path, lua: &str) -> bool {
    Command::new(hyprctl)
        .args(["eval", lua])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn toast(cycle: &WorkspaceCycle, level: &str, title: &str, message: &str) {
    let _ = Command::new(&cycle.qs)
        .args([
            "-c",
            "caelestia",
            "ipc",
            "call",
            "toaster",
            level,
            title,
            message,
        ])
        .arg("space_dashboard")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn run(cycle: &WorkspaceCycle, err: &mut dyn Write) -> u8 {
    let (Some(mons), Some(spaces)) = (
        query(&cycle.hyprctl, "monitors"),
        query(&cycle.hyprctl, "workspaces"),
    ) else {
        let _ = writeln!(err, "workspace-cycle: hyprctl did not answer");
        return 1;
    };
    let cursor =
        query(&cycle.hyprctl, "cursorpos").and_then(|c| Some((c["x"].as_f64()?, c["y"].as_f64()?)));
    let mons = monitors(&mons);
    let Some(target) = target_monitor(&mons, cursor) else {
        let _ = writeln!(err, "workspace-cycle: no monitor is enabled");
        return 1;
    };
    let shown = shown_workspaces(std::fs::read_to_string(&cycle.shell_config).ok().as_deref());
    let ids = cycle_ids(&workspace_ids(&spaces), shown);
    let Some(next) = next_workspace(&mons, target, &ids) else {
        toast(
            cycle,
            "info",
            &format!("Workspace {}", target.active),
            "No other free workspace for this monitor.",
        );
        return 0;
    };
    // Keyboard focus may be on the other monitor (a game, for example): it moves to the mouse's
    // monitor first, otherwise on_current_monitor would take the workspace over there.
    let mut lua = String::new();
    if !target.focused {
        lua.push_str(&format!(
            "hl.dispatch(hl.dsp.focus({{monitor={}}})); ",
            featheryone::python_json::string(&target.name, true)
        ));
    }
    lua.push_str(&format!(
        "hl.dispatch(hl.dsp.focus({{workspace={next}, on_current_monitor=true}}))"
    ));
    if !eval(&cycle.hyprctl, &lua) {
        let _ = writeln!(err, "workspace-cycle: Hyprland rejected the switch");
        return 1;
    }
    toast(
        cycle,
        "info",
        &format!("Workspace {next}"),
        &format!("On monitor {}", target.name),
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn two_monitors() -> Vec<Monitor> {
        monitors(&json!([
            {"name": "DP-1", "x": 0, "y": 1080, "width": 3440, "height": 1440, "scale": 1.0,
             "transform": 0, "activeWorkspace": {"id": 1}, "focused": true},
            {"name": "DP-2", "x": 760, "y": 0, "width": 1920, "height": 1080, "scale": 1.0,
             "transform": 0, "activeWorkspace": {"id": 2}, "focused": false},
            {"name": "OFF", "x": 0, "y": 0, "width": 10, "height": 10, "disabled": true,
             "activeWorkspace": {"id": 9}}
        ]))
    }

    #[test]
    fn the_mouse_picks_the_monitor_and_focus_is_the_fallback() {
        let mons = two_monitors();
        assert_eq!(mons.len(), 2, "the disabled one is left out");
        assert_eq!(
            target_monitor(&mons, Some((800.0, 10.0))).unwrap().name,
            "DP-2"
        );
        assert_eq!(
            target_monitor(&mons, Some((10.0, 2000.0))).unwrap().name,
            "DP-1"
        );
        assert_eq!(
            target_monitor(&mons, Some((-5.0, -5.0))).unwrap().name,
            "DP-1"
        );
        assert_eq!(target_monitor(&mons, None).unwrap().name, "DP-1");
    }

    #[test]
    fn scale_and_rotation_change_the_logical_size() {
        let mons = monitors(&json!([
            {"name": "A", "x": 0, "y": 0, "width": 2000, "height": 1000, "scale": 2.0,
             "transform": 1, "activeWorkspace": {"id": 1}}
        ]));
        assert_eq!((mons[0].width, mons[0].height), (500.0, 1000.0));
    }

    #[test]
    fn cycle_skips_what_the_other_monitor_shows_and_wraps_around() {
        let mons = two_monitors();
        let ids = workspace_ids(&json!([
            {"id": 4}, {"id": 1}, {"id": 2}, {"id": 3}, {"id": -98}
        ]));
        assert_eq!(ids, [1, 2, 3, 4]);
        let main = &mons[0];
        assert_eq!(
            next_workspace(&mons, main, &ids),
            Some(3),
            "skips 2, which is on the top monitor"
        );
        let top = &mons[1];
        assert_eq!(
            next_workspace(&mons, top, &ids),
            Some(3),
            "skips 1, which is on the bottom monitor"
        );
        let last = Monitor {
            active: 4,
            ..main.clone()
        };
        assert_eq!(
            next_workspace(&mons, &last, &ids),
            Some(1),
            "wraps around, skipping 2"
        );
    }

    #[test]
    fn empty_bar_workspaces_join_the_cycle() {
        assert_eq!(
            shown_workspaces(Some(r#"{"bar":{"workspaces":{"shown":4}}}"#)),
            4
        );
        assert_eq!(shown_workspaces(Some("{}")), 5);
        assert_eq!(shown_workspaces(None), 5);
        assert_eq!(cycle_ids(&[1, 91], 4), [1, 2, 3, 4, 91]);
        // A single monitor, with windows only on 1: the cycle goes to 2 even though it is empty.
        let one = monitors(&json!([
            {"name": "DP-2", "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0,
             "activeWorkspace": {"id": 1}, "focused": true}
        ]));
        let ids = cycle_ids(&[1], 4);
        assert_eq!(next_workspace(&one, &one[0], &ids), Some(2));
        let last = Monitor {
            active: 4,
            ..one[0].clone()
        };
        assert_eq!(next_workspace(&one, &last, &ids), Some(1));
    }

    #[test]
    fn nothing_to_cycle_when_only_shown_workspaces_exist() {
        let mons = two_monitors();
        assert_eq!(next_workspace(&mons, &mons[0], &[1, 2]), None);
    }
}
