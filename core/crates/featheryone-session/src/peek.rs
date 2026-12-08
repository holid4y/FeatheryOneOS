//! hypr-peek-desktop: hold Super+B to peek at the desktop and, on release, restore the previous
//! workspaces and focus. The empty workspaces of each screen follow the rules in hyprland.lua
//! (91 = main, 92 = top), chosen by the monitor's role (`featheryone::monitors`), never by the
//! order of the connectors.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use featheryone::manifest::Monitors;
use featheryone::monitors::{self, Role};
use serde_json::Value;

/// The empty workspace for each role.
const MAIN_WORKSPACE: i64 = 91;
const TOP_WORKSPACE: i64 = 92;
/// Spares for screens without a role, in the order they appear.
const SPARE_WORKSPACES: std::ops::RangeInclusive<i64> = 93..=99;

/// Runs the peek: `on` saves the current state and jumps to the empty workspaces; `off`
/// restores everything and deletes the state.
pub fn run(
    action: &str,
    hyprctl: &Path,
    state: &Path,
    config: &Monitors,
    err: &mut dyn Write,
) -> u8 {
    match action {
        "on" => on(hyprctl, state, config),
        "off" => off(hyprctl, state),
        _ => {
            let _ = writeln!(err, "Usage: hypr-peek-desktop on|off");
            1
        }
    }
}

fn on(hyprctl: &Path, state: &Path, config: &Monitors) -> u8 {
    if state.exists() {
        return 0;
    }
    let Some(monitors) =
        query(hyprctl, "monitors").and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
    else {
        return 1;
    };
    if monitors.is_empty() {
        return 1;
    }
    let mut workspaces = Vec::new();
    for monitor in &monitors {
        let (Some(name), Some(id)) = (
            monitor["name"].as_str(),
            monitor["activeWorkspace"]["id"].as_i64(),
        ) else {
            return 1;
        };
        workspaces.push((name.to_string(), id));
    }
    let Some(focused) = monitors
        .iter()
        .find(|m| m["focused"].as_bool().is_some_and(|b| b))
        .or_else(|| monitors.first())
        .and_then(|m| m["name"].as_str())
        .map(str::to_string)
    else {
        return 1;
    };
    let address = match query(hyprctl, "activewindow")
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        Some(window) if window.is_object() => window
            .get("address")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => return 1,
    };
    if fs::write(state, state_text(&workspaces, &focused, address.as_deref())).is_err() {
        return 1;
    }
    let special: Vec<Option<i64>> = monitors
        .iter()
        .map(|m| match monitors::role_of(m, &monitors, config) {
            Some(Role::Main) => Some(MAIN_WORKSPACE),
            Some(Role::Top) => Some(TOP_WORKSPACE),
            None => None,
        })
        .collect();
    let mut spares = SPARE_WORKSPACES;
    for (index, (name, _)) in workspaces.iter().enumerate() {
        if focus(hyprctl, "monitor", name).is_err() {
            return 1;
        }
        let workspace = special[index].or_else(|| spares.next());
        let Some(workspace) = workspace else {
            return 1;
        };
        if focus(hyprctl, "workspace", &workspace.to_string()).is_err() {
            return 1;
        }
    }
    if focus(hyprctl, "monitor", &focused).is_err() {
        return 1;
    }
    0
}

fn off(hyprctl: &Path, state: &Path) -> u8 {
    if !state.exists() {
        return 0;
    }
    let Ok(text) = fs::read_to_string(state) else {
        return 1;
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return 1;
    };
    let Some(workspaces) = data["workspaces"].as_array() else {
        return 1;
    };
    for entry in workspaces {
        let (Some(name), Some(id)) = (entry[0].as_str(), entry[1].as_i64()) else {
            return 1;
        };
        if focus(hyprctl, "monitor", name).is_err() {
            return 1;
        }
        if focus(hyprctl, "workspace", &id.to_string()).is_err() {
            return 1;
        }
    }
    let Some(focused) = data["focused"].as_str() else {
        return 1;
    };
    if focus(hyprctl, "monitor", focused).is_err() {
        return 1;
    }
    if let Some(address) = data
        .get("window")
        .and_then(Value::as_str)
        .filter(|a| !a.is_empty())
    {
        if focus(hyprctl, "window", &format!("address:{address}")).is_err() {
            return 1;
        }
    }
    if fs::remove_file(state).is_err() {
        return 1;
    }
    0
}

/// A `-j` query that has to succeed, like check_output in the script.
fn query(hyprctl: &Path, what: &str) -> Option<String> {
    let output = Command::new(hyprctl).args(["-j", what]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

/// A focus dispatch through hyprctl eval; fails if hyprctl complains.
fn focus(hyprctl: &Path, field: &str, value: &str) -> Result<(), ()> {
    let arg = format!(
        "hl.dispatch(hl.dsp.focus({{{field}={}}}))",
        featheryone::python_json::string(value, true)
    );
    let status = Command::new(hyprctl)
        .args(["eval", &arg])
        .stdout(Stdio::null())
        .status()
        .map_err(|_| ())?;
    if status.success() {
        Ok(())
    } else {
        Err(())
    }
}

/// The state JSON in the same compact format as the script (json.dumps).
fn state_text(workspaces: &[(String, i64)], focused: &str, window: Option<&str>) -> String {
    let pairs: Vec<String> = workspaces
        .iter()
        .map(|(name, id)| format!("[{}, {}]", featheryone::python_json::string(name, true), id))
        .collect();
    let window = window
        .map(|w| featheryone::python_json::string(w, true))
        .unwrap_or_else(|| "null".into());
    format!(
        "{{\"workspaces\": [{}], \"focused\": {}, \"window\": {window}}}",
        pairs.join(", "),
        featheryone::python_json::string(focused, true)
    )
}

#[cfg(test)]
mod tests {
    use super::state_text;

    #[test]
    fn state_matches_the_script_json() {
        assert_eq!(
            state_text(
                &[("DP-2".into(), 1), ("HDMI-A-1".into(), 2)],
                "DP-2",
                Some("0x55f2ab")
            ),
            "{\"workspaces\": [[\"DP-2\", 1], [\"HDMI-A-1\", 2]], \"focused\": \"DP-2\", \"window\": \"0x55f2ab\"}"
        );
        assert_eq!(
            state_text(&[("DP-2".into(), 4)], "HDMI-A-1", None),
            "{\"workspaces\": [[\"DP-2\", 4]], \"focused\": \"HDMI-A-1\", \"window\": null}"
        );
    }

    #[test]
    fn json_string_escapes_like_json_dumps() {
        assert_eq!(featheryone::python_json::string("DP-2", true), "\"DP-2\"");
        assert_eq!(
            featheryone::python_json::string("a\"b\\c\n", true),
            "\"a\\\"b\\\\c\\n\""
        );
        assert_eq!(
            featheryone::python_json::string("café", true),
            "\"caf\\u00e9\""
        );
        assert_eq!(
            featheryone::python_json::string("\u{1f600}", true),
            "\"\\ud83d\\ude00\""
        );
    }
}
