//! The stream audio bus in the daemon: starts the PipeWire thread, feeds it the policy from the
//! manifest plus the per-app choices, and answers the socket. It has no legacy counterpart, so
//! it runs in both modes.

use std::collections::BTreeMap;

use featheryone::log::{log, Priority};
use featheryone::protocol::Reply;
use featheryone::stream::Choice;
use featheryone_stream::graph::Handle;
use featheryone_stream::policy::Policy;

use crate::Core;

/// State file (in the daemon's state dir) with the per-app choices.
pub const STATE: &str = "stream";

pub fn load_choices(core: &Core) -> BTreeMap<String, Choice> {
    core.state.load(STATE).unwrap_or_else(|e| {
        log(
            Priority::Warning,
            "stream",
            "state.unreadable",
            &format!("stream choices unreadable, using the defaults: {e}"),
        );
        BTreeMap::new()
    })
}

fn policy(core: &Core) -> Policy {
    let s = &core.manifest.stream;
    Policy {
        bus: s.bus.clone(),
        exclude: s.exclude.clone(),
        exclude_roles: s.exclude_roles.clone(),
        system_capture: s.system_capture.clone(),
        choices: core.stream_choices.clone(),
    }
}

/// Brings the thread in line with the manifest: started, stopped or given the new policy.
pub fn sync(core: &mut Core) {
    let enabled = core.manifest.stream.enabled;
    match (&core.stream, enabled) {
        (Some(handle), true) => handle.set_policy(policy(core)),
        (Some(_), false) => {
            core.stream = None;
            log(
                Priority::Info,
                "stream",
                "stopped",
                "stream bus turned off in the manifest",
            );
        }
        (None, true) => match Handle::spawn(policy(core)) {
            Ok(handle) => core.stream = Some(handle),
            Err(e) => log(
                Priority::Error,
                "stream",
                "start-failed",
                &format!("stream bus failed to start: {e}"),
            ),
        },
        (None, false) => {}
    }
}

pub fn status(core: &Core) -> Reply {
    Reply::Stream {
        enabled: core.manifest.stream.enabled,
        snapshot: core.stream.as_ref().map(Handle::snapshot),
        choices: core.stream_choices.clone(),
    }
}

pub fn choose(core: &mut Core, app: &str, choice: Option<Choice>) -> Reply {
    let app = app.trim().to_lowercase();
    if app.is_empty() {
        return Reply::Error {
            message: "empty app name".into(),
        };
    }
    match choice {
        Some(choice) => core.stream_choices.insert(app.clone(), choice),
        None => core.stream_choices.remove(&app),
    };
    if let Err(e) = core.state.save(STATE, &core.stream_choices) {
        return Reply::Error {
            message: format!("choice not saved: {e}"),
        };
    }
    log(
        Priority::Info,
        "stream",
        "choice",
        &format!(
            "{app}: {}",
            match choice {
                Some(Choice::Include) => "goes to the stream",
                Some(Choice::Exclude) => "is kept out of the stream",
                None => "back to the default",
            }
        ),
    );
    if let Some(handle) = &core.stream {
        handle.set_policy(policy(core));
    }
    status(core)
}
