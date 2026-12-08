//! The Hyprland request socket (`$XDG_RUNTIME_DIR/hypr/<signature>/.socket.sock`): the
//! `hyprctl` path without spawning a process, for the modules that send dispatches and reads
//! to the compositor.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// One request to the Hyprland request socket: writes, closes the write side and reads to the
/// end, like hyprctl. 3 s deadline.
pub async fn ask(requests: &Path, request: &str) -> Result<String, String> {
    let ask = async {
        let mut stream = tokio::net::UnixStream::connect(requests)
            .await
            .map_err(|e| format!("Hyprland socket: {e}"))?;
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|e| format!("writing the request: {e}"))?;
        stream
            .shutdown()
            .await
            .map_err(|e| format!("closing the write side: {e}"))?;
        let mut answer = String::new();
        stream
            .read_to_string(&mut answer)
            .await
            .map_err(|e| format!("Hyprland reply: {e}"))?;
        Ok(answer)
    };
    tokio::time::timeout(Duration::from_secs(3), ask)
        .await
        .map_err(|_| "Hyprland did not answer".to_owned())?
}
