//! `game-mode-hook on|off`: what FeatheryOne adds on top of Caelestia's game mode (which already
//! strips animations, blur, gaps and shadows from Hyprland). Caelestia calls this hook whenever
//! the mode changes, whether the switch came from the shortcut, the tablet panel or the shell
//! itself.
//!
//! - On: the wallpaper stops (Waywallen `Pause`) and transparency switches to plain, with the
//!   glass plugin unloaded from memory.
//! - Off: the wallpaper resumes and the glass comes back if it is the one chosen in the
//!   FeatheryOne colour settings.
//!
//! Transparency is decided by `glass apply`, which already takes game mode into account.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::glass::Glass;

const WAYWALLEN: [&str; 4] = [
    "org.waywallen.waywallen.Daemon",
    "/org/waywallen/waywallen/Daemon",
    "org.waywallen.waywallen.Daemon1",
    "",
];

#[derive(Debug, Clone)]
pub struct GameModeHook {
    pub busctl: PathBuf,
    /// Decides the transparency; already knows game mode asks for plain transparency.
    pub glass: Glass,
}

impl Default for GameModeHook {
    fn default() -> Self {
        Self {
            busctl: "busctl".into(),
            glass: Glass::default(),
        }
    }
}

/// The glass chosen in the colour settings: "liquido" (liquid) or "padrao" (the default, light
/// transparency).
pub fn glass_choice(settings: Option<&str>) -> &'static str {
    let liquid = settings
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .is_some_and(|s| s["appearance"]["glass"] == "liquido");
    if liquid {
        "liquido"
    } else {
        "padrao"
    }
}

/// The Waywallen method for each end of game mode.
pub fn waywallen_method(on: bool) -> &'static str {
    if on {
        "Pause"
    } else {
        "Resume"
    }
}

fn quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn run(hook: &GameModeHook, args: &[String], err: &mut dyn Write) -> u8 {
    let on = match args.first().map(String::as_str) {
        Some("on") => true,
        Some("off") => false,
        _ => {
            let _ = writeln!(err, "usage: game-mode-hook on|off");
            return 2;
        }
    };
    let method = waywallen_method(on);
    let mut code = 0;
    let [dest, path, iface, _] = WAYWALLEN;
    // Without Waywallen running there is nothing to pause: just report it.
    if !quiet(Command::new(&hook.busctl).args(["--user", "call", dest, path, iface, method])) {
        let _ = writeln!(err, "game-mode-hook: Waywallen did not answer {method}");
        code = 1;
    }
    if hook.glass.apply(err) != 0 {
        code = 1;
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_is_light_unless_liquid_was_chosen() {
        assert_eq!(glass_choice(None), "padrao");
        assert_eq!(glass_choice(Some("{}")), "padrao");
        assert_eq!(glass_choice(Some("broken")), "padrao");
        assert_eq!(
            glass_choice(Some(r#"{"appearance":{"glass":"liquido"}}"#)),
            "liquido"
        );
    }

    #[test]
    fn game_mode_pauses_the_wallpaper_and_resumes_it_on_the_way_out() {
        assert_eq!(waywallen_method(true), "Pause");
        assert_eq!(waywallen_method(false), "Resume");
    }
}
