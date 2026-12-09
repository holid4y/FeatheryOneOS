//! The role of each monitor. The connector (DP-2, HDMI-A-1...) changes with the order of the
//! cards and a new monitor should not require editing: the manifest `[monitors]` pins a model
//! when wanted, and without it the main one is the highest refresh rate (tie: more pixels) and
//! the top one is the one that already had the role, or the best of the rest.

use serde_json::Value;

use crate::manifest::Monitors;

/// The role of a monitor on the desk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Main,
    Top,
}

/// Who had each role before, by description (Hyprland's `desc:`): the top one stays the same
/// while it is connected. The stored mode follows the role while the monitor is away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Previous {
    pub main: Option<String>,
    pub top: Option<String>,
    pub main_mode: Option<String>,
    pub top_mode: Option<String>,
}

fn text<'a>(monitor: &'a Value, key: &str) -> &'a str {
    monitor[key].as_str().unwrap_or_default()
}

/// The model pinned in the manifest matches the monitor: by the `model` field or inside the
/// description.
fn is_model(monitor: &Value, wanted: &str) -> bool {
    !wanted.is_empty()
        && (text(monitor, "model") == wanted || text(monitor, "description").contains(wanted))
}

/// A mode from Hyprland's `availableModes` (`3440x1440@165.00Hz`): width, height and rate in
/// hundredths of a Hz.
fn parse_mode(mode: &str) -> Option<(u64, u64, u64)> {
    let (size, rate) = mode.trim().split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let hz: f64 = rate.trim_end_matches("Hz").parse().ok()?;
    Some((
        w.parse().ok()?,
        h.parse().ok()?,
        (hz * 100.0).round() as u64,
    ))
}

/// The best mode the monitor accepts: the native resolution (most pixels) and, within it, the
/// highest rate. A new monitor comes up at the EDID `preferred` mode, which is usually 60 Hz:
/// deciding by the current mode would rank a 165 Hz ultrawide behind a 144 Hz one. Without
/// `availableModes` (virtual output), the current mode applies.
fn best(monitor: &Value) -> (u64, u64, u64) {
    let modes = monitor["availableModes"].as_array();
    let parsed = modes
        .into_iter()
        .flatten()
        .filter_map(|m| m.as_str().and_then(parse_mode));
    parsed
        .max_by_key(|&(w, h, rate)| (w * h, rate))
        .unwrap_or_else(|| {
            let refresh = monitor["refreshRate"].as_f64().unwrap_or(0.0);
            (
                monitor["width"].as_u64().unwrap_or(0),
                monitor["height"].as_u64().unwrap_or(0),
                (refresh * 100.0).round() as u64,
            )
        })
}

/// Preference order for main: the rate of the best mode, then pixels.
fn rank(monitor: &Value) -> (u64, u64) {
    let (w, h, rate) = best(monitor);
    (rate, w * h)
}

/// The mode for the Hyprland rule (`3440x1440@165.00`), or empty without data.
pub fn best_mode(monitor: &Value) -> String {
    match best(monitor) {
        (0, _, _) | (_, 0, _) | (_, _, 0) => String::new(),
        (w, h, rate) => format!("{w}x{h}@{}.{:02}", rate / 100, rate % 100),
    }
}

fn same(a: &Value, b: &Value) -> bool {
    text(a, "name") == text(b, "name")
}

/// Physical enabled output: ignores `disabled` and virtual outputs (`FALLBACK`/`HEADLESS`), which
/// appear briefly (~1 s) while a monitor drops HPD on a FreeSync/OSD toggle.
fn is_physical_enabled(monitor: &Value) -> bool {
    if monitor["disabled"].as_bool() == Some(true) {
        return false;
    }
    let name = text(monitor, "name");
    !name.is_empty() && name != "FALLBACK" && !name.starts_with("HEADLESS")
}

/// The main and the top monitor among the enabled ones in `j/monitors`.
pub fn resolve<'a>(
    monitors: &'a [Value],
    config: &Monitors,
    previous: &Previous,
) -> (Option<&'a Value>, Option<&'a Value>) {
    let enabled: Vec<&Value> = monitors.iter().filter(|m| is_physical_enabled(m)).collect();
    let main = enabled
        .iter()
        .find(|m| is_model(m, &config.main))
        .or_else(|| {
            enabled
                .iter()
                .filter(|m| !is_model(m, &config.top))
                .max_by_key(|m| rank(m))
        })
        .copied();
    let others = || {
        enabled
            .iter()
            .copied()
            .filter(move |m| main.is_none_or(|main| !same(m, main)))
    };
    let top = others()
        .find(|m| is_model(m, &config.top))
        .or_else(|| {
            let before = previous.top.as_deref()?;
            others().find(|m| text(m, "description") == before)
        })
        .or_else(|| others().max_by_key(|m| rank(m)));
    (main, top)
}

/// The monitor with the requested role.
pub fn find<'a>(monitors: &'a [Value], role: Role, config: &Monitors) -> Option<&'a Value> {
    let (main, top) = resolve(monitors, config, &Previous::default());
    match role {
        Role::Main => main,
        Role::Top => top,
    }
}

/// The role of a monitor in the list.
pub fn role_of(monitor: &Value, monitors: &[Value], config: &Monitors) -> Option<Role> {
    let (main, top) = resolve(monitors, config, &Previous::default());
    if main.is_some_and(|m| same(m, monitor)) {
        Some(Role::Main)
    } else if top.is_some_and(|m| same(m, monitor)) {
        Some(Role::Top)
    } else {
        None
    }
}

fn lua_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => out.push_str(&format!("\\{}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A role in `monitors.lua`: the monitor description and its mode (empty = Hyprland chooses).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slot<'a> {
    pub description: Option<&'a str>,
    pub mode: Option<&'a str>,
}

/// The `monitors.lua` that `hyprland.lua` loads: the `desc:` selectors and the mode of each
/// role. A role without a monitor stays empty, and `hyprland.lua` skips its rules.
pub fn render_lua(main: Slot, top: Slot) -> String {
    let selector = |description: Option<&str>| {
        lua_string(&description.map(|d| format!("desc:{d}")).unwrap_or_default())
    };
    let mode = |mode: Option<&str>| lua_string(mode.unwrap_or_default());
    format!(
        "-- Generated by featheryd from the connected monitors; do not edit.\n\
         -- Roles: `feathery monitor main|top`; to pin a model, use [monitors] in the manifest.\n\
         MON_MAIN = {}\nMON_TOP = {}\nMON_MAIN_MODE = {}\nMON_TOP_MODE = {}\n",
        selector(main.description),
        selector(top.description),
        mode(main.mode),
        mode(top.mode)
    )
}

/// The roles stored in a `monitors.lua` (so the top one stays the same).
pub fn parse_lua(text: &str) -> Previous {
    let raw = |key: &str| {
        let line = text.lines().find(|l| l.starts_with(key))?;
        let quoted = line.split_once('=')?.1.trim();
        let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
        Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"))
    };
    let description = |key: &str| {
        raw(key)?
            .strip_prefix("desc:")
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
    };
    let mode = |key: &str| raw(key).filter(|m| !m.is_empty());
    Previous {
        main: description("MON_MAIN "),
        top: description("MON_TOP "),
        main_mode: mode("MON_MAIN_MODE "),
        top_mode: mode("MON_TOP_MODE "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn monitor(name: &str, model: &str, description: &str, refresh: f64, w: u64, h: u64) -> Value {
        json!({
            "name": name, "model": model, "description": description,
            "refreshRate": refresh, "width": w, "height": h, "disabled": false,
        })
    }

    fn wide() -> Value {
        monitor(
            "DP-1",
            "Wide34",
            "Acme Electric Company Wide34 H1AK",
            165.0,
            3440,
            1440,
        )
    }
    fn fast24() -> Value {
        monitor(
            "DP-2",
            "Fast24",
            "Acme Electric Company Fast24 HX5R",
            143.98,
            1920,
            1080,
        )
    }
    fn panel() -> Value {
        monitor(
            "HDMI-A-1",
            "Panel",
            "Acme Electric Company Panel 0x01000E00",
            60.0,
            1920,
            1080,
        )
    }

    fn names<'a>(
        pair: (Option<&'a Value>, Option<&'a Value>),
    ) -> (Option<&'a str>, Option<&'a str>) {
        (
            pair.0.map(|m| text(m, "name")),
            pair.1.map(|m| text(m, "name")),
        )
    }

    #[test]
    fn without_a_model_the_fastest_monitor_is_main_and_another_is_top() {
        let config = Monitors::default();
        let today = [panel(), fast24()];
        assert_eq!(
            names(resolve(&today, &config, &Previous::default())),
            (Some("DP-2"), Some("HDMI-A-1"))
        );
        let new_desk = [panel(), wide()];
        assert_eq!(
            names(resolve(&new_desk, &config, &Previous::default())),
            (Some("DP-1"), Some("HDMI-A-1"))
        );
    }

    #[test]
    fn the_previous_top_keeps_its_role_while_connected() {
        let config = Monitors::default();
        let all = [fast24(), panel(), wide()];
        let previous = Previous {
            top: Some(text(&panel(), "description").to_owned()),
            ..Previous::default()
        };
        assert_eq!(
            names(resolve(&all, &config, &previous)),
            (Some("DP-1"), Some("HDMI-A-1"))
        );
    }

    #[test]
    fn a_model_in_the_manifest_wins_over_the_automatic_choice() {
        let config = Monitors {
            main: "Fast24".into(),
            top: "Wide".into(),
        };
        let all = [wide(), fast24(), panel()];
        assert_eq!(
            names(resolve(&all, &config, &Previous::default())),
            (Some("DP-2"), Some("DP-1"))
        );
        assert_eq!(role_of(&all[2], &all, &config), None);
    }

    #[test]
    fn one_monitor_is_main_and_disabled_ones_have_no_role() {
        let config = Monitors::default();
        assert_eq!(
            names(resolve(&[fast24()], &config, &Previous::default())),
            (Some("DP-2"), None)
        );
        let mut off = wide();
        off["disabled"] = json!(true);
        let pair = [off, panel()];
        assert_eq!(
            find(&pair, Role::Main, &config).map(|m| text(m, "name")),
            Some("HDMI-A-1")
        );
        assert_eq!(find(&[], Role::Main, &config), None);
    }

    #[test]
    fn the_lua_file_round_trips_and_escapes_quotes() {
        let main = Slot {
            description: Some("Acme \"Wide\" 34"),
            mode: Some("3440x1440@165.00"),
        };
        let lua = render_lua(main, Slot::default());
        assert!(
            lua.contains("MON_MAIN = \"desc:Acme \\\"Wide\\\" 34\""),
            "{lua}"
        );
        assert!(lua.contains("MON_TOP = \"\""), "{lua}");
        assert!(
            lua.contains("MON_MAIN_MODE = \"3440x1440@165.00\""),
            "{lua}"
        );
        assert!(lua.contains("MON_TOP_MODE = \"\""), "{lua}");
        assert_eq!(
            parse_lua(&lua),
            Previous {
                main: Some("Acme \"Wide\" 34".into()),
                main_mode: Some("3440x1440@165.00".into()),
                ..Previous::default()
            }
        );
        assert_eq!(parse_lua(""), Previous::default());
    }

    /// The ultrawide as it arrives over DP: Hyprland brings it up at the EDID `preferred` mode
    /// (60 Hz), but it accepts 165 Hz at native, so it has to be the main one, in native mode.
    fn wide_at_preferred() -> Value {
        let mut m = wide();
        m["refreshRate"] = json!(59.97);
        m["availableModes"] = json!([
            "3440x1440@59.97Hz",
            "3440x1440@165.00Hz",
            "3440x1440@100.00Hz",
            "2560x1080@60.00Hz",
            "1920x1080@165.00Hz",
        ]);
        m
    }

    #[test]
    fn a_new_monitor_is_ranked_by_what_it_supports_not_by_its_first_mode() {
        let config = Monitors::default();
        let mut fast = fast24();
        fast["availableModes"] = json!(["1920x1080@60.00Hz", "1920x1080@143.98Hz"]);
        let desk = [fast.clone(), wide_at_preferred()];
        let (main, top) = resolve(&desk, &config, &Previous::default());
        assert_eq!(main.map(|m| text(m, "name")), Some("DP-1"));
        assert_eq!(top.map(|m| text(m, "name")), Some("DP-2"));
        assert_eq!(best_mode(main.unwrap()), "3440x1440@165.00");
        assert_eq!(best_mode(&fast), "1920x1080@143.98");
    }

    #[test]
    fn the_best_mode_prefers_the_native_resolution_over_a_faster_smaller_one() {
        let mut m = fast24();
        m["availableModes"] = json!(["2560x1440@144.00Hz", "1920x1080@240.00Hz"]);
        assert_eq!(best_mode(&m), "2560x1440@144.00");
        // Without a mode list (virtual output): the current mode.
        assert_eq!(best_mode(&fast24()), "1920x1080@143.98");
        assert_eq!(best_mode(&json!({})), "");
        assert_eq!(parse_mode("bogus"), None);
    }

    #[test]
    fn virtual_fallback_outputs_are_ignored_during_hotplug() {
        let config = Monitors::default();
        let fallback = monitor("FALLBACK", "", "", 60.0, 1920, 1080);
        let headless = monitor("HEADLESS-1", "", "headless", 60.0, 1920, 1080);
        assert_eq!(
            names(resolve(
                &[fallback, headless],
                &config,
                &Previous::default()
            )),
            (None, None)
        );
    }
}
