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

        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        icon: Option<String>,
        #[serde(default)]
        cause: Option<String>,
    },

    NotifyFlush,
    GameStatus,
    DaemonInfo,
    ShadowHistory,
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

        loaded: bool,

        error: Option<String>,
        launchers: Vec<String>,
    },
    Notify {
        outcome: NotifyOutcome,

        shadow: bool,
    },
    Flushed {
        count: usize,
    },
    DaemonInfo {
        version: String,
        shadow: bool,
        pid: u32,

        started: String,
    },
    Game {
        known: bool,
        open: bool,
    },
    ShadowHistory {
        today: String,
        history: ShadowHistory,
    },
    Error {
        message: String,
    },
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
