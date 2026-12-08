//! The soundboard slots, as `pwsp-cli get hotkeys` lists them.

use std::path::Path;

use serde_json::Value;

use crate::state::Slot;

/// The `pwsp-cli` output: `true : {"slots":[...]}`, i.e. the success flag, ` : ` and the message.
/// Only slots that play a file are kept, with the file name without extension as the label; a
/// name starting with `-` is left out because `pwsp-cli` would read it as an option.
pub fn parse_hotkeys(output: &str) -> Result<Vec<Slot>, String> {
    let (success, message) = output
        .trim()
        .split_once(" : ")
        .ok_or("pwsp-cli output without the \" : \" separator")?;
    if success != "true" {
        return Err(format!("pwsp-cli refused: {message}"));
    }
    let json: Value =
        serde_json::from_str(message).map_err(|e| format!("the slot list is not JSON: {e}"))?;
    let slots = json["slots"].as_array().ok_or("the list has no 'slots'")?;
    Ok(slots
        .iter()
        .filter_map(|slot| {
            let name = slot["slot"]
                .as_str()
                .filter(|n| !n.is_empty() && !n.starts_with('-'))?;
            if slot["action"]["name"].as_str() != Some("play") {
                return None;
            }
            let file = slot["action"]["args"]["file_path"].as_str()?;
            let label = Path::new(file).file_stem()?.to_str()?;
            Some(Slot {
                slot: name.to_owned(),
                label: label.to_owned(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real `pwsp-cli get hotkeys` output, with the paths replaced.
    const REAL: &str = r#"true : {"slots":[{"slot":"Numpad /","action":{"name":"play","args":{"concurrent":"false","file_path":"/home/user/Music/PWSP/Quiet Please.flac"}},"key_chord":null},{"slot":"Numpad 7","action":{"name":"play","args":{"file_path":"/home/user/Music/PWSP/Sad Trombone.flac","concurrent":"false"}},"key_chord":null}]}"#;

    #[test]
    fn labels_are_file_names_without_extension() {
        let slots = parse_hotkeys(REAL).unwrap();
        assert_eq!(
            slots,
            vec![
                Slot {
                    slot: "Numpad /".into(),
                    label: "Quiet Please".into()
                },
                Slot {
                    slot: "Numpad 7".into(),
                    label: "Sad Trombone".into()
                },
            ]
        );
    }

    #[test]
    fn slots_without_a_playable_file_or_with_option_like_names_are_left_out() {
        let text = r#"true : {"slots":[
            {"slot":"A","action":null,"key_chord":null},
            {"slot":"B","action":{"name":"stop","args":{}},"key_chord":null},
            {"slot":"C","action":{"name":"play","args":{}},"key_chord":null},
            {"slot":"-d","action":{"name":"play","args":{"file_path":"/x/y.wav"}},"key_chord":null},
            {"slot":"","action":{"name":"play","args":{"file_path":"/x/y.wav"}},"key_chord":null},
            {"slot":"D","action":{"name":"play","args":{"file_path":"/x/noext"}},"key_chord":null}]}"#;
        let slots = parse_hotkeys(text).unwrap();
        assert_eq!(
            slots,
            vec![Slot {
                slot: "D".into(),
                label: "noext".into()
            }]
        );
    }

    #[test]
    fn failures_and_garbage_are_errors() {
        assert!(parse_hotkeys("false : daemon down")
            .unwrap_err()
            .contains("daemon down"));
        assert!(parse_hotkeys("no separator").is_err());
        assert!(parse_hotkeys("true : not json").is_err());
        assert!(parse_hotkeys("true : {}").is_err());
        assert!(parse_hotkeys("").is_err());
    }

    #[test]
    fn an_empty_list_is_fine() {
        assert_eq!(parse_hotkeys("true : {\"slots\":[]}").unwrap(), vec![]);
    }
}
