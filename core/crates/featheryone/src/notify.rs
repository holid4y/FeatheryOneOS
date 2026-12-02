use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::str::FromStr;

use zbus::Variant;

const DEST: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
    Critical,
}

impl Level {
    pub const ALL: [Level; 5] = [
        Level::Info,
        Level::Success,
        Level::Warning,
        Level::Error,
        Level::Critical,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Success => "success",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Critical => "critical",
        }
    }

    pub fn urgency(self) -> u8 {
        match self {
            Level::Info | Level::Success => 0,
            Level::Warning | Level::Error => 1,
            Level::Critical => 2,
        }
    }

    pub fn default_icon(self) -> &'static str {
        match self {
            Level::Info => "dialog-information",
            Level::Success => "dialog-positive",
            Level::Warning => "dialog-warning",
            Level::Error | Level::Critical => "dialog-error",
        }
    }

    pub fn waits_for_game(self) -> bool {
        matches!(self, Level::Info | Level::Success)
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown level \"{0}\" (use info, success, warning, error or critical)")]
pub struct UnknownLevel(pub String);

impl FromStr for Level {
    type Err = UnknownLevel;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Level::ALL
            .into_iter()
            .find(|l| l.as_str() == s)
            .ok_or_else(|| UnknownLevel(s.to_owned()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: Level,
    pub title: String,
    pub body: String,
    pub app: String,

    pub icon: Option<String>,

    pub cause: Option<String>,
}

impl Notice {
    fn fingerprint(&self) -> (Level, &str, &str) {
        (self.level, &self.title, &self.body)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Send(Notice),

    Queued,

    Duplicate,
}

#[derive(Debug, Default)]
pub struct Notifier {
    queue: VecDeque<Notice>,
    last_by_cause: HashMap<String, (Level, String, String)>,
}

impl Notifier {
    pub fn submit(&mut self, notice: Notice, game_open: bool) -> Outcome {
        if let Some(cause) = &notice.cause {
            let (level, title, body) = notice.fingerprint();
            let same = self
                .last_by_cause
                .get(cause)
                .is_some_and(|(l, t, b)| (*l, t.as_str(), b.as_str()) == (level, title, body));
            if same {
                return Outcome::Duplicate;
            }
            self.last_by_cause
                .insert(cause.clone(), (level, title.to_owned(), body.to_owned()));
        }
        if game_open && notice.level.waits_for_game() {
            self.queue.push_back(notice);
            Outcome::Queued
        } else {
            Outcome::Send(notice)
        }
    }

    pub fn game_closed(&mut self) -> Vec<Notice> {
        self.queue.drain(..).collect()
    }

    pub fn resolved(&mut self, cause: &str) {
        self.last_by_cause.remove(cause);
    }
}

pub async fn send(conn: &zbus::Connection, notice: &Notice) -> zbus::Result<u32> {
    let icon = notice
        .icon
        .as_deref()
        .unwrap_or(notice.level.default_icon());
    let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
    hints.insert("urgency", Variant::U8(notice.level.urgency()));
    hints.insert("x-featheryone-level", Variant::from(notice.level.as_str()));
    hints.insert("image-path", Variant::from(icon));
    hints.insert("sender-pid", Variant::I64(i64::from(std::process::id())));
    let reply = conn
        .call_method(
            Some(DEST),
            PATH,
            Some(IFACE),
            "Notify",
            &(
                notice.app.as_str(),
                0u32,
                "",
                notice.title.as_str(),
                notice.body.as_str(),
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )
        .await?;
    reply.body().deserialize::<u32>()
}
