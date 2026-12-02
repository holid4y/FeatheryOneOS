use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use featheryone::log::{log, Priority};
use featheryone::protocol::Envelope;
use featheryone::root::{windows_entry, RestartableService, RootAction, RootReply};
use featheryone::shadow::Comparison;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath};

use crate::Core;

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

const SCRIPT_WINDOW: Duration = Duration::from_secs(60);

const BOOT_STATUS_DEADLINE: Duration = Duration::from_secs(10);

pub async fn follow(core: Rc<RefCell<Core>>) {
    if let Err(e) = watch(&core).await {
        log(
            Priority::Warning,
            "shadow",
            "root.monitor-unavailable",
            &format!("cannot see the old root units stop on the system D-Bus: {e}"),
        );
    }
}

async fn watch(core: &Rc<RefCell<Core>>) -> zbus::Result<()> {
    let conn = Connection::system().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(MANAGER)
        .member("JobRemoved")
        .path(MANAGER_PATH)
        .build()?;

    let mut removed = MessageStream::for_match_rule(rule, &conn, None).await?;
    conn.call_method(Some(SYSTEMD), MANAGER_PATH, Some(MANAGER), "Subscribe", &())
        .await?;
    let mut finished: Vec<(String, Instant)> = Vec::new();
    while let Some(message) = removed.next().await {
        let message = message?;
        let (_id, _job, unit, result): (u32, OwnedObjectPath, String, String) =
            message.body().deserialize()?;
        finished.retain(|(_, at)| at.elapsed() < SCRIPT_WINDOW);
        if result != "done" {
            continue;
        }
        let comparison = comparison_for(&unit, &finished).await;
        finished.push((unit, Instant::now()));
        if let Some(comparison) = comparison {
            core.borrow_mut().record_comparison("root", comparison);
        }
    }
    Ok(())
}

async fn comparison_for(unit: &str, finished: &[(String, Instant)]) -> Option<Comparison> {
    if let Some(x) = script_name_of_restart(unit) {
        let service: RestartableService = x.parse().ok()?;
        return Some(if finished.iter().any(|(u, _)| u == service.unit()) {
            Comparison::Clean
        } else {
            Comparison::Differs(format!(
                "restart {x}: the script did not restart {}",
                service.unit()
            ))
        });
    }
    match unit {
        "featheryone-bootnext-windows.service" => Some(bootnext_comparison().await),
        "featheryone-bootnext-clear.service" => Some(clear_next_comparison().await),
        _ => None,
    }
}

fn script_name_of_restart(unit: &str) -> Option<&str> {
    unit.strip_prefix("featheryone-restart-")?
        .strip_suffix(".service")
}

async fn bootnext_comparison() -> Comparison {
    let Some(info) = boot_status().await else {
        return undetermined();
    };
    let next = info.get("next").and_then(Value::as_str);
    let expected = windows_entry(&info);
    match (next, expected) {
        (Some(next), Some(expected)) if next == expected => Comparison::Clean,
        (None, None) => Comparison::Clean,
        (next, expected) => Comparison::Differs(format!(
            "bootnext-windows: the script left {} and the Windows entry is {}",
            next.unwrap_or("nothing"),
            expected.unwrap_or("none")
        )),
    }
}

async fn clear_next_comparison() -> Comparison {
    let Some(info) = boot_status().await else {
        return undetermined();
    };
    if info.get("next").is_none_or(Value::is_null) {
        Comparison::Clean
    } else {
        let next = info["next"].as_str().unwrap_or_default();
        Comparison::Differs(format!(
            "bootnext-clear: BootNext stayed at {next}, the service would have cleared it"
        ))
    }
}

fn undetermined() -> Comparison {
    Comparison::Undetermined("the root service did not answer boot.status".into())
}

async fn boot_status() -> Option<Value> {
    tokio::time::timeout(BOOT_STATUS_DEADLINE, async {
        let mut stream = tokio::net::UnixStream::connect(featheryone::root::root_socket())
            .await
            .ok()?;
        let line = featheryone::root::encode_root_request(&RootAction::BootStatus).ok()?;
        stream
            .write_all(format!("{line}\n").as_bytes())
            .await
            .ok()?;
        let (read, _) = stream.into_split();
        let mut lines = tokio::io::BufReader::new(read).lines();
        loop {
            let line = lines.next_line().await.ok()??;
            let reply: Envelope<RootReply> = serde_json::from_str(&line).ok()?;
            match reply.body {
                RootReply::Done { result, .. } => return Some(result),
                RootReply::Failed { .. } | RootReply::Refused { .. } => return None,
                RootReply::Accepted { .. } | RootReply::Progress { .. } => {}
                RootReply::Pong { .. } | RootReply::Jobs { .. } => return None,
            }
        }
    })
    .await
    .ok()?
}
