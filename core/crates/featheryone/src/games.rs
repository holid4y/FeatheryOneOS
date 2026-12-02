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
