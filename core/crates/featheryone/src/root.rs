use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::protocol::SCHEMA;

pub const WINDOWS_ENTRY: &str = "Windows Boot Manager";

pub fn windows_entry(boot_status: &serde_json::Value) -> Option<&str> {
    boot_status
        .get("entries")?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?;
            let id = entry.get("id")?.as_str()?;
            name.starts_with(WINDOWS_ENTRY).then_some(id)
        })
        .next()
}

pub const ROOT_SOCKET: &str = "/run/featheryone/root.sock";

pub fn root_socket() -> PathBuf {
    std::env::var_os("FEATHERYONE_ROOT_SOCKET")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(ROOT_SOCKET))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "args", deny_unknown_fields)]
pub enum RootAction {
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "root.jobs")]
    Jobs,
    #[serde(rename = "root.attach")]
    Attach { job: u64 },
    #[serde(rename = "boot.status")]
    BootStatus,
    #[serde(rename = "boot.next-windows")]
    BootNextWindows,
    #[serde(rename = "boot.clear-next")]
    BootClearNext,
    #[serde(rename = "service.restart")]
    ServiceRestart { service: RestartableService },
}

impl RootAction {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Jobs => "root.jobs",
            Self::Attach { .. } => "root.attach",
            Self::BootStatus => "boot.status",
            Self::BootNextWindows => "boot.next-windows",
            Self::BootClearNext => "boot.clear-next",
            Self::ServiceRestart { .. } => "service.restart",
        }
    }

    pub fn group(&self) -> Option<ActionGroup> {
        match self {
            Self::Ping | Self::Jobs | Self::Attach { .. } => None,
            Self::BootStatus | Self::BootNextWindows | Self::BootClearNext => {
                Some(ActionGroup::Boot)
            }
            Self::ServiceRestart { .. } => Some(ActionGroup::Services),
        }
    }

    pub fn mutates(&self) -> bool {
        matches!(
            self,
            Self::BootNextWindows | Self::BootClearNext | Self::ServiceRestart { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RestartableService {
    Bluetooth,
    Rede,
    Tailscale,
}

impl FromStr for RestartableService {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "bluetooth" => Ok(Self::Bluetooth),
            "rede" => Ok(Self::Rede),
            "tailscale" => Ok(Self::Tailscale),
            other => Err(format!(
                "unknown service: {other} (bluetooth|rede|tailscale)"
            )),
        }
    }
}

impl RestartableService {
    pub fn unit(&self) -> &'static str {
        match self {
            Self::Bluetooth => "bluetooth.service",
            Self::Rede => "NetworkManager.service",
            Self::Tailscale => "tailscaled.service",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionGroup {
    Boot,
    Services,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum RootReply {
    Pong {
        version: String,
        shadow: bool,
        jobs: usize,
    },
    Accepted {
        job: u64,
    },
    Progress {
        job: u64,
        phase: String,
        text: String,
    },
    Done {
        job: u64,
        result: serde_json::Value,
    },
    Failed {
        job: u64,
        error: String,
    },
    Refused {
        reason: Refusal,
    },
    Jobs {
        jobs: Vec<JobInfo>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Refusal {
    Unauthorized,
    Invalid { message: String },
    Busy { action: String, since: String },
    Shadow { plan: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInfo {
    pub job: u64,
    pub action: String,
    pub since: String,
    pub running: bool,
}

pub fn decode_root_request(line: &str) -> Result<RootAction, String> {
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
    let mut value: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("invalid request: {e}"))?;
    let Some(object) = value.as_object_mut() else {
        return Err("invalid request: expected an object".into());
    };
    object.remove("schema");
    serde_json::from_value(value).map_err(|e| format!("invalid request: {e}"))
}

pub fn encode_root_request(action: &RootAction) -> Result<String, String> {
    let mut value =
        serde_json::to_value(action).map_err(|e| format!("serialize the action: {e}"))?;
    let Some(object) = value.as_object_mut() else {
        return Err("the action did not become a request object".into());
    };
    object.insert("schema".into(), serde_json::json!(SCHEMA));
    serde_json::to_string(&value).map_err(|e| format!("serialize the request: {e}"))
}
