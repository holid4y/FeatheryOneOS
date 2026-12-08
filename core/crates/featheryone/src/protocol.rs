//! Protocol of the `featheryd` socket: one JSON request per line, one reply per line, always
//! with `schema`. The CLI, the `link` and the `root-helper` all speak this same protocol.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::notify::Level;
use crate::shadow::ShadowHistory;

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    Ping,
    ManifestStatus,
    Notify {
        level: Level,
        title: String,
        #[serde(default)]
        body: String,
        /// Without an app name, the manifest one applies (`[notify] app`).
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        icon: Option<String>,
        #[serde(default)]
        cause: Option<String>,
    },
    /// Delivers now what was waiting for the game to close.
    NotifyFlush,
    /// The `pc-health` health round: returns the report and the exit code.
    HealthRun {
        #[serde(default)]
        notify: bool,
    },
    GameStatus,
    DaemonInfo,
    ShadowHistory,
    IntegrityStatus,
    /// The stream audio bus: the graph seen from the bus and the per-app choices.
    StreamStatus,
    /// Sets (or clears, with `None`) the choice for one app.
    StreamChoose {
        app: String,
        #[serde(default)]
        choice: Option<crate::stream::Choice>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyOutcome {
    Sent,
    Queued,
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum Reply {
    Pong,
    ManifestStatus {
        path: PathBuf,
        /// False while there is no manifest: the daemon runs with the defaults.
        loaded: bool,
        /// Why the latest version was rejected (`file:line: problem`); the previous one stays.
        error: Option<String>,
        launchers: Vec<String>,
    },
    Notify {
        outcome: NotifyOutcome,
        /// In shadow mode the daemon decides, logs and shows nothing.
        shadow: bool,
    },
    Flushed {
        count: usize,
    },
    HealthRun {
        report: String,
        /// 1 when the worst level is critical, as `pc-health` exits.
        exit: u8,
    },
    DaemonInfo {
        version: String,
        shadow: bool,
        pid: u32,
        /// Local time the daemon started.
        started: String,
    },
    Game {
        /// False when the daemon cannot tell (no D-Bus or no unit).
        known: bool,
        open: bool,
    },
    ShadowHistory {
        /// Local day of the daemon (`YYYY-MM-DD`), the reference for consecutive clean days.
        today: String,
        history: ShadowHistory,
    },
    /// The findings of the daily integrity check, for the doctor.
    IntegrityStatus {
        /// Local time of the last check (`YYYY-MM-DDTHH:MM:SS`); `None` if it never ran.
        at: Option<String>,
        findings: Vec<IntegrityFinding>,
        /// The rules failing to reapply (three failures in a row), with the count.
        failing: Vec<FailingRule>,
    },
    Stream {
        enabled: bool,
        /// `None` when the bus thread is not running (disabled or no PipeWire yet).
        snapshot: Option<crate::stream::Snapshot>,
        choices: std::collections::BTreeMap<String, crate::stream::Choice>,
    },
    Error {
        message: String,
    },
}

/// One finding of the daily integrity check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrityFinding {
    /// The cause (`integrity.rpm.<package>` or `integrity.<kind>:<path>`), for the notification
    /// and for the doctor.
    pub cause: String,
    pub problem: String,
    /// The command that fixes it.
    pub fix: String,
}

/// An integrity rule failing to reapply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailingRule {
    pub cause: String,
    /// Consecutive failures.
    pub consecutive: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub schema: u32,
    #[serde(flatten)]
    pub body: T,
}

impl<T> Envelope<T> {
    pub fn new(body: T) -> Self {
        Self {
            schema: SCHEMA,
            body,
        }
    }
}

pub fn socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("featheryone").join("featheryd.sock")
}

/// Reads a request line. The error comes as a message ready for the `error` reply.
pub fn decode_request(line: &str) -> Result<Request, String> {
    #[derive(Deserialize)]
    struct Head {
        schema: u32,
    }
    let head: Head = serde_json::from_str(line).map_err(|e| format!("invalid request: {e}"))?;
    if head.schema != SCHEMA {
        return Err(format!(
            "unsupported schema {} (this daemon speaks {SCHEMA})",
            head.schema
        ));
    }
    serde_json::from_str::<Envelope<Request>>(line)
        .map(|e| e.body)
        .map_err(|e| format!("invalid request: {e}"))
}
