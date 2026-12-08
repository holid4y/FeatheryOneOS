//! GPU Screen Recorder replay, keeping the contract of the original scripts: `replay_args`
//! builds the arguments that `gsr-replay` hands to the recorder from `replay.conf`, `run`
//! replaces the process with the recorder (the script's `exec`) and `saved` moves the saved
//! clip into the game's folder and shows an on-screen notice in the theme's accent colour.

use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The accent colour when current.conf does not provide one.
const DEFAULT_COLOR: &str = "9dcfda";

/// The name of the hook the recorder runs after saving (`-sc`).
pub const SAVED_HOOK: &str = "gsr-replay-saved";

/// The recorder resolves the hook path with `realpath` before running it, so the
/// `gsr-replay-saved` link arrives as `featheryd` in argv[0]. This variable, set in the
/// recorder's environment and inherited by the hook, tells the single binary what it is.
pub const HOOK_ENV: &str = "FEATHERYONE_HOOK";

/// The replay configuration, with the fields the script reads from replay.conf, values kept as
/// text (the recorder receives what is written).
#[derive(Debug)]
pub struct ReplayConf {
    pub monitor: String,
    pub seconds_buffer: String,
    pub fps: String,
    pub codec: String,
    pub bitrate_kbps: String,
    pub output_dir: PathBuf,
    pub discord_apps: Vec<String>,
    pub spotify_apps: Vec<String>,
    pub other_apps: Vec<String>,
    pub excluded_apps: Vec<String>,
}

impl ReplayConf {
    pub fn load(path: &Path, home: &Path) -> Result<Self, ReplayError> {
        let text = fs::read_to_string(path).map_err(|cause| ReplayError::Io {
            path: path.to_path_buf(),
            cause,
        })?;
        Self::parse(&text, home)
    }

    /// The syntax bash's `source` accepts in the current conf: comments (a whole line or a
    /// trailing one after the value), `KEY=value`, `KEY=(item item)` lists that can span
    /// several lines, single or double quotes, `$HOME` expanded in any value that is not in
    /// single quotes, and unknown keys ignored.
    pub fn parse(text: &str, home: &Path) -> Result<Self, ReplayError> {
        let mut monitor = None;
        let mut seconds_buffer = None;
        let mut fps = None;
        let mut codec = None;
        let mut bitrate_kbps = None;
        let mut output_dir = None;
        let mut discord_apps = None;
        let mut spotify_apps = None;
        let mut other_apps = None;
        // The script declares the empty list before the source: absent from the conf, it stays empty.
        let mut excluded_apps = Vec::new();

        let mut lines = text.split('\n').enumerate();
        while let Some((index, line)) = lines.next() {
            let number = index + 1;
            let trimmed = line.trim_start_matches([' ', '\t']);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, rest)) = trimmed.split_once('=') else {
                return Err(ReplayError::Syntax {
                    line: number,
                    message: "not a KEY=value assignment",
                });
            };
            if !valid_key(key) {
                return Err(ReplayError::Syntax {
                    line: number,
                    message: "invalid key name",
                });
            }
            if rest.starts_with('(') {
                let values = parse_list(rest, &mut lines, number, home)?;
                match key {
                    "DISCORD_APPS" => discord_apps = Some(values),
                    "SPOTIFY_APPS" => spotify_apps = Some(values),
                    "OTHER_APPS" => other_apps = Some(values),
                    "EXCLUDED_APPS" => excluded_apps = values,
                    _ => {}
                }
                continue;
            }
            let (value, trailing) = parse_value(rest, home, number)?;
            check_trailing(trailing, number)?;
            match key {
                "MONITOR" => monitor = Some(value),
                "SECONDS_BUFFER" => seconds_buffer = Some(value),
                "FPS" => fps = Some(value),
                "CODEC" => codec = Some(value),
                "BITRATE_KBPS" => bitrate_kbps = Some(value),
                "OUTPUT_DIR" => output_dir = Some(PathBuf::from(value)),
                // A string in place of a list counts as a single item in "${key[@]}", like in bash.
                "DISCORD_APPS" => discord_apps = Some(vec![value]),
                "SPOTIFY_APPS" => spotify_apps = Some(vec![value]),
                "OTHER_APPS" => other_apps = Some(vec![value]),
                "EXCLUDED_APPS" => excluded_apps = vec![value],
                _ => {}
            }
        }
        // The order is that of the script's first references: set -u complains about
        // OUTPUT_DIR before MONITOR.
        Ok(ReplayConf {
            output_dir: output_dir.ok_or(ReplayError::Missing("OUTPUT_DIR"))?,
            monitor: monitor.ok_or(ReplayError::Missing("MONITOR"))?,
            discord_apps: discord_apps.ok_or(ReplayError::Missing("DISCORD_APPS"))?,
            spotify_apps: spotify_apps.ok_or(ReplayError::Missing("SPOTIFY_APPS"))?,
            other_apps: other_apps.ok_or(ReplayError::Missing("OTHER_APPS"))?,
            codec: codec.ok_or(ReplayError::Missing("CODEC"))?,
            fps: fps.ok_or(ReplayError::Missing("FPS"))?,
            bitrate_kbps: bitrate_kbps.ok_or(ReplayError::Missing("BITRATE_KBPS"))?,
            seconds_buffer: seconds_buffer.ok_or(ReplayError::Missing("SECONDS_BUFFER"))?,
            excluded_apps,
        })
    }
}

/// The outside paths: the home directory, the program that resolves a monitor role into a
/// connector (`hypr-monitor`) and the on-screen notice (`gsr-notify`).
pub struct ReplayEnv {
    pub home: PathBuf,
    pub monitor_lookup: PathBuf,
    pub gsr_notify: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error("{path}: {cause}")]
    Io { path: PathBuf, cause: io::Error },
    #[error("{0} missing from replay.conf")]
    Missing(&'static str),
    #[error("replay.conf:{line}: {message}")]
    Syntax { line: usize, message: &'static str },
    #[error("{program}: {cause}")]
    Program { program: String, cause: io::Error },
}

/// The exact arguments `gsr-replay` hands to `gpu-screen-recorder`: window, container,
/// encoding, audio tracks in the script's order (the game track is everything that is not in
/// the lists, hence the inverted prefix), the saved-clip hook and the output folder.
pub fn replay_args(conf: &ReplayConf, env: &ReplayEnv) -> Result<Vec<String>, ReplayError> {
    let monitor = match conf.monitor.as_str() {
        "main" | "top" => resolve_monitor(&env.monitor_lookup, &conf.monitor)?,
        connector => connector.to_string(),
    };
    let game_track = join_apps(
        "app-inverse",
        conf.discord_apps
            .iter()
            .chain(&conf.spotify_apps)
            .chain(&conf.other_apps)
            .chain(&conf.excluded_apps),
    );
    Ok(vec![
        "-w".into(),
        monitor,
        "-c".into(),
        "mp4".into(),
        "-k".into(),
        conf.codec.clone(),
        "-f".into(),
        conf.fps.clone(),
        "-fm".into(),
        "cfr".into(),
        "-bm".into(),
        "cbr".into(),
        "-q".into(),
        conf.bitrate_kbps.clone(),
        "-r".into(),
        conf.seconds_buffer.clone(),
        "-replay-storage".into(),
        "ram".into(),
        "-restart-replay-on-save".into(),
        "no".into(),
        "-a".into(),
        game_track,
        "-a".into(),
        "default_input".into(),
        "-a".into(),
        join_apps("app", &conf.discord_apps),
        "-a".into(),
        join_apps("app", &conf.spotify_apps),
        "-a".into(),
        join_apps("app", &conf.other_apps),
        "-ac".into(),
        "opus".into(),
        "-sc".into(),
        env.home
            .join(".local/bin")
            .join(SAVED_HOOK)
            .display()
            .to_string(),
        "-o".into(),
        conf.output_dir.display().to_string(),
    ])
}

/// Creates the output folder and replaces this process with the recorder using the usual
/// arguments, like the script's `exec`: it only returns on failure.
pub fn run(conf: &ReplayConf, env: &ReplayEnv) -> Result<(), ReplayError> {
    fs::create_dir_all(&conf.output_dir).map_err(|cause| ReplayError::Io {
        path: conf.output_dir.clone(),
        cause,
    })?;
    let args = replay_args(conf, env)?;
    // Bash's exec searches PATH and passes the absolute path as argv[0].
    let program = featheryone::launch_env::find_in_path(Path::new("gpu-screen-recorder"))
        .ok_or_else(|| ReplayError::Program {
            program: "gpu-screen-recorder".to_string(),
            cause: io::Error::other("not found in PATH"),
        })?;
    let cause = Command::new(&program)
        .arg0(&program)
        .args(&args)
        .env(HOOK_ENV, SAVED_HOOK)
        .exec();
    Err(ReplayError::Program {
        program: program.display().to_string(),
        cause,
    })
}

/// What `gsr-replay-saved` does after the recorder has saved a clip: only a replay saved to
/// disk is touched, moving into the folder named after the game with the same file name, and
/// the notice appears on screen in the accent colour. A regular recording or a missing file
/// touches nothing; without current.conf the notice uses the default colour.
pub fn saved(
    clip: &Path,
    kind: &str,
    window: &str,
    scheme_conf: &Path,
    env: &ReplayEnv,
) -> Result<(), ReplayError> {
    if kind != "replay" || !clip.is_file() {
        return Ok(());
    }
    let name = game_name(window);
    // The destination is the clip's folder plus the game name, like the script's dirname.
    let folder = match clip.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&name),
        _ => Path::new(".").join(&name),
    };
    fs::create_dir_all(&folder).map_err(|cause| ReplayError::Io {
        path: folder.clone(),
        cause,
    })?;
    let Some(file_name) = clip.file_name() else {
        return Err(ReplayError::Io {
            path: clip.to_path_buf(),
            cause: io::Error::other("no file name"),
        });
    };
    let destination = folder.join(file_name);
    fs::rename(clip, &destination).map_err(|cause| ReplayError::Io {
        path: destination.clone(),
        cause,
    })?;

    // Without the theme, the default colour is used so the saved clip is still announced.
    let accent = primary_color(scheme_conf).unwrap_or_else(|_| DEFAULT_COLOR.to_string());
    // A failing monitor role breaks nothing here: the substitution becomes an empty string
    // among the arguments and the script carries on.
    let monitor = resolve_monitor(&env.monitor_lookup, "main").unwrap_or_default();
    // The notice runs in the background with its output discarded; a missing gsr-notify is
    // silent, since the script does not wait for the child and never sees the failure.
    let _ = notify_osd(&env.gsr_notify, &accent, &name, &monitor);
    Ok(())
}

/// The recorder's on-screen notice, with the text and colours the script passes.
fn notify_osd(gsr_notify: &Path, accent: &str, name: &str, monitor: &str) -> io::Result<()> {
    let text = format!("Clip saved \u{2014} {name}");
    let spawned = Command::new(gsr_notify)
        .arg("--text")
        .arg(&text)
        .arg("--timeout")
        .arg("2.5")
        .arg("--icon")
        .arg("replay")
        .arg("--bg-color")
        .arg(accent)
        .arg("--icon-color")
        .arg(accent)
        .arg("--monitor")
        .arg(monitor)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// The game's folder name: the focused window's title (or class), sanitised like the script's
/// Python. With no window, broken JSON or a non-text field, "Desktop".
pub fn game_name(window: &str) -> String {
    let raw = serde_json::from_str::<serde_json::Value>(window)
        .ok()
        .and_then(|value| match value.get("title").filter(|v| truthy(v)) {
            Some(serde_json::Value::String(title)) => Some(title.clone()),
            // A truthy non-text field makes the script's Python crash: no output.
            Some(_) => None,
            None => match value.get("class").filter(|v| truthy(v)) {
                Some(serde_json::Value::String(class)) => Some(class.clone()),
                Some(_) => None,
                None => Some(String::new()),
            },
        })
        .unwrap_or_default();
    let name = sanitize(&raw);
    if name.is_empty() {
        "Desktop".to_string()
    } else {
        name
    }
}

/// What Python considers truthy in a JSON field: empty and zero are not.
fn truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Object(o) => !o.is_empty(),
    }
}

/// The script's Python sanitisation: strips invisible characters (categories Cf and Cc, such
/// as the zero-width ones that garble the ARC Raiders title), collapses whitespace, removes
/// characters that cannot be in a folder name, cuts to 60 and trims the ends.
fn sanitize(raw: &str) -> String {
    let no_invisible: String = raw
        .trim_matches(is_python_space)
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect();
    let mut collapsed = String::with_capacity(no_invisible.len());
    let mut in_space = false;
    for c in no_invisible.chars() {
        if is_python_space(c) {
            in_space = true;
        } else {
            if in_space {
                collapsed.push(' ');
                in_space = false;
            }
            collapsed.push(c);
        }
    }
    collapsed
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .take(60)
        .collect::<String>()
        .trim_matches(is_python_space)
        .to_string()
}

/// The set that Python's `str.isspace()` considers whitespace.
fn is_python_space(c: char) -> bool {
    matches!(
        c,
        '\u{09}'..='\u{0d}'
            | '\u{1c}'..='\u{1f}'
            | ' '
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// The format characters, category Cf in Python's unicodedata.
fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{08e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// The theme's accent colour, read like the script's sed: the exact line "$primary = rrggbb";
/// a readable file with no match falls back to the default colour, and more than one matching
/// line becomes both joined by a newline, the way command substitution does it. A missing
/// file is an error: sed exits with 2 and the script's set -e dies there, with the clip
/// already moved.
pub fn primary_color(scheme_conf: &Path) -> Result<String, ReplayError> {
    let text = fs::read_to_string(scheme_conf).map_err(|cause| ReplayError::Io {
        path: scheme_conf.to_path_buf(),
        cause,
    })?;
    let hits: Vec<&str> = text
        .split('\n')
        .filter_map(|line| line.strip_prefix("$primary = "))
        .filter(|value| value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    if hits.is_empty() {
        Ok(DEFAULT_COLOR.to_string())
    } else {
        Ok(hits.join("\n"))
    }
}

/// The monitor role becomes a connector through the resolver program, the way the script calls
/// `hypr-monitor`; the output loses its trailing newlines, like command substitution. The
/// script dies when the program fails (set -e), so here it is an error.
fn resolve_monitor(program: &Path, role: &str) -> Result<String, ReplayError> {
    let output =
        Command::new(program)
            .arg(role)
            .output()
            .map_err(|cause| ReplayError::Program {
                program: program.display().to_string(),
                cause,
            })?;
    if !output.status.success() {
        return Err(ReplayError::Program {
            program: program.display().to_string(),
            cause: io::Error::other(format!(
                "could not resolve role {role} (exit code {})",
                output.status.code().unwrap_or(-1)
            )),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches('\n')
        .to_string())
}

/// The track the script's join_apps builds: "prefix:name" entries joined with "|"; an empty
/// list gives an empty string.
fn join_apps(prefix: &str, names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut out = String::new();
    for name in names {
        if !out.is_empty() {
            out.push('|');
        }
        out.push_str(prefix);
        out.push(':');
        out.push_str(name.as_ref());
    }
    out
}

/// A variable name bash accepts: a letter or "_" first, then letters, digits or "_".
fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A scalar value: in double quotes ($HOME is expanded), single quotes (literal), or bare up to
/// the first space. Also returns the rest of the line.
fn parse_value<'a>(
    rest: &'a str,
    home: &Path,
    number: usize,
) -> Result<(String, &'a str), ReplayError> {
    if let Some(body) = rest.strip_prefix('"') {
        let end = body.find('"').ok_or(ReplayError::Syntax {
            line: number,
            message: "unclosed quote",
        })?;
        return Ok((expand_home(&body[..end], home, number)?, &body[end + 1..]));
    }
    if let Some(body) = rest.strip_prefix('\'') {
        let end = body.find('\'').ok_or(ReplayError::Syntax {
            line: number,
            message: "unclosed quote",
        })?;
        return Ok((body[..end].to_string(), &body[end + 1..]));
    }
    let end = rest.find([' ', '\t']).unwrap_or(rest.len());
    Ok((expand_home(&rest[..end], home, number)?, &rest[end..]))
}

/// The `KEY=(...)` list: quoted or bare items, which may span several lines up to the
/// matching close parenthesis, like OTHER_APPS in the current conf.
fn parse_list(
    rest: &str,
    lines: &mut std::iter::Enumerate<std::str::Split<'_, char>>,
    number: usize,
    home: &Path,
) -> Result<Vec<String>, ReplayError> {
    // The caller has already checked the open parenthesis; what comes in here is the content.
    let mut buffer = String::from(rest.strip_prefix('(').unwrap_or(rest));
    loop {
        if let Some(end) = find_close_paren(&buffer) {
            let (items, tail) = buffer.split_at(end);
            check_trailing(&tail[1..], number)?;
            return parse_items(items, home, number);
        }
        let Some((_, next_line)) = lines.next() else {
            return Err(ReplayError::Syntax {
                line: number,
                message: "unclosed parenthesis",
            });
        };
        buffer.push('\n');
        buffer.push_str(next_line);
    }
}

/// The position of the close parenthesis that matches the outer one, outside quotes.
fn find_close_paren(text: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut double_quotes = false;
    let mut single_quotes = false;
    for (pos, c) in text.char_indices() {
        match c {
            '"' if !single_quotes => double_quotes = !double_quotes,
            '\'' if !double_quotes => single_quotes = !single_quotes,
            '(' if !double_quotes && !single_quotes => depth += 1,
            ')' if !double_quotes && !single_quotes => {
                depth -= 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => {}
        }
    }
    None
}

/// The list items: in double quotes ($HOME is expanded), single quotes (literal) or bare up to
/// the next space.
fn parse_items(text: &str, home: &Path, number: usize) -> Result<Vec<String>, ReplayError> {
    let mut items = Vec::new();
    let mut rest = text;
    loop {
        let no_space = rest.trim_start_matches([' ', '\t', '\n']);
        if no_space.is_empty() {
            return Ok(items);
        }
        let (item, trailing) = if let Some(body) = no_space.strip_prefix('"') {
            let end = body.find('"').ok_or(ReplayError::Syntax {
                line: number,
                message: "unclosed quote in the list",
            })?;
            (expand_home(&body[..end], home, number)?, &body[end + 1..])
        } else if let Some(body) = no_space.strip_prefix('\'') {
            let end = body.find('\'').ok_or(ReplayError::Syntax {
                line: number,
                message: "unclosed quote in the list",
            })?;
            (body[..end].to_string(), &body[end + 1..])
        } else {
            let end = no_space.find([' ', '\t', '\n']).unwrap_or(no_space.len());
            (
                expand_home(&no_space[..end], home, number)?,
                &no_space[end..],
            )
        };
        items.push(item);
        rest = trailing;
    }
}

/// What is left of the line after the value: nothing or a trailing comment, as in bash.
fn check_trailing(rest: &str, number: usize) -> Result<(), ReplayError> {
    let trailing = rest.trim_matches([' ', '\t']);
    if trailing.is_empty() || trailing.starts_with('#') {
        Ok(())
    } else {
        Err(ReplayError::Syntax {
            line: number,
            message: "unexpected text after the value",
        })
    }
}

/// Expands `$HOME` wherever it appears; any other dollar sign is rejected, just as the
/// script's set -u would reject a variable that does not exist. Backslashes are not supported.
fn expand_home(value: &str, home: &Path, number: usize) -> Result<String, ReplayError> {
    if value.contains('\\') {
        return Err(ReplayError::Syntax {
            line: number,
            message: "backslashes are not supported",
        });
    }
    let Some(dollar) = value.find('$') else {
        return Ok(value.to_string());
    };
    let after = &value[dollar + 1..];
    let is_home = after.starts_with("HOME")
        && !after[4..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if is_home {
        Ok(value.replace("$HOME", &home.display().to_string()))
    } else {
        Err(ReplayError::Syntax {
            line: number,
            message: "only $HOME is expanded",
        })
    }
}
