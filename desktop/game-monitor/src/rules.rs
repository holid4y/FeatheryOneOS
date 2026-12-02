use serde_json::Value;

const EXCLUDED_CLASSES: &[&str] = &[
    "steam",
    "steamwebhelper",
    "steam.exe",
    "lutris",
    "heroic",
    "org.prismlauncher.prismlauncher",
];

const NON_GAMES: &[&str] = &["0", "211", "1840", "365670", "431960", "629520", "1905180"];

const GAME_CLASSES: &[&str] = &["gamescope", "org.vinegarhq.sober", "horizon"];

fn steam_app_class(class: &str) -> bool {
    class
        .strip_prefix("steam_app_")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

fn env_var<'a>(environ: &'a [u8], name: &str) -> Option<&'a [u8]> {
    environ.split(|&b| b == 0).find_map(|entry| {
        let eq = entry.iter().position(|&b| b == b'=')?;
        (&entry[..eq] == name.as_bytes()).then(|| &entry[eq + 1..])
    })
}

pub fn game_by_environ(environ: &[u8]) -> bool {
    let app = env_var(environ, "SteamGameId")
        .or_else(|| env_var(environ, "SteamAppId"))
        .unwrap_or(b"0");
    let app = String::from_utf8_lossy(app);
    !NON_GAMES.contains(&app.as_ref())
        || env_var(environ, "HYPR_GAME") == Some(b"1")
        || env_var(environ, "LUTRIS_GAME_UUID").is_some_and(|v| !v.is_empty())
}

pub fn is_game(client: &Value, environ: impl FnOnce(i64) -> Option<Vec<u8>>) -> bool {
    let class = client["class"].as_str().unwrap_or("").to_lowercase();
    if class == "steam_app_440" && client["title"].as_str() == Some("Loader Authentication") {
        return false;
    }
    if client["mapped"].as_bool() != Some(true) || EXCLUDED_CLASSES.contains(&class.as_str()) {
        return false;
    }
    if client["contentType"].as_str() == Some("game")
        || steam_app_class(&class)
        || GAME_CLASSES.contains(&class.as_str())
    {
        return true;
    }
    match client["pid"].as_i64() {
        Some(pid) if pid > 0 => environ(pid).is_some_and(|env| game_by_environ(&env)),
        _ => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Open(String),
    Title(String),
    Close(String),
    MonitorAdded,
    Other,
}

pub fn parse_event(line: &str) -> Event {
    let (name, data) = line.split_once(">>").unwrap_or((line, ""));
    let first = || format!("0x{}", data.split(',').next().unwrap_or(""));
    match name {
        "openwindow" => Event::Open(first()),
        "windowtitle" | "windowtitlev2" => Event::Title(first()),
        "closewindow" => Event::Close(format!("0x{data}")),
        n if n.starts_with("monitoradded") => Event::MonitorAdded,
        _ => Event::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env(pairs: &[&str]) -> Vec<u8> {
        pairs.join("\0").into_bytes()
    }

    fn never(_: i64) -> Option<Vec<u8>> {
        panic!("the environment should not have been read")
    }

    #[test]
    fn steam_class_is_a_game_without_reading_the_environment() {
        let c = json!({"class": "steam_app_1172470", "mapped": true, "pid": 10});
        assert!(is_game(&c, never));
    }

    #[test]
    fn tf2_loader_window_is_not_a_game() {
        let c = json!({"class": "steam_app_440", "title": "Loader Authentication", "mapped": true});
        assert!(!is_game(&c, never));
    }

    #[test]
    fn launchers_and_unmapped_windows_are_skipped() {
        assert!(!is_game(
            &json!({"class": "Steam", "mapped": true, "pid": 3}),
            never
        ));
        assert!(!is_game(
            &json!({"class": "steam_app_10", "mapped": false}),
            never
        ));
    }

    #[test]
    fn content_type_and_known_classes_count() {
        assert!(is_game(
            &json!({"class": "x", "contentType": "game", "mapped": true}),
            never
        ));
        assert!(is_game(
            &json!({"class": "org.vinegarhq.Sober", "mapped": true}),
            never
        ));
        assert!(!is_game(
            &json!({"class": "steam_app_", "mapped": true}),
            |_| None
        ));
    }

    #[test]
    fn environment_decides_for_other_windows() {
        let c = json!({"class": "hl2_linux", "mapped": true, "pid": 42});
        assert!(is_game(&c, |pid| {
            assert_eq!(pid, 42);
            Some(env(&["HOME=/h", "SteamGameId=440"]))
        }));
        assert!(!is_game(&c, |_| Some(env(&["SteamAppId=1905180"]))));
        assert!(!is_game(&c, |_| Some(env(&["PATH=/usr/bin"]))));
        assert!(is_game(&c, |_| Some(env(&["HYPR_GAME=1"]))));
        assert!(is_game(&c, |_| Some(env(&["LUTRIS_GAME_UUID=abc"]))));
        assert!(
            !is_game(&c, |_| None),
            "an unreadable environment is not a game"
        );
    }

    #[test]
    fn steam_game_id_wins_over_app_id() {
        assert!(game_by_environ(&env(&["SteamAppId=0", "SteamGameId=730"])));
    }

    #[test]
    fn events_are_parsed_with_the_address_prefix() {
        assert_eq!(
            parse_event("openwindow>>55d1a2b3,1,kitty,~"),
            Event::Open("0x55d1a2b3".into())
        );
        assert_eq!(
            parse_event("windowtitlev2>>55d1,new, title"),
            Event::Title("0x55d1".into())
        );
        assert_eq!(
            parse_event("windowtitle>>55d1"),
            Event::Title("0x55d1".into())
        );
        assert_eq!(
            parse_event("closewindow>>55d1"),
            Event::Close("0x55d1".into())
        );
        assert_eq!(
            parse_event("monitoraddedv2>>1,DP-2,desc"),
            Event::MonitorAdded
        );
        assert_eq!(parse_event("activewindow>>kitty,~"), Event::Other);
        assert_eq!(parse_event("lixo"), Event::Other);
    }
}
