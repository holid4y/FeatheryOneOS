//! The Caelestia palette: the current `scheme.json`, an unreadable accent and an accent with no
//! colour, with `wallpaper-sync` restarted over the user D-Bus in active mode.
//!
//! The problem and ok texts stay in Portuguese on purpose: the shadow comparison matches them
//! against what the legacy `pc-health` script writes.

use std::path::Path;

use serde_json::Value;
use zbus::Connection;

use crate::systemd;
use crate::{Level, Outcome, Problem};

/// The service that regenerates the palette.
const WALLPAPER_SYNC: &str = "wallpaper-sync.service";

/// The palette as the check reads it: only the accent matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub primary: Option<String>,
}

/// Reads the accent from `scheme.json`; a missing file, invalid JSON or a missing `colours` key
/// all count as unreadable and raise the same warning.
pub fn palette_of(path: &Path) -> Result<Palette, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {e}"))?;
    let colours = value.get("colours").ok_or("'colours'")?;
    Ok(Palette {
        primary: colours
            .get("primary")
            .and_then(Value::as_str)
            .map(String::from),
    })
}

/// An accent with no real colour, `ffffff` or `000000` (the placeholder palette the generator
/// emits when it cannot read the wallpaper).
pub fn is_plain(primary: Option<&str>) -> bool {
    primary
        .map(|p| p.to_lowercase())
        .is_some_and(|p| p == "ffffff" || p == "000000")
}

/// The warning for an unreadable palette, with how to fix it.
pub fn unreadable_problem() -> Problem {
    Problem {
        level: Level::Warning,
        text: "Caelestia palette unreadable".into(),
        fix: "systemctl --user restart wallpaper-sync".into(),
        kind: String::new(),
    }
}

/// The start of the colourless-accent text; the shadow comparison recognises the script's
/// problem by it.
pub const PLAIN_PREFIX: &str = "Theme has no accent colour (primary #";

/// The start of the ok line, so the shadow comparison can confirm the palette is fine.
pub const OK_PREFIX: &str = "theme ok (accent #";

/// The warning for an accent that is still colourless, with the `#` and the value as read.
pub fn plain_problem(primary: &str) -> Problem {
    Problem {
        level: Level::Warning,
        text: format!("{PLAIN_PREFIX}{primary})"),
        fix: "Change the wallpaper or press Super+Shift+W".into(),
        kind: String::new(),
    }
}

/// The fixed entry, when `wallpaper-sync` regenerated the palette.
pub const REPAIRED: &str = "Theme had no accent colour; palette regenerated";

/// The ok line, with `#None` when there was no accent.
pub fn ok_line(primary: Option<&str>) -> String {
    format!("theme ok (accent #{})", primary.unwrap_or("None"))
}

/// The check: reads the accent; a placeholder palette in active mode restarts `wallpaper-sync`
/// and reads again (90 s timeout). Without fixes (shadow mode) it warns straight away with the
/// value of the first read. A second read that fails is an error of the check itself.
pub async fn check(
    outcome: &mut Outcome,
    scheme: &Path,
    user_bus: Option<&Connection>,
    fixes: bool,
) -> Result<(), String> {
    let first = match palette_of(scheme) {
        Ok(palette) => palette,
        Err(_) => {
            outcome.problems.push(unreadable_problem());
            return Ok(());
        }
    };
    if !is_plain(first.primary.as_deref()) {
        outcome.ok(ok_line(first.primary.as_deref()));
        return Ok(());
    }
    if !fixes {
        outcome
            .problems
            .push(plain_problem(first.primary.as_deref().unwrap_or_default()));
        return Ok(());
    }
    let Some(bus) = user_bus else {
        outcome
            .problems
            .push(plain_problem(first.primary.as_deref().unwrap_or_default()));
        return Ok(());
    };
    systemd::restart(bus, WALLPAPER_SYNC).await;
    let second = palette_of(scheme)?;
    if is_plain(second.primary.as_deref()) {
        outcome
            .problems
            .push(plain_problem(second.primary.as_deref().unwrap_or_default()));
    } else {
        outcome.fixed(REPAIRED);
    }
    Ok(())
}
