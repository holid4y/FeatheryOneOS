//! The tablet palette, read from Caelestia's `scheme.json` (colours without `#`, under `colours`).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::state::Palette;

/// Where Caelestia writes the scheme: `$XDG_STATE_HOME/caelestia/scheme.json`, or
/// `~/.local/state/caelestia/scheme.json`, the same place the rest of the core reads.
pub fn scheme_path(state_home: Option<PathBuf>, home: &Path) -> PathBuf {
    state_home
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/state"))
        .join("caelestia/scheme.json")
}

/// The scheme as the app paints it. Any colour that is missing or not `rrggbb` rejects the
/// whole palette: half a palette would mix these colours with the app's own.
pub fn parse(text: &str) -> Result<Palette, String> {
    let json: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let mode = json
        .get("mode")
        .and_then(Value::as_str)
        .filter(|m| matches!(*m, "dark" | "light"))
        .ok_or("missing 'mode' (dark or light)")?;
    let colours = json.get("colours").ok_or("missing 'colours'")?;
    let colour = |name: &str| -> Result<String, String> {
        let value = colours
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("missing colour '{name}'"))?;
        if value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(format!("#{}", value.to_ascii_lowercase()))
        } else {
            Err(format!("colour '{name}' is not rrggbb: {value}"))
        }
    };
    Ok(Palette {
        mode: mode.to_owned(),
        primary: colour("primary")?,
        on_primary: colour("onPrimary")?,
        primary_container: colour("primaryContainer")?,
        on_primary_container: colour("onPrimaryContainer")?,
        surface: colour("surface")?,
        surface_container: colour("surfaceContainer")?,
        surface_container_high: colour("surfaceContainerHigh")?,
        on_surface: colour("onSurface")?,
        on_surface_variant: colour("onSurfaceVariant")?,
        outline: colour("outline")?,
        error: colour("error")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEME: &str = r#"{"name": "dynamic", "mode": "dark", "colours": {
        "primary": "bdc5eb", "onPrimary": "272f4d", "primaryContainer": "949cc0",
        "onPrimaryContainer": "2b3352", "surface": "131315", "surfaceContainer": "1f1f22",
        "surfaceContainerHigh": "2a2a2c", "onSurface": "e4e2e5", "onSurfaceVariant": "c6c6ce",
        "outline": "909098", "error": "ffb4ab", "other": "000000"}}"#;

    #[test]
    fn reads_the_eleven_colours_with_a_hash_and_the_mode() {
        let palette = parse(SCHEME).unwrap();
        assert_eq!(palette.mode, "dark");
        assert_eq!(palette.primary, "#bdc5eb");
        assert_eq!(palette.on_primary_container, "#2b3352");
        assert_eq!(palette.surface_container_high, "#2a2a2c");
        assert_eq!(palette.error, "#ffb4ab");
        let json = serde_json::to_value(&palette).unwrap();
        assert_eq!(json["onSurfaceVariant"], "#c6c6ce");
        assert_eq!(json["primaryContainer"], "#949cc0");
    }

    #[test]
    fn upper_case_hex_is_normalised() {
        let palette = parse(&SCHEME.replace("bdc5eb", "BDC5EB")).unwrap();
        assert_eq!(palette.primary, "#bdc5eb");
    }

    #[test]
    fn any_missing_or_malformed_colour_refuses_the_whole_palette() {
        assert!(parse(&SCHEME.replace("\"outline\": \"909098\",", ""))
            .unwrap_err()
            .contains("outline"));
        assert!(parse(&SCHEME.replace("bdc5eb", "#bdc5eb"))
            .unwrap_err()
            .contains("primary"));
        assert!(parse(&SCHEME.replace("bdc5eb", "xyz"))
            .unwrap_err()
            .contains("primary"));
        assert!(parse(&SCHEME.replace("\"mode\": \"dark\",", "")).is_err());
        assert!(parse(&SCHEME.replace("dark", "blue")).is_err());
        assert!(parse("{}").is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn scheme_path_follows_xdg_state_home_then_the_home() {
        let home = Path::new("/home/x");
        assert_eq!(
            scheme_path(Some("/run/state".into()), home),
            Path::new("/run/state/caelestia/scheme.json")
        );
        assert_eq!(
            scheme_path(None, home),
            Path::new("/home/x/.local/state/caelestia/scheme.json")
        );
        assert_eq!(
            scheme_path(Some("relative".into()), home),
            Path::new("/home/x/.local/state/caelestia/scheme.json")
        );
    }
}
