//! Injects a script into the main process of an Electron app through the Node inspector.
//!
//! `NODE_OPTIONS=--require` is rejected by the packaged Electron, but `--inspect` goes through
//! (the `EnableNodeCliInspectArguments` fuse is on). The inspector comes up before the main
//! module exists, so the injection waits for `process.mainModule.require` to appear, runs the
//! script with that `require` and closes the inspector: no port is left open afterwards.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::{sleep, timeout_at, Instant};

use crate::devtools::{http_get_json, DevtoolsError, Session};
use crate::json::Json;

/// How often to ask again (the inspector and the main module come up at different moments
/// and give no notice).
const POLL: Duration = Duration::from_millis(250);

/// The question that tells whether the main module exists yet.
const MAIN_READY: &str = "typeof process.mainModule?.require";

/// Closes the inspector after a short delay, so the injection reply arrives before the
/// connection drops.
const CLOSE: &str = "process.mainModule.require('node:inspector').close()";

/// How the attempt ended when it did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The script ran and the inspector was closed.
    Injected,
    /// The inspector did not show up in time (the app started without it or never came up).
    NeverUp,
    /// The app exited first: the single-instance case, where the new process hands its
    /// arguments to the one already running and exits right away.
    AppExited,
    /// The inspector vanished mid-conversation with no JS error: the process went away.
    InspectorGone,
}

/// The text that runs in the main process: the script inside a function that receives the
/// main module's `require` (Electron's own is not visible from the inspector), followed by
/// the inspector shutdown.
fn expression(script: &str) -> String {
    format!(
        "(function(require){{{script}\n}})(process.mainModule.require.bind(process.mainModule)); \
         setTimeout(() => {CLOSE}, 100); 'ok'"
    )
}

/// The WebSocket of the Node process the inspector advertises. A target that is not `node`
/// is not ours: the launcher picked the port at random, but another process could have
/// taken it afterwards.
async fn node_target(port: u16) -> Option<String> {
    let list = http_get_json(port, "/json/list").await.ok()?;
    list.as_arr()?.iter().find_map(|target| {
        (target.get("type").and_then(Json::as_str) == Some("node")).then_some(())?;
        target
            .get("webSocketDebuggerUrl")
            .and_then(Json::as_str)
            .map(str::to_owned)
    })
}

/// The port still accepts connections.
async fn port_answers(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).await.is_ok()
}

/// The message of the JS that failed: the exception description, or the generic text.
fn exception_text(result: &Json) -> Option<String> {
    let details = result.get("exceptionDetails")?;
    let text = details
        .get("exception")
        .and_then(|e| e.get("description"))
        .and_then(Json::as_str)
        .or_else(|| details.get("text").and_then(Json::as_str))
        .unwrap_or("JS error");
    Some(text.to_owned())
}

/// Injects `script` into the app whose inspector listens on `port`, waiting up to `limit` for
/// the inspector and the main module. `app_gone` says the app has already exited (the wait
/// ends at once).
///
/// `Err` is a failure with the app still alive (a script that throws, a connection that drops
/// with the port still open, a main module that was not ready in time); the inspector is
/// closed before returning, when possible.
pub async fn inject(
    port: u16,
    script: &str,
    limit: Duration,
    app_gone: &mut dyn FnMut() -> bool,
) -> Result<Outcome, DevtoolsError> {
    let deadline = Instant::now() + limit;
    let url = loop {
        if app_gone() {
            return Ok(Outcome::AppExited);
        }
        if let Some(url) = node_target(port).await {
            break url;
        }
        if Instant::now() >= deadline {
            return Ok(Outcome::NeverUp);
        }
        sleep(POLL).await;
    };
    match converse(&url, script, deadline, app_gone).await {
        Err(_) if app_gone() => Ok(Outcome::AppExited),
        Err(_) if !port_answers(port).await => Ok(Outcome::InspectorGone),
        other => other,
    }
}

async fn converse(
    url: &str,
    script: &str,
    deadline: Instant,
    app_gone: &mut dyn FnMut() -> bool,
) -> Result<Outcome, DevtoolsError> {
    let late = || DevtoolsError::new("the injection did not finish in time");
    let mut session = timeout_at(deadline, Session::open(url))
        .await
        .map_err(|_| late())??;
    loop {
        let asked = timeout_at(deadline, session.evaluate(MAIN_READY, false))
            .await
            .map_err(|_| late())??;
        let ready = asked
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(Json::as_str);
        if ready == Some("function") {
            break;
        }
        if app_gone() {
            return Ok(Outcome::AppExited);
        }
        if Instant::now() >= deadline {
            return Err(late());
        }
        sleep(POLL).await;
    }
    let injected = timeout_at(deadline, session.evaluate(&expression(script), false))
        .await
        .map_err(|_| late())??;
    if let Some(text) = exception_text(&injected) {
        // The script never reached the `setTimeout` that closes the inspector: close it from outside.
        let _ = session.evaluate(CLOSE, false).await;
        return Err(DevtoolsError::new(text));
    }
    Ok(Outcome::Injected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expression_wraps_the_script_and_closes_the_inspector() {
        let text = expression("// trailing comment");
        assert!(text.starts_with("(function(require){// trailing comment\n})("));
        assert!(text.contains("node:inspector"));
        assert!(text.ends_with("'ok'"));
    }

    #[test]
    fn the_exception_text_prefers_the_description() {
        let parsed = Json::parse(
            r#"{"exceptionDetails": {"text": "Uncaught", "exception": {"description": "Error: x"}}}"#,
        )
        .unwrap();
        assert_eq!(exception_text(&parsed).as_deref(), Some("Error: x"));
        let bare = Json::parse(r#"{"exceptionDetails": {"text": "Uncaught"}}"#).unwrap();
        assert_eq!(exception_text(&bare).as_deref(), Some("Uncaught"));
        assert_eq!(exception_text(&Json::parse("{}").unwrap()), None);
    }
}
