use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MIN_GAP: i64 = 1;

pub struct SeenNotice {
    pub app: String,
    pub desktop_entry: Option<String>,
}

impl SeenNotice {
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            desktop_entry: None,
        }
    }

    pub fn with_desktop_entry(app: impl Into<String>, entry: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            desktop_entry: Some(entry.into()),
        }
    }
}

pub struct Sounds {
    conf: PathBuf,
    home: PathBuf,
    exact: HashMap<String, PathBuf>,

    norm: BTreeMap<String, PathBuf>,
    mtime: Option<i64>,
    last: HashMap<String, i64>,
    reloads: usize,
}

impl Sounds {
    pub fn new(conf: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        let mut sounds = Self {
            conf: conf.into(),
            home: home.into(),
            exact: HashMap::new(),
            norm: BTreeMap::new(),
            mtime: None,
            last: HashMap::new(),
            reloads: 0,
        };
        sounds.load();
        sounds
    }

    pub fn entries(&self) -> usize {
        self.exact.len()
    }

    pub fn maybe_reload(&mut self) -> Option<usize> {
        let current = mtime_of(&self.conf);
        if current == self.mtime {
            return None;
        }
        self.load();
        self.reloads += 1;
        Some(self.exact.len())
    }

    pub fn reloads(&self) -> usize {
        self.reloads
    }

    pub fn decide(&mut self, notice: &SeenNotice, now: i64) -> Option<PathBuf> {
        self.maybe_reload();
        if let Some(file) = self.lookup(&notice.app) {
            return self.gate(&notice.app.to_lowercase(), file, now);
        }
        if let Some(entry) = &notice.desktop_entry {
            if let Some(file) = self.lookup(entry) {
                return self.gate(&entry.to_lowercase(), file, now);
            }
        }
        None
    }

    fn load(&mut self) {
        self.exact.clear();
        self.norm.clear();
        self.mtime = mtime_of(&self.conf);
        let Ok(bytes) = fs::read(&self.conf) else {
            return;
        };
        for line in String::from_utf8_lossy(&bytes).split('\n') {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = trim_bash(k);
            let v = trim_bash(v);
            if k.is_empty() || k.starts_with('#') || v.is_empty() {
                continue;
            }
            let file = expand_tilde(v, &self.home);
            self.exact.insert(k.to_lowercase(), file.clone());
            let key = norm(k);
            if !key.is_empty() {
                self.norm.insert(key, file);
            }
        }
    }

    fn lookup(&self, raw: &str) -> Option<PathBuf> {
        if raw.is_empty() {
            return None;
        }
        if let Some(file) = self.exact.get(&raw.to_lowercase()) {
            return Some(file.clone());
        }
        let key = norm(raw);
        if key.is_empty() {
            return None;
        }
        if let Some(file) = self.norm.get(&key) {
            return Some(file.clone());
        }
        self.norm
            .iter()
            .find(|(k, _)| !k.is_empty() && (key.contains(k.as_str()) || k.contains(key.as_str())))
            .map(|(_, file)| file.clone())
    }

    fn gate(&mut self, key: &str, file: PathBuf, now: i64) -> Option<PathBuf> {
        if !readable(&file) {
            return None;
        }
        let last = self.last.get(key).copied().unwrap_or(0);
        if now - last < MIN_GAP {
            return None;
        }
        self.last.insert(key.to_string(), now);
        Some(file)
    }
}

pub fn play(pw_play: &Path, file: &Path) -> io::Result<()> {
    let spawned = Command::new(pw_play)
        .arg("--volume")
        .arg("0.9")
        .arg(file)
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

fn mtime_of(path: &Path) -> Option<i64> {
    let seconds = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some(seconds.as_secs() as i64)
}

fn strip_cr(s: &str) -> &str {
    &s[..s.find('\r').unwrap_or(s.len())]
}

fn trim_bash(s: &str) -> &str {
    strip_cr(s).trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r'))
}

fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

fn expand_tilde(v: &str, home: &Path) -> PathBuf {
    match v.strip_prefix('~') {
        Some(rest) => {
            let mut path = home.as_os_str().to_os_string();
            path.push(rest);
            PathBuf::from(path)
        }
        None => PathBuf::from(v),
    }
}

fn readable(file: &Path) -> bool {
    fs::File::open(file).is_ok()
}
