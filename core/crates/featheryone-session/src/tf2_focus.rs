use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use featheryone::manifest::Session;
use serde_json::Value;

const TF2_CLASSES: [&str; 4] = ["steam_app_440", "tf_win64.exe", "tf.exe", "hl2_linux"];

const NORMAL: &str = "1";
const PLAYING: &str = "0";

pub fn enabled(session: &Session) -> bool {
    session.tf2_focus_guard
}

#[derive(Debug, Clone)]
pub struct Tf2Focus {
    pub hyprctl: PathBuf,
    pub socket: PathBuf,
}

impl Tf2Focus {
    pub fn from_env() -> Option<Self> {
        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
        Some(Self {
            hyprctl: "hyprctl".into(),
            socket: PathBuf::from(runtime)
                .join("hypr")
                .join(signature)
                .join(".socket2.sock"),
        })
    }
}

pub fn run_env(out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let Some(guard) = Tf2Focus::from_env() else {
        let _ = writeln!(err, "no HYPRLAND_INSTANCE_SIGNATURE or XDG_RUNTIME_DIR");
        return 1;
    };
    run(&guard, out).unwrap_or(1)
}

pub fn run(guard: &Tf2Focus, out: &mut dyn Write) -> io::Result<u8> {
    let mut state: Option<&'static str> = None;
    apply(guard, &mut state, false, out)?;
    let stream = UnixStream::connect(&guard.socket)?;
    listen(guard, &mut state, stream, out)?;

    let _ = set_follow_mouse(guard, NORMAL);
    Ok(0)
}

fn apply(
    guard: &Tf2Focus,
    state: &mut Option<&'static str>,
    force: bool,
    out: &mut dyn Write,
) -> io::Result<()> {
    if force {
        *state = None;
    }
    let new = if tf2_open(guard) { PLAYING } else { NORMAL };
    if *state != Some(new) {
        set_follow_mouse(guard, new)?;
        *state = Some(new);
        let _ = writeln!(out, "tf2-focus-guard: follow_mouse={new}");
        let _ = out.flush();
    }
    Ok(())
}

fn listen(
    guard: &Tf2Focus,
    state: &mut Option<&'static str>,
    mut stream: UnixStream,
    out: &mut dyn Write,
) -> io::Result<()> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        while let Some(pos) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = buffer.drain(..=pos).collect();

            let event = String::from_utf8_lossy(&line[..pos]);
            if event.starts_with("openwindow>>") || event.starts_with("closewindow>>") {
                apply(guard, state, false, out)?;
            } else if event.starts_with("configreloaded>>") {
                apply(guard, state, true, out)?;
            }
        }
    }
    Ok(())
}

fn tf2_open(guard: &Tf2Focus) -> bool {
    let Ok(output) = Command::new(&guard.hyprctl)
        .args(["clients", "-j"])
        .output()
    else {
        return false;
    };
    tf2_open_from(&String::from_utf8_lossy(&output.stdout))
}

fn tf2_open_from(text: &str) -> bool {
    serde_json::from_str::<Vec<Value>>(text)
        .map(|clients| {
            clients.iter().any(|client| {
                client["class"]
                    .as_str()
                    .is_some_and(|class| TF2_CLASSES.contains(&class))
            })
        })
        .unwrap_or(false)
}

fn set_follow_mouse(guard: &Tf2Focus, value: &str) -> io::Result<()> {
    Command::new(&guard.hyprctl)
        .args(["keyword", "input:follow_mouse", value])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?
        .wait()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::tf2_open_from;

    #[test]
    fn tf2_is_open_only_with_its_window_classes() {
        assert!(tf2_open_from(
            "[{\"class\": \"firefox\"}, {\"class\": \"steam_app_440\"}]"
        ));
        assert!(tf2_open_from("[{\"class\": \"hl2_linux\"}]"));
        assert!(!tf2_open_from("[{\"class\": \"firefox\"}]"));
        assert!(!tf2_open_from("[{\"address\": \"0x1\"}]"));
        assert!(!tf2_open_from("lixo"));
        assert!(!tf2_open_from(""));
    }
}
