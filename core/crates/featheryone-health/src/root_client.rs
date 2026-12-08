//! The client of the root service over its socket: one request and the final reply, with a
//! deadline per action. Reads return the raw `result` for the check to decide on; actions that
//! change something, when the service is in shadow mode, answer with the plan and the client
//! counts them as refused.

use std::path::PathBuf;
use std::time::Duration;

use featheryone::protocol::Envelope;
use featheryone::root::{encode_root_request, Refusal, RootAction, RootReply};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The deadline for a request to the root service: it covers the whole NTFS repair (120 s),
/// the longest path of all.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(120);

/// The root service over its socket, as the checks talk to it.
#[derive(Debug, Clone)]
pub struct Root {
    pub socket: PathBuf,
    pub deadline: Duration,
}

impl Root {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            deadline: DEFAULT_DEADLINE,
        }
    }

    /// Sends the action and returns the job's `result`; `Failed`/`Refused` and the deadline
    /// become an error carrying the responder's text.
    pub async fn ask(&self, action: &RootAction) -> Result<Value, String> {
        let ask = async {
            let mut stream = tokio::net::UnixStream::connect(&self.socket)
                .await
                .map_err(|e| format!("root service: {e}"))?;
            let line = encode_root_request(action).map_err(|e| format!("root request: {e}"))?;
            stream
                .write_all(format!("{line}\n").as_bytes())
                .await
                .map_err(|e| format!("write to the root service: {e}"))?;
            let (read, _) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            loop {
                let line = lines
                    .next_line()
                    .await
                    .map_err(|e| format!("reply from the root service: {e}"))?
                    .ok_or("the root service closed without replying")?;
                let reply: Envelope<RootReply> = serde_json::from_str(&line)
                    .map_err(|e| format!("unreadable reply from the root service: {e}"))?;
                match reply.body {
                    RootReply::Done { result, .. } => return Ok(result),
                    RootReply::Failed { error, .. } => return Err(error),
                    // The plain-text reasons are the ones the service writes to its own log.
                    RootReply::Refused { reason } => {
                        return Err(match reason {
                            Refusal::Unauthorized => "not authorized".to_owned(),
                            Refusal::Invalid { message } => message,
                            Refusal::Busy { action, since } => {
                                format!("busy with {action} since {since}")
                            }
                            Refusal::Shadow { plan } => format!("shadow: {plan}"),
                        })
                    }
                    // Progress does not change the final reply.
                    RootReply::Accepted { .. } | RootReply::Progress { .. } => {}
                    RootReply::Pong { .. } | RootReply::Jobs { .. } => {
                        return Err("reply is not a job reply".into())
                    }
                }
            }
        };
        tokio::time::timeout(self.deadline, ask)
            .await
            .map_err(|_| {
                format!(
                    "the root service did not respond within {:?}",
                    self.deadline
                )
            })?
    }
}

/// The default client, on the standard root socket.
pub fn default_client() -> Root {
    Root::new(featheryone::root::root_socket())
}
