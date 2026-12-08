//! `os-switch-sync` inside the single binary: the Linux state is carried over to Windows on
//! the OS switch. The contract with the Windows side is file-based: `state.json` and the
//! frame on the HDD, and Equicord's settings converted to Windows paths on C: with a
//! `.bak-linux` backup made on the first overwrite. The Waywallen database is read through
//! the system `sqlite3`, with no new dependency; `featheryone-link windows-export` is still
//! called by name with a 30 s deadline. A missing HDD is the only path that exits 1;
//! everything else swallows the error and exits 0, like the original script: the OS switch
//! must not stop because of this.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command as AsyncCommand;

use crate::json::Json;

/// Deadline for `featheryone-link windows-export`, the original script's.
pub const EXPORT_DEADLINE: Duration = Duration::from_secs(30);

/// The paths and external programs of the sync, as chosen by whoever runs it.
#[derive(Debug, Clone)]
pub struct SyncEnv {
    /// The user's HOME.
    pub home: PathBuf,
    /// The root of the HDD shared with Windows (`D:` there).
    pub hdd: PathBuf,
    /// Where Windows' C: is mounted.
    pub windows: PathBuf,
    /// The Windows account that receives the state (`Administrator` by convention).
    pub windows_user: String,
    /// The system `sqlite3`, used to read the Waywallen database.
    pub sqlite3: PathBuf,
    /// The `featheryone-link` executable (`$HOME/.local/bin`).
    pub featheryone_link: PathBuf,
    /// The deadline for `windows-export`.
    pub export_deadline: Duration,
}

impl SyncEnv {
    /// The state folder on the HDD, the one the Windows side reads at login.
    fn state_dir(&self) -> PathBuf {
        self.hdd.join("OsSwitch")
    }

    /// The Windows user's folder, the target of the state.
    fn win_user(&self) -> PathBuf {
        self.windows.join("Users").join(&self.windows_user)
    }

    /// The Windows Equicord folder, where the Linux files are overwritten.
    fn win_equicord(&self) -> PathBuf {
        self.win_user().join("AppData/Roaming/Equicord")
    }

    /// The Linux Equicord folder, the source (changes made on Windows are overwritten at the next switch).
    fn lin_equicord(&self) -> PathBuf {
        self.home.join(".config/Equicord")
    }

    /// The Equicord path as Windows sees it, the one that goes inside the settings.
    fn win_equicord_str(&self) -> String {
        format!(r"C:\Users\{}\AppData\Roaming\Equicord", self.windows_user)
    }
}

/// The sync: exports the paired devices, carries over the wallpaper and Equicord. The exit
/// code is the original script's: 1 only when the HDD is not mounted.
pub async fn run(env: &SyncEnv, err: &mut dyn Write) -> u8 {
    export_devices(env, err).await;
    if !env.hdd.is_dir() {
        log(err, "HDD not mounted; nothing to do");
        return 1;
    }
    if let Err(e) = wallpaper(env, err).await {
        log(err, &format!("wallpaper failed: {e}"));
    }
    if env.win_user().is_dir() {
        if let Err(e) = equicord(env, err) {
            log(err, &format!("Equicord failed: {e}"));
        }
    } else {
        log(
            err,
            &format!("Windows partition not mounted at {}", env.windows.display()),
        );
    }
    0
}

/// A progress line of the sync, with the usual prefix, on stderr.
fn log(err: &mut dyn Write, message: &str) {
    let _ = writeln!(err, "os-switch-sync: {message}");
}

/// `featheryone-link windows-export`: the paired devices become valid on Windows. Without the
/// program, silence; its output is logged, and an expired deadline does not bring the sync down.
async fn export_devices(env: &SyncEnv, err: &mut dyn Write) {
    if !env.featheryone_link.exists() {
        return;
    }
    let spawned = AsyncCommand::new(&env.featheryone_link)
        .arg("windows-export")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let output = match spawned {
        Err(e) => {
            log(
                err,
                &format!(
                    "FeatheryOne failed: running {}: {e}",
                    env.featheryone_link.display()
                ),
            );
            return;
        }
        Ok(child) => {
            match tokio::time::timeout(env.export_deadline, child.wait_with_output()).await {
                Err(_) => {
                    log(
                        err,
                        &format!(
                            "FeatheryOne failed: windows-export did not finish within {} s",
                            env.export_deadline.as_secs()
                        ),
                    );
                    return;
                }
                Ok(Err(e)) => {
                    log(err, &format!("FeatheryOne failed: {e}"));
                    return;
                }
                Ok(Ok(output)) => output,
            }
        }
    };
    // Stdout takes precedence over stderr; only the exit code when both are silent.
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = if stdout.is_empty() { stderr } else { stdout };
    let text = text.trim();
    if text.is_empty() {
        log(
            err,
            &format!(
                "featheryone-link windows-export exited with {}",
                output.status.code().unwrap_or(-1)
            ),
        );
    } else {
        log(err, text);
    }
}

/// The wallpaper: the Waywallen id, the scene name and the palette's primary colour in
/// `state.json`, and the square frame as `wallpaper.png`. Without `last_wallpaper` or without
/// the row in the database it only logs; the scene opens in Windows' Wallpaper Engine through
/// `workshop_dir`.
async fn wallpaper(env: &SyncEnv, err: &mut dyn Write) -> Result<(), String> {
    let config = fs::read_to_string(env.home.join(".config/waywallen/config.toml"))
        .map_err(|e| e.to_string())?;
    let table = toml::from_str::<toml::Value>(&config).map_err(|e| e.to_string())?;
    let Some((id, query, literal)) = last_wallpaper(&table)? else {
        log(err, "no last_wallpaper in Waywallen");
        return Ok(());
    };
    let Some((path, name, kind)) = sqlite_row(env, query).await? else {
        log(
            err,
            &format!("wallpaper {literal} is not in the Waywallen database"),
        );
        return Ok(());
    };
    let state_dir = env.state_dir();
    fs::create_dir_all(&state_dir).map_err(|e| e.to_string())?;
    let frame = env.home.join(".cache/caelestia/waywallen-frame.png");
    if frame.exists() {
        fs::copy(&frame, state_dir.join("wallpaper.png")).map_err(|e| e.to_string())?;
    }
    // The palette may not be there yet: the colour is then null.
    let primary = fs::read_to_string(env.home.join(".local/state/caelestia/scheme.json"))
        .ok()
        .and_then(|text| Json::parse(&text).ok())
        .and_then(|scheme| {
            scheme
                .get("colours")
                .and_then(|c| c.get("primary"))
                .cloned()
        })
        .unwrap_or(Json::Null);
    let folder = folder_of(&path);
    // Relative to the HDD root (D:\ on Windows) and with Windows backslashes; outside
    // steamapps there is no Wallpaper Engine scene to open.
    let workshop_dir = if folder.starts_with("steamapps") {
        Json::str(format!("SteamLibrary/{folder}").replace('/', "\\"))
    } else {
        Json::Null
    };
    let state = Json::obj([
        ("waywallen_id", id),
        ("name", Json::str(name.clone())),
        ("type", Json::str(kind)),
        ("workshop_dir", workshop_dir),
        ("primary", primary),
    ]);
    // Atomic write: a temporary file alongside plus a rename, with no trailing newline.
    let tmp = state_dir.join("state.json.tmp");
    fs::write(&tmp, state.dump(Some(2), false)).map_err(|e| e.to_string())?;
    fs::rename(&tmp, state_dir.join("state.json")).map_err(|e| e.to_string())?;
    log(err, &format!("wallpaper: {name}"));
    Ok(())
}

/// The `last_wallpaper` from the Waywallen config: the value as it goes in the state, the
/// integer for the query and the literal as the log prints it. Zero or empty means "none",
/// like Python truthiness; any other type is not a valid id.
fn last_wallpaper(table: &toml::Value) -> Result<Option<(Json, i64, String)>, String> {
    let Some(value) = table.get("global").and_then(|g| g.get("last_wallpaper")) else {
        return Ok(None);
    };
    match value {
        toml::Value::Integer(n) => {
            if *n == 0 {
                return Ok(None);
            }
            Ok(Some((Json::num(*n), *n, n.to_string())))
        }
        toml::Value::String(s) => {
            if s.is_empty() {
                return Ok(None);
            }
            let query = s
                .parse::<i64>()
                .map_err(|_| format!("int({s}) is not a number"))?;
            Ok(Some((Json::str(s.clone()), query, s.clone())))
        }
        other => Err(format!(
            "last_wallpaper is neither an integer nor text: {other}"
        )),
    }
}

/// The scene's row in the Waywallen database, read through the system `sqlite3` in read-only
/// mode. No row means `None`; the output is `|`-separated columns, and the path (which may
/// contain the separator) is whatever is left after the last two.
async fn sqlite_row(env: &SyncEnv, id: i64) -> Result<Option<(String, String, String)>, String> {
    let sql = format!("select path, display_name, type from item where id = {id}");
    let output = AsyncCommand::new(&env.sqlite3)
        .arg("-readonly")
        .arg(env.home.join(".local/share/waywallen/waywallen-v2.db"))
        .arg(&sql)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("running {}: {e}", env.sqlite3.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("{} exited with {}", env.sqlite3.display(), output.status)
        } else {
            format!(
                "{} exited with {}: {}",
                env.sqlite3.display(),
                output.status,
                stderr
            )
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some(line) = text.lines().next().filter(|line| !line.is_empty()) else {
        return Ok(None);
    };
    let mut columns = line.rsplitn(3, '|');
    let kind = columns.next().unwrap_or_default().to_owned();
    let name = columns
        .next()
        .ok_or("database row without the name")?
        .to_owned();
    let path = columns
        .next()
        .ok_or("database row without the path")?
        .to_owned();
    Ok(Some((path, name, kind)))
}

/// The scene folder: the parent directory when the path points at `scene.pkg` or
/// `project.json`, the path itself for other types.
fn folder_of(path: &str) -> String {
    if !path.ends_with("scene.pkg") && !path.ends_with("project.json") {
        return path.to_owned();
    }
    Path::new(path).parent().map_or(".".to_owned(), |parent| {
        let folder = parent.to_string_lossy().into_owned();
        if folder.is_empty() {
            ".".to_owned()
        } else {
            folder
        }
    })
}

/// The Windows Equicord: the settings with Linux paths swapped for Windows ones, the
/// quickCss and the themes. Linux is the source; each file gets a `.bak-linux` on the first
/// overwrite.
fn equicord(env: &SyncEnv, err: &mut dyn Write) -> Result<(), String> {
    let win = env.win_equicord();
    if !win.join("settings").is_dir() {
        log(
            err,
            "Windows Equicord not found (has Discord been opened there yet?)",
        );
        return Ok(());
    }
    let lin = env.lin_equicord();
    let settings_text =
        fs::read_to_string(lin.join("settings/settings.json")).map_err(|e| e.to_string())?;
    let settings = Json::parse(&settings_text).map_err(|e| e.to_string())?;
    let winified = winify(settings, &lin.to_string_lossy(), &env.win_equicord_str());
    // The Windows settings are written with an indent of 4 and accents as \u escapes.
    let tmp = lin.join(".settings-windows.json.tmp");
    fs::write(&tmp, winified.dump(Some(4), true)).map_err(|e| e.to_string())?;
    copy_with_backup(&tmp, &win.join("settings/settings.json"))?;
    fs::remove_file(&tmp).map_err(|e| e.to_string())?;
    copy_with_backup(
        &lin.join("settings/quickCss.css"),
        &win.join("settings/quickCss.css"),
    )?;
    let themes = lin.join("themes");
    let mut names: Vec<String> = match fs::read_dir(&themes) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().into_string())
            .filter_map(Result::ok)
            .filter(|name| name.ends_with(".css"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    names.sort();
    for name in &names {
        copy_with_backup(&themes.join(name), &win.join("themes").join(name))?;
    }
    log(err, "Equicord: settings, quickCss and themes copied");
    Ok(())
}

/// Swaps the Linux Equicord paths for the Windows ones inside the settings: only strings
/// that start with the Linux path are touched.
fn winify(value: Json, lin: &str, win: &str) -> Json {
    match value {
        Json::Str(text) if text.starts_with(lin) => {
            Json::Str(format!("{}{}", win, text[lin.len()..].replace('/', "\\")))
        }
        Json::Str(text) => Json::Str(text),
        Json::Arr(items) => Json::Arr(
            items
                .into_iter()
                .map(|item| winify(item, lin, win))
                .collect(),
        ),
        Json::Obj(pairs) => Json::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key, winify(value, lin, win)))
                .collect(),
        ),
        other => other,
    }
}

/// The copy: the destination folder is created if missing, whatever was there gets a
/// `.bak-linux` on the first overwrite, and the new file arrives through a `.tmp-linux`
/// temporary plus a rename.
fn copy_with_backup(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let name = dst.file_name().map_or_else(
        || dst.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let bak = dst.with_file_name(format!("{name}.bak-linux"));
    if dst.exists() && !bak.exists() {
        fs::copy(dst, &bak).map_err(|e| e.to_string())?;
    }
    let tmp = dst.with_file_name(format!("{name}.tmp-linux"));
    fs::copy(src, &tmp).map_err(|e| e.to_string())?;
    fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    Ok(())
}
