use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

const VERIFY_TIMEOUT: Duration = Duration::from_millis(500);

const PROGRAM_TIMEOUT: Duration = Duration::from_secs(5);

const MIC_STREAM_PROPS: &str = "{ application.name = \"mic-toggle\" }";

const RATE: f64 = 48000.0;
const TONE_LEN: usize = 3360;
const TONE_FADE: f64 = 384.0;
const TONE_PAUSE: usize = 1200;
const SAMPLE_AMPLITUDE: f64 = 0.3;

#[derive(Debug, Clone)]
pub struct MicToggle {
    pub pw_dump: PathBuf,
    pub wpctl: PathBuf,
    pub pw_play: PathBuf,
    pub qs: PathBuf,
    pub sounds: PathBuf,
    pub lock: PathBuf,
}

impl Default for MicToggle {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        let data =
            std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
        let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        Self {
            pw_dump: "pw-dump".into(),
            wpctl: "wpctl".into(),
            pw_play: "pw-play".into(),
            qs: "qs".into(),
            sounds: PathBuf::from(data).join("sounds/mic-toggle"),
            lock: PathBuf::from(runtime).join("mic-toggle.lock"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Source {
    id: i64,
    name: String,
    muted: Option<bool>,
    running: bool,
    priority: i64,
}

#[derive(Debug)]
enum MicError {
    NotFound(String),
    PermissionDenied(String),
    CalledProcess(String, i32),
    Timeout(String),
    JsonDecode(String),
    OSError(String),
}

impl MicError {
    fn class(&self) -> &'static str {
        match self {
            MicError::NotFound(_) => "FileNotFoundError",
            MicError::PermissionDenied(_) => "PermissionError",
            MicError::CalledProcess(..) => "CalledProcessError",
            MicError::Timeout(_) => "TimeoutExpired",
            MicError::JsonDecode(_) => "JSONDecodeError",
            MicError::OSError(_) => "OSError",
        }
    }

    fn message(&self) -> String {
        match self {
            MicError::NotFound(program) => {
                format!("[Errno 2] No such file or directory: '{program}'")
            }
            MicError::PermissionDenied(program) => {
                format!("[Errno 13] Permission denied: '{program}'")
            }
            MicError::CalledProcess(program, code) => {
                format!("Command '['{program}']' returned non-zero exit status {code}.")
            }
            MicError::Timeout(program) => {
                format!(
                    "Command '{program}' timed out after {} seconds",
                    PROGRAM_TIMEOUT.as_secs()
                )
            }
            MicError::JsonDecode(message) => message.clone(),
            MicError::OSError(message) => message.clone(),
        }
    }
}

pub fn run(mic: &MicToggle, action: Option<&str>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let action = action.unwrap_or("toggle");
    if !matches!(action, "toggle" | "mute" | "unmute" | "status") {
        let _ = writeln!(err, "Usage: mic-toggle [toggle|mute|unmute|status]");
        return 2;
    }
    match execute(mic, action, out) {
        Ok(code) => code,
        Err(error) => {
            toast(
                mic,
                "error",
                "Microphone not responding",
                &format!("PipeWire did not respond ({}).", error.class()),
                "error",
            );
            let _ = writeln!(err, "mic-toggle: {}", error.message());
            1
        }
    }
}

fn execute(mic: &MicToggle, action: &str, out: &mut dyn Write) -> Result<u8, MicError> {
    if action == "status" {
        let items = read_sources(mic)?;
        let _ = writeln!(out, "{}", status_json(&items));
        return Ok(0);
    }

    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&mic.lock)
        .map_err(|e| MicError::OSError(e.to_string()))?;

    lock.lock().map_err(|e| MicError::OSError(e.to_string()))?;
    let toggled = locked_toggle(mic, action);
    drop(lock);
    let (target, failed, after) = match toggled? {
        ToggleOutcome::NoSources => return Ok(1),
        ToggleOutcome::Done {
            target,
            failed,
            after,
        } => (target, failed, after),
    };
    let (level, title, message, icon) = report(target, &after);

    let beep_muted = if level == "info" {
        target
    } else {
        after.iter().all(|s| s.muted == Some(true))
    };
    if ensure_sounds(&mic.sounds).is_ok() {
        beep(mic, beep_muted);
    }
    toast(mic, level, title, &message, icon);
    let _ = writeln!(out, "{title}: {message}");
    Ok(if level == "info" && failed.is_empty() {
        0
    } else {
        1
    })
}

enum ToggleOutcome {
    NoSources,

    Done {
        target: bool,
        failed: Vec<i64>,
        after: Vec<Source>,
    },
}

fn locked_toggle(mic: &MicToggle, action: &str) -> Result<ToggleOutcome, MicError> {
    let items = read_sources(mic)?;
    if items.is_empty() {
        let (level, title, message, icon) = report(true, &[]);
        toast(mic, level, title, &message, icon);
        return Ok(ToggleOutcome::NoSources);
    }
    let target = decide(&items, action);
    let mut failed = Vec::new();
    for source in &items {
        let value = if target { "1" } else { "0" };
        let (_, code, _) = capture(
            &mic.wpctl,
            &["set-mute", &source.id.to_string(), value],
            PROGRAM_TIMEOUT,
        )?;
        if code != 0 {
            failed.push(source.id);
        }
    }
    let ids: HashSet<i64> = items.iter().map(|s| s.id).collect();
    let after = settle(mic, target, &ids)?;
    Ok(ToggleOutcome::Done {
        target,
        failed,
        after,
    })
}

fn read_sources(mic: &MicToggle) -> Result<Vec<Source>, MicError> {
    let (success, code, stdout) = capture(&mic.pw_dump, &[], PROGRAM_TIMEOUT)?;
    if !success {
        return Err(MicError::CalledProcess("pw-dump".into(), code));
    }
    let text = String::from_utf8_lossy(&stdout).to_string();
    let dump: Vec<Value> =
        serde_json::from_str(&text).map_err(|e| MicError::JsonDecode(json_message(&text, &e)))?;
    Ok(sources(&dump))
}

fn sources(dump: &[Value]) -> Vec<Source> {
    let mut result = Vec::new();
    for obj in dump {
        if obj["type"].as_str() != Some("PipeWire:Interface:Node") {
            continue;
        }
        let info = &obj["info"];
        let props = &info["props"];
        if props["media.class"].as_str() != Some("Audio/Source") {
            continue;
        }
        let mute = info["params"]["Props"]
            .as_array()
            .and_then(|entries| entries.iter().find(|p| p.get("mute").is_some()))
            .and_then(|p| p.get("mute"))
            .and_then(Value::as_bool);
        let id = obj["id"].as_i64().unwrap_or_default();
        let name = ["node.nick", "node.description", "node.name"]
            .iter()
            .find_map(|key| props[key].as_str().filter(|s| !s.is_empty()))
            .map(str::to_string)
            .unwrap_or_else(|| format!("node {id}"));
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let priority = props["priority.session"]
            .as_i64()
            .or_else(|| props["priority.session"].as_f64().map(|p| p as i64))
            .unwrap_or(0);
        result.push(Source {
            id,
            name,
            muted: mute,
            running: info["state"].as_str() == Some("running"),
            priority,
        });
    }
    result.sort_by_key(|s| (!s.running, -s.priority, s.id));
    result
}

fn decide(items: &[Source], action: &str) -> bool {
    match action {
        "mute" => true,
        "unmute" => false,
        _ => items.iter().any(|s| s.muted != Some(true)),
    }
}

fn names_of(labels: &[&str]) -> String {
    if labels.len() <= 2 {
        labels.join(" and ")
    } else {
        format!("{} and {} more", labels[0], labels.len() - 1)
    }
}

fn report(target: bool, after: &[Source]) -> (&'static str, &'static str, String, &'static str) {
    if after.is_empty() {
        return (
            "warn",
            "No microphone found",
            "PipeWire shows no physical audio input.".to_string(),
            "mic_off",
        );
    }
    let wrong: Vec<&Source> = after.iter().filter(|s| s.muted != Some(target)).collect();
    if !wrong.is_empty() {
        let state = if target { "open" } else { "muted" };
        let labels: Vec<&str> = wrong.iter().map(|s| s.name.as_str()).collect();
        return (
            "warn",
            "The microphone did not change everywhere",
            format!("Still {state}: {}.", names_of(&labels)),
            "warning",
        );
    }
    let labels: Vec<&str> = after.iter().map(|s| s.name.as_str()).collect();
    if target {
        ("info", "Microphone muted", names_of(&labels), "mic_off")
    } else {
        ("info", "Microphone unmuted", names_of(&labels), "mic")
    }
}

fn toast(mic: &MicToggle, level: &str, title: &str, message: &str, icon: &str) {
    let _ = Command::new(&mic.qs)
        .args([
            "-c",
            "caelestia",
            "ipc",
            "call",
            "toaster",
            level,
            title,
            message,
            icon,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

fn beep(mic: &MicToggle, muted: bool) {
    let _ = Command::new(&mic.pw_play)
        .args([
            "--volume",
            "0.6",
            "--media-role",
            "Notification",
            "-P",
            MIC_STREAM_PROPS,
        ])
        .arg(mic.sounds.join(if muted { "off.wav" } else { "on.wav" }))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

fn ensure_sounds(dir: &Path) -> std::io::Result<()> {
    let on = dir.join("on.wav");
    let off = dir.join("off.wav");
    if !on.exists() || !off.exists() {
        fs::create_dir_all(dir)?;
        fs::write(on, wav_bytes(660.0, 990.0))?;
        fs::write(off, wav_bytes(660.0, 440.0))?;
    }
    Ok(())
}

fn tone(freq: f64) -> Vec<f64> {
    (0..TONE_LEN)
        .map(|i| {
            let fade = (TONE_LEN as f64 - 1.0 - i as f64) / TONE_FADE;
            let envelope = (i as f64 / TONE_FADE).min(fade).min(1.0);
            SAMPLE_AMPLITUDE
                * envelope
                * (2.0 * std::f64::consts::PI * freq * i as f64 / RATE).sin()
        })
        .collect()
}

fn wav_bytes(first: f64, second: f64) -> Vec<u8> {
    let mut samples = tone(first);
    samples.extend(std::iter::repeat_n(0.0, TONE_PAUSE));
    samples.extend(tone(second));
    let mut data = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        data.extend_from_slice(&((sample * 32767.0) as i16).to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&(RATE as u32).to_le_bytes());
    wav.extend_from_slice(&((RATE * 2.0) as u32).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    wav
}

fn settle(mic: &MicToggle, target: bool, ids: &HashSet<i64>) -> Result<Vec<Source>, MicError> {
    let deadline = Instant::now() + VERIFY_TIMEOUT;
    loop {
        let after: Vec<Source> = read_sources(mic)?
            .into_iter()
            .filter(|s| ids.contains(&s.id))
            .collect();
        if after.iter().all(|s| s.muted == Some(target)) || Instant::now() >= deadline {
            return Ok(after);
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn status_json(items: &[Source]) -> String {
    let muted = if items.is_empty() {
        "null".to_string()
    } else {
        items.iter().all(|s| s.muted == Some(true)).to_string()
    };
    let entries: Vec<String> = items
        .iter()
        .map(|s| {
            format!(
                "{{\"id\": {}, \"name\": {}, \"muted\": {}, \"running\": {}, \"priority\": {}}}",
                s.id,
                crate::python_json::string(&s.name, false),
                match s.muted {
                    Some(value) => value.to_string(),
                    None => "null".to_string(),
                },
                s.running,
                s.priority
            )
        })
        .collect();
    format!(
        "{{\"muted\": {muted}, \"sources\": [{}]}}",
        entries.join(", ")
    )
}

fn capture(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(bool, i32, Vec<u8>), MicError> {
    let name = program
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| spawn_error(&name, e))?;
    let pipe = child.stdout.take();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = reader.join().unwrap_or_default();
                return Ok((status.success(), status.code().unwrap_or(-1), stdout));
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(MicError::Timeout(name));
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(MicError::OSError(e.to_string())),
        }
    }
}

fn spawn_error(name: &str, error: std::io::Error) -> MicError {
    match error.kind() {
        std::io::ErrorKind::NotFound => MicError::NotFound(name.to_string()),
        std::io::ErrorKind::PermissionDenied => MicError::PermissionDenied(name.to_string()),
        _ => MicError::OSError(error.to_string()),
    }
}

fn json_message(text: &str, error: &serde_json::Error) -> String {
    if text.trim().is_empty()
        || !matches!(
            text.trim_start().chars().next(),
            Some('[' | '{' | '"' | '-' | '0'..='9' | 't' | 'f' | 'n')
        )
    {
        "Expecting value: line 1 column 1 (char 0)".to_string()
    } else {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{decide, names_of, report, sources, status_json, wav_bytes, Source};

    fn source(id: i64, name: &str, muted: Option<bool>, running: bool, priority: i64) -> Source {
        Source {
            id,
            name: name.to_string(),
            muted,
            running,
            priority,
        }
    }

    #[test]
    fn sorting_puts_the_running_source_first() {
        let dump = serde_json::json!([
            {"type": "PipeWire:Interface:Node", "id": 10,
             "info": {"state": "idle", "params": {"Props": [{"mute": false}]},
                      "props": {"media.class": "Audio/Source", "node.nick": "a", "priority.session": 900}}},
            {"type": "PipeWire:Interface:Node", "id": 11,
             "info": {"state": "running", "params": {"Props": [{"mute": false}]},
                      "props": {"media.class": "Audio/Source", "node.nick": "b", "priority.session": 1}}},
            {"type": "PipeWire:Interface:Node", "id": 12,
             "info": {"state": "idle", "props": {"media.class": "Audio/Source/Virtual"}}},
            {"type": "PipeWire:Interface:Node", "id": 13, "info": {"props": {"media.class": "Audio/Sink"}}}
        ]);
        let found = sources(dump.as_array().unwrap());
        assert_eq!(found.len(), 2, "virtual e sink ficam de fora");
        assert_eq!(found[0].name, "b");
        assert_eq!(found[1].name, "a");
        let no_props = serde_json::json!([
            {"type": "PipeWire:Interface:Node", "id": 14,
             "info": {"state": "idle", "props": {"media.class": "Audio/Source"}}}
        ]);
        assert_eq!(sources(no_props.as_array().unwrap())[0].muted, None);
        assert_eq!(sources(no_props.as_array().unwrap())[0].priority, 0);
        assert_eq!(sources(no_props.as_array().unwrap())[0].name, "node 14");
    }

    #[test]
    fn decide_treats_undeclared_mute_as_open() {
        let items = [source(1, "a", None, false, 0)];
        assert!(decide(&items, "toggle"));
        assert!(decide(&items, "mute"));
        assert!(!decide(&items, "unmute"));
        let all_muted = [source(1, "a", Some(true), false, 0)];
        assert!(!decide(&all_muted, "toggle"));
    }

    #[test]
    fn names_fit_one_line() {
        assert_eq!(names_of(&["um"]), "um");
        assert_eq!(names_of(&["um", "dois"]), "um and dois");
        assert_eq!(names_of(&["um", "dois", "três"]), "um and 2 more");
    }

    #[test]
    fn report_tells_what_stayed_wrong() {
        let after = [
            source(1, "boa", Some(true), false, 0),
            source(2, "ruim", Some(false), false, 0),
        ];
        assert_eq!(
            report(true, &after),
            (
                "warn",
                "The microphone did not change everywhere",
                "Still open: ruim.".to_string(),
                "warning"
            )
        );
        assert_eq!(
            report(true, &[]),
            (
                "warn",
                "No microphone found",
                "PipeWire shows no physical audio input.".to_string(),
                "mic_off"
            )
        );
        assert_eq!(
            report(true, &[source(1, "boa", Some(true), false, 0)]),
            ("info", "Microphone muted", "boa".to_string(), "mic_off")
        );
        assert_eq!(
            report(false, &[source(1, "boa", Some(false), false, 0)]),
            ("info", "Microphone unmuted", "boa".to_string(), "mic")
        );
    }

    #[test]
    fn status_json_keeps_the_script_format() {
        let items = [
            source(40, "Blue  Yeti", Some(false), true, 100),
            source(41, "Câm de mesa USB", None, false, 900),
        ];
        assert_eq!(
            status_json(&items),
            "{\"muted\": false, \"sources\": [{\"id\": 40, \"name\": \"Blue  Yeti\", \"muted\": false, \"running\": true, \"priority\": 100}, {\"id\": 41, \"name\": \"Câm de mesa USB\", \"muted\": null, \"running\": false, \"priority\": 900}]}"
        );
        assert_eq!(status_json(&[]), "{\"muted\": null, \"sources\": []}");
        assert_eq!(crate::python_json::string("a\"b", false), "\"a\\\"b\"");
    }

    #[test]
    fn wav_has_the_header_and_the_two_tones() {
        let wav = wav_bytes(660.0, 990.0);
        assert_eq!(wav.len(), 44 + 2 * (3360 + 1200 + 3360));
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[36..40], b"data");
    }
}
