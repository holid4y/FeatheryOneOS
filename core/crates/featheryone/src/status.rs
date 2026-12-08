//! System status for other programs: the same JSON (schema 1) as the Python
//! `feathery status --json`, without sudo and without network. Reads the state files that the
//! backups, the snapshots and the updater write; computes nothing they have not already
//! recorded.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

pub const ALL_PARTS: &str = "backup,home_backup,snapshots,auto_update,git";
/// Backup destinations, in the order `feathery` uses.
const DESTINATIONS: [&str; 2] = ["disco", "servidor"];
const SNAPSHOTS_MAX_AGE: Duration = Duration::from_secs(600);
const SNAPSHOTS_WARNING: &str =
    "snapshots: the list in /run/featheryone/snapshots.json is missing or older than 10 min";

/// Where the status reads from. `from_env` uses the same paths as the Python `feathery`.
pub struct Sources {
    pub home: PathBuf,
    pub repo: PathBuf,
    /// List the root unit writes to `/run/featheryone/snapshots.json`.
    pub snapshots: PathBuf,
}

impl Sources {
    pub fn from_env() -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty())?);
        let repo = std::env::var_os("FEATHERYONE_REPO")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("Documents/FeatheryOne"));
        let snapshots = std::env::var_os("FEATHERYONE_SNAPSHOTS_JSON")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/run/featheryone/snapshots.json"));
        Some(Self {
            home,
            repo,
            snapshots,
        })
    }

    fn state(&self, file: &str) -> PathBuf {
        self.home.join(".local/state/featheryone").join(file)
    }
}

/// Builds the JSON with the requested parts (comma-separated; unknown names are ignored).
pub fn build(src: &Sources, parts: &str) -> Value {
    let parts: Vec<&str> = parts.split(',').collect();
    let has = |p: &str| parts.contains(&p);
    let mut out = Map::new();
    let mut warnings = Vec::new();
    out.insert("schema".into(), json!(1));
    out.insert("time".into(), json!(local_naive(SystemTime::now())));
    let optional = server_optional(&src.home);
    if has("backup") {
        let st = destinations(&src.state("backup.json"));
        let mut backup = Map::new();
        for d in DESTINATIONS {
            let e = st.get(d);
            backup.insert(
                d.into(),
                json!({
                    "last_ok": field(e, "last_ok"),
                    "last_error": field(e, "error"),
                    "optional": optional && d == "servidor",
                }),
            );
        }
        out.insert("backup".into(), Value::Object(backup));
    }
    if has("home_backup") {
        let st = destinations(&src.state("home-backup.json"));
        let mut home = Map::new();
        for d in DESTINATIONS {
            let e = st.get(d);
            home.insert(
                d.into(),
                json!({
                    "last_ok": field(e, "last_ok"),
                    "last_error": field(e, "error"),
                    "covered_bytes": field(e, "processed"),
                    "check": field(e, "last_check_result"),
                    "optional": optional && d == "servidor",
                }),
            );
        }
        out.insert("home_backup".into(), Value::Object(home));
    }
    if has("snapshots") {
        out.insert("snapshots".into(), snapshots(&src.snapshots, &mut warnings));
    }
    if has("auto_update") {
        let pending = read_json(
            &src.home
                .join(".local/state/desktop-auto-update/pending.json"),
        );
        let mut names: Vec<String> = match pending {
            Some(Value::Object(m)) => m.keys().cloned().collect(),
            _ => Vec::new(),
        };
        names.sort();
        out.insert("auto_update".into(), json!({ "pending": names }));
    }
    if has("git") {
        let last = git(&src.repo, &["log", "-1", "--format=%cI"])
            .map(|o| o.trim().to_owned())
            .filter(|s| !s.is_empty());
        out.insert(
            "git".into(),
            json!({
                "public_dirty": dirty(&src.repo),
                "public_last": last,
                "private_dirty": dirty(&src.repo.join("private")),
            }),
        );
    }
    out.insert("warnings".into(), json!(warnings));
    Value::Object(out)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// `{"destinations": {...}}` from a state file; missing or corrupt = empty.
fn destinations(path: &Path) -> Map<String, Value> {
    match read_json(path) {
        Some(Value::Object(mut m)) => match m.remove("destinations") {
            Some(Value::Object(d)) => d,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

fn field(entry: Option<&Value>, key: &str) -> Value {
    entry
        .and_then(|e| e.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Truthiness in the Python sense, which is how `feathery` and the health check read the JSON.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `backup.serverOptional` from `settings.json` (default: false). Unreadable means the
/// default, with a warning.
fn server_optional(home: &Path) -> bool {
    let path = home.join(".config/featheryone/settings.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return false;
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => v
            .get("backup")
            .and_then(|b| b.get("serverOptional"))
            .is_some_and(truthy),
        Err(e) => {
            eprintln!(
                "warning: {} unreadable ({e}); using the defaults",
                path.display()
            );
            false
        }
    }
}

fn snapshots(path: &Path, warnings: &mut Vec<String>) -> Value {
    let fresh = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .filter(|t| {
            SystemTime::now()
                .duration_since(*t)
                .map_or(true, |age| age <= SNAPSHOTS_MAX_AGE)
        });
    let list = fresh.and_then(|_| match read_json(path) {
        Some(Value::Array(list)) => Some(list),
        _ => None,
    });
    let Some(mut list) = list else {
        warnings.push(SNAPSHOTS_WARNING.into());
        return Value::Null;
    };
    let created = |s: &Value| s.get("created").and_then(Value::as_f64).unwrap_or(0.0);
    let tags = |s: &Value| {
        s.get("tags")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let is_daily = |s: &Value| tags(s).iter().any(|t| t == "daily");
    let kind = |s: &Value| match s.get("kind") {
        Some(k) if truthy(k) => k.clone(),
        _ if is_daily(s) => json!("daily"),
        _ => tags(s).first().cloned().unwrap_or(json!("manual")),
    };
    let last_daily = list
        .iter()
        .filter(|s| is_daily(s))
        .map(created)
        .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))));
    let pre_dnf = list
        .iter()
        .filter(|s| s.get("kind").and_then(Value::as_str) == Some("pre-dnf"))
        .count();
    // Newest first; ties keep the file order, like Python's stable sort.
    list.sort_by(|a, b| created(b).total_cmp(&created(a)));
    let items: Vec<Value> = list
        .iter()
        .map(|s| {
            let note = match s.get("comments") {
                Some(c) if truthy(c) => c.clone(),
                _ => json!(""),
            };
            json!({
                "id": s.get("name").cloned().unwrap_or(Value::Null),
                "time": local_offset(created(s)),
                "type": kind(s),
                "note": note,
            })
        })
        .collect();
    json!({
        "count": list.len(),
        "last_daily": last_daily.map(local_offset),
        "pre_dnf": pre_dnf,
        "items": items,
    })
}

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn dirty(repo: &Path) -> Option<usize> {
    git(repo, &["status", "--porcelain"]).map(|s| s.lines().count())
}

/// Local time broken into fields, and the offset from UTC in seconds.
fn local_tm(secs: i64) -> (libc::tm, i64) {
    let t = secs as libc::time_t;
    // SAFETY: `localtime_r` only writes to the `tm` we pass; zeroed is a valid `tm` value.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    let offset = tm.tm_gmtoff;
    (tm, offset)
}

fn date_time(tm: &libc::tm) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Like Python's `datetime.now().isoformat(timespec="seconds")`: local time, no timezone.
pub fn local_naive(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    date_time(&local_tm(secs).0)
}

/// Like `datetime.fromtimestamp(ts).astimezone().isoformat(timespec="seconds")`: with the timezone.
fn local_offset(ts: f64) -> String {
    let (tm, offset) = local_tm(ts.floor() as i64);
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.abs();
    let mut out = format!(
        "{}{sign}{:02}:{:02}",
        date_time(&tm),
        abs / 3600,
        abs % 3600 / 60
    );
    if abs % 60 != 0 {
        out.push_str(&format!(":{:02}", abs % 60));
    }
    out
}
