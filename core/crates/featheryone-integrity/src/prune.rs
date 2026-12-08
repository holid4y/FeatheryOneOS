//! Cleaning up WirePlumber's saved state: the same filters as the existing script
//! (`wireplumber-state-prune`, frozen in `tests/fixtures/integrity`). It runs when the daemon
//! starts, before wireplumber reads the state, and again when the state changes while
//! wireplumber is stopped.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::prune_json::Json;
use crate::rule::{IntegrityError, Verdict};

/// The two keys pinned by the old daemon: they only lose their `target` field.
const PINNED: [&str; 2] = [
    "Output/Audio:application.name:Discord",
    "Output/Audio:application.name:Trivo",
];

/// The state files that the prune cleans.
const STREAM_PROPERTIES: &str = "stream-properties";
const DEFAULT_NODES: &str = "default-nodes";

/// The state files the rule watches: they only change when WirePlumber saves its state (on
/// exit), so the event arrives while it is stopped.
pub fn watched(paths: &crate::rule::Paths) -> [PathBuf; 2] {
    [
        paths.wireplumber().join(STREAM_PROPERTIES),
        paths.wireplumber().join(DEFAULT_NODES),
    ]
}

/// What happens to a line of the state.
enum Line {
    Keep,
    Remove,
    Replace(String),
}

/// Checks the state without changing anything: drifts when the cleanup would change a file.
pub fn verify(state: &Path) -> Result<Verdict, IntegrityError> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(text) = read(state.join(STREAM_PROPERTIES))? {
        let (removed, rewritten) = count(&text, stream_line);
        if removed > 0 {
            parts.push(format!("{STREAM_PROPERTIES}: {removed} entries to remove"));
        }
        if rewritten > 0 {
            parts.push(format!(
                "{STREAM_PROPERTIES}: {rewritten} lines to rewrite without the stale target"
            ));
        }
    }
    if let Some(text) = read(state.join(DEFAULT_NODES))? {
        let (removed, _) = count(&text, default_line);
        if removed > 0 {
            parts.push(format!("{DEFAULT_NODES}: {removed} entries to remove"));
        }
    }
    if parts.is_empty() {
        Ok(Verdict::Met)
    } else {
        Ok(Verdict::Deviates {
            problem: parts.join("; "),
            plan: format!("clean {} and {}", STREAM_PROPERTIES, DEFAULT_NODES),
        })
    }
}

/// The state file, if it exists; a missing file is clean by definition.
fn read(path: std::path::PathBuf) -> Result<Option<String>, IntegrityError> {
    match fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(IntegrityError::Io {
            what: "read the state".into(),
            path,
            source: e,
        }),
    }
}

/// (lines to remove, lines to rewrite) for the text under the given filter.
fn count(text: &str, keep: fn(&str) -> Line) -> (usize, usize) {
    let mut removed = 0;
    let mut rewritten = 0;
    for line in split_lines(text) {
        match keep(line) {
            Line::Keep => {}
            Line::Remove => removed += 1,
            Line::Replace(_) => rewritten += 1,
        }
    }
    (removed, rewritten)
}

/// The lines with their line breaks, like the script's `splitlines(keepends=True)`.
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push(&text[start..=at]);
            start = at + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// A line of `stream-properties`: the replay stream's line is removed (its name is random on
/// every replay start); the pinned apps' lines lose the old daemon's `target` field.
fn stream_line(line: &str) -> Line {
    let Some((key, value)) = line.split_once('=') else {
        return Line::Keep;
    };
    if key.contains(":gsr-") {
        return Line::Remove;
    }
    if PINNED.contains(&key) && line.contains("\"target\":") {
        if let Some(Json::Object(fields)) = Json::parse(value) {
            let without_target: Vec<(String, Json)> = fields
                .into_iter()
                .filter(|(field, _)| field != "target")
                .collect();
            return Line::Replace(format!("{key}={}\n", Json::Object(without_target).dumps()));
        }
    }
    Line::Keep
}

/// A line of `default-nodes`: the virtual `desktop-audio` sink is removed as the default.
fn default_line(line: &str) -> Line {
    if line.trim_end().ends_with("=desktop-audio") {
        Line::Remove
    } else {
        Line::Keep
    }
}

/// The cleanup itself: rewrites each file that would change, through a temporary file and a
/// rename like the script does, and returns how many lines were removed. If nothing is dirty,
/// nothing is written.
pub fn apply(state: &Path) -> Result<usize, IntegrityError> {
    let mut removed_total = 0;
    let keeps = [
        (STREAM_PROPERTIES, stream_line as fn(&str) -> Line),
        (DEFAULT_NODES, default_line),
    ];
    for (file, keep) in keeps {
        let path = state.join(file);
        let Some(text) = read(path.clone())? else {
            continue;
        };
        let (out, removed) = rewrite(&text, keep);
        if let Some(new) = out {
            let tmp = state.join(format!("{file}.prune"));
            fs::write(&tmp, new).map_err(IntegrityError::io("rewrite the state", &tmp))?;
            fs::rename(&tmp, &path).map_err(IntegrityError::io("replace the state", &path))?;
            removed_total += removed;
        }
    }
    Ok(removed_total)
}

/// The rewritten text when anything changes, and how many lines were removed.
fn rewrite(text: &str, keep: fn(&str) -> Line) -> (Option<String>, usize) {
    let mut out = String::with_capacity(text.len());
    let mut removed = 0;
    let mut changed = false;
    for line in split_lines(text) {
        match keep(line) {
            Line::Keep => out.push_str(line),
            Line::Remove => {
                removed += 1;
                changed = true;
            }
            Line::Replace(new) => {
                out.push_str(&new);
                changed = true;
            }
        }
    }
    (changed.then_some(out), removed)
}
