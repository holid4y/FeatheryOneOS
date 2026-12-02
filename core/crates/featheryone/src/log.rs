use std::io::{self, Write};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::sync::OnceLock;

pub const IDENTIFIER: &str = "featheryd";
const JOURNAL_SOCKET: &str = "/run/systemd/journal/socket";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Error = 3,
    Warning = 4,
    Info = 6,
}

#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    pub priority: Priority,
    pub module: &'a str,
    pub event: &'a str,
    pub message: &'a str,

    pub fields: &'a [(&'a str, &'a str)],
}

pub struct Logger {
    journal: Option<UnixDatagram>,
}

impl Logger {
    pub fn from_env() -> Self {
        let connected = std::env::var("JOURNAL_STREAM")
            .ok()
            .filter(|value| {
                stderr_identity().is_some_and(|(dev, ino)| journal_stream_matches(value, dev, ino))
            })
            .and_then(|_| Self::journal(Path::new(JOURNAL_SOCKET)).ok());
        connected.unwrap_or_else(Self::stderr)
    }

    pub fn journal(socket: &Path) -> io::Result<Self> {
        let journal = UnixDatagram::unbound()?;
        journal.connect(socket)?;
        Ok(Self {
            journal: Some(journal),
        })
    }

    pub fn stderr() -> Self {
        Self { journal: None }
    }

    pub fn write(&self, record: &Record) {
        let sent = self
            .journal
            .as_ref()
            .is_some_and(|journal| journal.send(&encode(record)).is_ok());
        if !sent {
            let _ = writeln!(io::stderr().lock(), "{}", stderr_line(record));
        }
    }
}

pub fn stderr_line(record: &Record) -> String {
    format!(
        "<{}>{IDENTIFIER}: {}",
        record.priority as u8, record.message
    )
}

pub fn journal_stream_matches(value: &str, dev: u64, ino: u64) -> bool {
    value
        .split_once(':')
        .and_then(|(d, i)| Some((d.parse::<u64>().ok()?, i.parse::<u64>().ok()?)))
        == Some((dev, ino))
}

fn stderr_identity() -> Option<(u64, u64)> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstat(2, &mut st) } == 0).then_some((st.st_dev, st.st_ino))
}

fn encode(record: &Record) -> Vec<u8> {
    let priority = (record.priority as u8).to_string();
    let base = [
        ("PRIORITY", priority.as_str()),
        ("SYSLOG_IDENTIFIER", IDENTIFIER),
        ("FEATHERY_MODULE", record.module),
        ("FEATHERY_EVENT", record.event),
        ("MESSAGE", record.message),
    ];
    let mut out = Vec::with_capacity(256);
    for (key, value) in base.iter().chain(record.fields) {
        out.extend_from_slice(key.as_bytes());
        if value.contains('\n') {
            out.push(b'\n');
            out.extend_from_slice(&(value.len() as u64).to_le_bytes());
            out.extend_from_slice(value.as_bytes());
        } else {
            out.push(b'=');
            out.extend_from_slice(value.as_bytes());
        }
        out.push(b'\n');
    }
    out
}

static GLOBAL: OnceLock<Logger> = OnceLock::new();

pub fn log(priority: Priority, module: &str, event: &str, message: &str) {
    log_with(priority, module, event, message, &[]);
}

pub fn log_with(
    priority: Priority,
    module: &str,
    event: &str,
    message: &str,
    fields: &[(&str, &str)],
) {
    GLOBAL.get_or_init(Logger::from_env).write(&Record {
        priority,
        module,
        event,
        message,
        fields,
    });
}
