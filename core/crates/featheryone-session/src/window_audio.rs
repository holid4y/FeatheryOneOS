use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

pub struct WindowAudio {
    pub hyprctl: PathBuf,
    pub pactl: PathBuf,
    pub pstree: PathBuf,
    pub notify_send: PathBuf,
}

impl Default for WindowAudio {
    fn default() -> Self {
        Self {
            hyprctl: "/usr/local/bin/hyprctl".into(),
            pactl: "pactl".into(),
            pstree: "pstree".into(),
            notify_send: "notify-send".into(),
        }
    }
}

pub fn run(audio: &WindowAudio, args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    if args.first().is_some_and(|a| a == "--list") {
        return list(audio, out);
    }
    let pid = focused_pid(audio);
    if pid <= 0 {
        let _ = writeln!(err, "no focused window");
        return 1;
    }

    let mut pids = tree_pids(audio, pid);
    if pids.is_empty() {
        pids.push(pid.to_string());
    }
    let streams = window_streams(audio, &pids);
    if streams.is_empty() {
        let _ = writeln!(err, "the focused window is not playing audio");
        return 1;
    }
    let target = match args.first() {
        Some(target) => target.clone(),
        None => match cycle_target(audio, streams[0].0.as_str()) {
            Some(target) => target,
            None => return 1,
        },
    };

    let name = sink_name(audio, &target);
    let destination = if name.is_empty() { &target } else { &name };
    for (sid, _) in &streams {
        let _ = Command::new(&audio.pactl)
            .args(["move-sink-input", sid.as_str(), target.as_str()])
            .stderr(Stdio::null())
            .status();
    }
    let _ = writeln!(out, "window audio -> {destination}");
    if !audio.notify_send.as_os_str().is_empty() {
        let _ = Command::new(&audio.notify_send)
            .args(["-t", "2500", "Window audio", destination])
            .stderr(Stdio::null())
            .status();
    }
    0
}

fn list(audio: &WindowAudio, out: &mut dyn Write) -> u8 {
    let _ = writeln!(out, "Available outputs:");
    for (id, name) in short_sinks(audio) {
        let _ = writeln!(out, "  {id:<4} {name}");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "Streams playing now:");
    let text = pactl_output(audio, &["list", "sink-inputs"]);
    let mut block: Option<(String, String, String)> = None;
    let print = |block: Option<(String, String, String)>, out: &mut dyn Write| {
        if let Some((id, sink, app)) = block {
            if !sink.is_empty() {
                let _ = writeln!(out, "  stream {id:<6} sink {sink:<4} {app}");
            }
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Sink Input #") {
            print(block.take(), out);
            block = Some((rest.trim().to_string(), String::new(), String::new()));
        } else if let Some((_, sink, app)) = block.as_mut() {
            if line.contains("application.name = ") {
                *app = field_joined_after_equals(line);
            } else if line.starts_with("\tSink: ") {
                *sink = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
            }
        }
    }
    print(block, out);
    0
}

fn field_joined_after_equals(line: &str) -> String {
    let no_quotes = line.replace('"', "");
    let fields: Vec<&str> = no_quotes.split_whitespace().collect();
    fields.iter().skip(2).copied().collect::<Vec<_>>().join(" ")
}

fn pactl_output(audio: &WindowAudio, args: &[&str]) -> String {
    Command::new(&audio.pactl)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn short_sinks(audio: &WindowAudio) -> Vec<(String, String)> {
    let text = pactl_output(audio, &["list", "short", "sinks"]);
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?.to_string();
            let name = fields.next().unwrap_or_default().to_string();
            Some((id, name))
        })
        .collect()
}

fn focused_pid(audio: &WindowAudio) -> i64 {
    Command::new(&audio.hyprctl)
        .args(["-j", "activewindow"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_str::<Value>(&String::from_utf8_lossy(&o.stdout)).ok())
        .and_then(|window| {
            let pid = &window["pid"];
            pid.as_i64().or_else(|| pid.as_str()?.parse::<i64>().ok())
        })
        .unwrap_or(0)
}

fn tree_pids(audio: &WindowAudio, pid: i64) -> Vec<String> {
    let text = Command::new(&audio.pstree)
        .args(["-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    paren_digits(&text)
}

fn paren_digits(text: &str) -> Vec<String> {
    let mut pids = Vec::new();
    let mut digits = String::new();
    let mut inside = false;
    for c in text.chars() {
        match c {
            '(' => {
                inside = true;
                digits.clear();
            }
            ')' => {
                if inside && !digits.is_empty() {
                    pids.push(digits.clone());
                }
                inside = false;
            }
            c if inside && c.is_ascii_digit() => digits.push(c),
            _ => inside = false,
        }
    }
    pids
}

struct StreamBlock {
    id: String,
    pid: Option<String>,
    sink: String,
}

fn sink_input_blocks(text: &str) -> Vec<StreamBlock> {
    let mut blocks = Vec::new();
    for block in text.split("Sink Input #").skip(1) {
        let id = block
            .split('\n')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        const PID_KEY: &str = "application.process.id = \"";
        let pid = block.find(PID_KEY).and_then(|start| {
            let rest = &block[start + PID_KEY.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            (!digits.is_empty() && rest[digits.len()..].starts_with('"')).then_some(digits)
        });
        let sink = block
            .lines()
            .find(|line| line.starts_with("\tSink: "))
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or_default()
            .to_string();
        blocks.push(StreamBlock { id, pid, sink });
    }
    blocks
}

fn window_streams(audio: &WindowAudio, pids: &[String]) -> Vec<(String, String)> {
    let text = pactl_output(audio, &["list", "sink-inputs"]);
    sink_input_blocks(&text)
        .into_iter()
        .filter(|block| block.pid.as_ref().is_some_and(|pid| pids.contains(pid)))
        .map(|block| (block.id, block.sink))
        .collect()
}

fn cycle_target(audio: &WindowAudio, first: &str) -> Option<String> {
    let text = pactl_output(audio, &["list", "sink-inputs"]);
    let current = sink_input_blocks(&text)
        .into_iter()
        .find(|block| block.id == first)
        .map(|block| block.sink)
        .unwrap_or_default();
    let ids: Vec<String> = short_sinks(audio).into_iter().map(|(id, _)| id).collect();
    let count = ids.len();
    if count == 0 {
        return None;
    }
    let idx = ids.iter().rposition(|id| id == &current).unwrap_or(0);
    Some(ids[(idx + 1) % count].clone())
}

fn sink_name(audio: &WindowAudio, target: &str) -> String {
    short_sinks(audio)
        .into_iter()
        .find(|(id, name)| id == target || name == target)
        .map(|(_, name)| name)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{field_joined_after_equals, paren_digits, sink_input_blocks};

    #[test]
    fn equals_field_joins_words_without_quotes() {
        assert_eq!(
            field_joined_after_equals("\t\tapplication.name = \"Jogo da Steam\""),
            "Jogo da Steam"
        );
        assert_eq!(field_joined_after_equals("\t\tapplication.name = \"\""), "");
    }

    #[test]
    fn blocks_carry_id_pid_and_sink() {
        let text = "Sink Input #25\n\tSink: 80\n\t\tapplication.process.id = \"1234\"\n\
                    Sink Input #31\n\tSink: 81\n\t\tapplication.name = \"Outro\"\n";
        let blocks = sink_input_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].id, "25");
        assert_eq!(blocks[0].pid.as_deref(), Some("1234"));
        assert_eq!(blocks[0].sink, "80");
        assert_eq!(blocks[1].pid, None);
        assert_eq!(blocks[1].sink, "81");
    }

    #[test]
    fn parens_scanner_takes_only_digit_groups() {
        assert_eq!(
            paren_digits("chromium(1234)-+-{thr}(12a)──(56)\n"),
            vec!["1234".to_string(), "56".to_string()]
        );
        assert!(paren_digits("sem parênteses").is_empty());
    }
}
