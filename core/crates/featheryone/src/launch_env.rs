use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::manifest::{Launcher, Manifest};
use crate::shadow::Comparison;

pub const MAX_HOPS: u8 = 4;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expectations {
    pub set: BTreeMap<String, String>,

    pub unset: Vec<String>,

    pub appended: BTreeMap<String, String>,

    pub non_empty: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ruling {
    Set(String),
    Unset,
    Append(String),
    NonEmpty,
}

pub fn expectations(manifest: &Manifest, launcher: &Launcher, home: &Path) -> Expectations {
    let home = home.to_string_lossy();
    let mut rulings = BTreeMap::new();
    let mut current = Some(launcher);
    for _ in 0..=MAX_HOPS {
        let Some(l) = current else { break };
        for k in l.env_default.keys() {
            if !matches!(
                rulings.get(k),
                Some(Ruling::Append(_)) | Some(Ruling::Set(_))
            ) {
                rulings.insert(k.clone(), Ruling::NonEmpty);
            }
        }
        for (k, item) in &l.env_append {
            rulings.insert(k.clone(), Ruling::Append(item.clone()));
        }
        for (k, v) in &l.env {
            rulings.insert(k.clone(), Ruling::Set(template(v, &home)));
        }
        for k in &l.unset {
            rulings.insert(k.clone(), Ruling::Unset);
        }
        current = l
            .via
            .as_ref()
            .and_then(|name| manifest.launchers.iter().find(|l| l.name() == name));
    }
    let mut out = Expectations::default();
    for (k, ruling) in rulings {
        match ruling {
            Ruling::Set(v) => {
                out.set.insert(k, v);
            }
            Ruling::Unset => out.unset.push(k),
            Ruling::Append(item) => {
                out.appended.insert(k, item);
            }
            Ruling::NonEmpty => out.non_empty.push(k),
        }
    }
    out
}

pub fn compare(expected: &Expectations, environ: &BTreeMap<String, String>) -> Comparison {
    let mut parts = Vec::new();
    for (k, v) in &expected.set {
        match environ.get(k) {
            Some(actual) if actual == v => {}
            Some(actual) => parts.push(format!("{k}: expected \"{v}\", process has \"{actual}\"")),
            None => parts.push(format!("{k}: expected \"{v}\", missing in the process")),
        }
    }
    for k in &expected.unset {
        if environ.contains_key(k) {
            parts.push(format!("{k}: should be absent"));
        }
    }
    for (k, item) in &expected.appended {
        if !environ
            .get(k)
            .is_some_and(|v| v.split(':').any(|i| i == item))
        {
            parts.push(format!("{k}: missing the item \"{item}\""));
        }
    }
    for k in &expected.non_empty {
        if environ.get(k).is_none_or(|v| v.is_empty()) {
            parts.push(format!("{k}: should have a value"));
        }
    }
    if parts.is_empty() {
        Comparison::Clean
    } else {
        Comparison::Differs(parts.join("; "))
    }
}

pub fn program(launcher: &Launcher, home: &Path) -> Option<PathBuf> {
    let exec = launcher.exec.as_ref()?;
    let path = expand(exec, home);
    if path.is_absolute() {
        Some(path)
    } else if path.components().count() == 1 {
        find_in_path(&path)
    } else {
        None
    }
}

pub fn find_in_path(name: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn template(value: &str, home: &str) -> String {
    value.replace("{home}", home)
}

pub fn expand(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_owned(),
    }
}
