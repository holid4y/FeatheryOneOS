//! Shadow of the legacy root units: the daemon subscribes to job completions on the system
//! D-Bus and, when an equivalent legacy unit (`featheryone-restart-*`,
//! `featheryone-bootnext-*`) finishes, checks that the root service would have done the same and
//! records it in the shadow history.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use featheryone::log::{log, Priority};
use featheryone::protocol::Envelope;
use featheryone::root::{
    windows_entry, NtfsVolume, Refusal, RestartableService, RootAction, RootReply,
};
use featheryone::shadow::Comparison;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath};

use crate::Core;

const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
/// Window in which the end of a unit restarted by the legacy script still counts: the script
/// runs the restart inside its own job, so the restarted unit's job finishes just before.
const SCRIPT_WINDOW: Duration = Duration::from_secs(60);
/// Deadline for the `boot.status` request to the root service: with no answer, the comparison
/// is left undetermined instead of blocking the monitor.
const BOOT_STATUS_DEADLINE: Duration = Duration::from_secs(10);

/// Follows job completions until the connection drops. Without the system D-Bus or the
/// subscription, it logs a warning and stops: no retry loop.
pub async fn follow(core: Rc<RefCell<Core>>) {
    if let Err(e) = watch(&core).await {
        log(
            Priority::Warning,
            "shadow",
            "root.monitor-unavailable",
            &format!("cannot follow legacy root units on the system D-Bus: {e}"),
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
    // Subscribe to the match rule before calling `Subscribe`, so no job completion slips by.
    let mut removed = MessageStream::for_match_rule(rule, &conn, None).await?;
    featheryone::systemd::subscribe(&conn).await?;
    let mut finished: Vec<(String, Instant)> = Vec::new();
    while let Some(message) = removed.next().await {
        let message = message?;
        let (_id, _job, unit, result): (u32, OwnedObjectPath, String, String) =
            message.body().deserialize()?;
        finished.retain(|(_, at)| at.elapsed() < SCRIPT_WINDOW);
        if result != "done" {
            continue;
        }
        let hdd = hdd_of(&core.borrow());
        let comparison = comparison_for(&conn, &unit, &finished, hdd.as_ref()).await;
        finished.push((unit, Instant::now()));
        if let Some((kind, comparison)) = comparison {
            core.borrow_mut().record_comparison(kind, comparison);
        }
    }
    Ok(())
}

/// The comparison for the legacy unit that finished, with its kind in the history; `None` when
/// the unit is not one of them.
async fn comparison_for(
    system: &Connection,
    unit: &str,
    finished: &[(String, Instant)],
    hdd: Option<&NtfsVolume>,
) -> Option<(&'static str, Comparison)> {
    if let Some(x) = script_name_of_restart(unit) {
        let service: RestartableService = x.parse().ok()?;
        return Some((
            "root",
            if finished.iter().any(|(u, _)| u == service.unit()) {
                Comparison::Clean
            } else {
                Comparison::Differs(format!(
                    "restart {x}: the script did not restart {}",
                    service.unit()
                ))
            },
        ));
    }
    match unit {
        "featheryone-bootnext-windows.service" => Some(("root", bootnext_comparison().await)),
        "featheryone-bootnext-clear.service" => Some(("root", clear_next_comparison().await)),
        "ntfs-dirty-fix.service" => Some(("health-ntfs", ntfs_comparison(system, hdd).await)),
        _ => None,
    }
}

/// The name the legacy restart script received (`bluetooth`, `rede`, `tailscale`).
fn script_name_of_restart(unit: &str) -> Option<&str> {
    unit.strip_prefix("featheryone-restart-")?
        .strip_suffix(".service")
}

/// Did the legacy BootNext unit leave Windows as the next boot? The root service reports what
/// the UEFI holds now; without its answer, there is nothing to decide.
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

/// Did the legacy unit that clears BootNext leave the UEFI with no next boot?
async fn clear_next_comparison() -> Comparison {
    let Some(info) = boot_status().await else {
        return undetermined();
    };
    if info.get("next").is_none_or(Value::is_null) {
        Comparison::Clean
    } else {
        let next = info["next"].as_str().unwrap_or_default();
        Comparison::Differs(format!(
            "bootnext-clear: BootNext was left at {next}, the service would have cleared it"
        ))
    }
}

fn undetermined() -> Comparison {
    Comparison::Undetermined("the root service did not answer boot.status".into())
}

/// The HDD shared with Windows, from the manifest; the legacy repair unit only handles it.
fn hdd_of(core: &Core) -> Option<NtfsVolume> {
    core.manifest.dual_boot.shared_disk().map(NtfsVolume::new)
}

/// The root service's plan matches the legacy flow for the HDD: `ntfsfix` without `-d` on the
/// device (which only the root fstab picks), `udevadm settle`, and reset-failed plus start of the
/// manifest HDD's mount unit.
fn is_ntfs_flow(plan: &str, hdd: &NtfsVolume) -> bool {
    let end = format!(
        " without -d; udevadm settle; reset-failed and start {}",
        hdd.mount_unit()
    );
    plan.starts_with("ntfsfix ") && plan.ends_with(&end)
}

/// The legacy unit that repairs the HDD's NTFS finished: would the root service have done the
/// same (its plan, in shadow mode) and is the mount active? Without an answer or a mount there
/// is nothing to decide: the once-per-boot seal and a missing disk also end without mounting.
async fn ntfs_comparison(system: &Connection, hdd: Option<&NtfsVolume>) -> Comparison {
    let Some(hdd) = hdd else {
        return Comparison::Undetermined("the manifest does not say which disk is the HDD".into());
    };
    let Some(plan) = ntfs_plan(hdd).await else {
        return Comparison::Undetermined("the root service did not answer the ntfs plan".into());
    };
    if !is_ntfs_flow(&plan, hdd) {
        return Comparison::Differs(format!(
            "the root service plan differs from the legacy flow: {plan}"
        ));
    }
    match featheryone_health::systemd::mount_active(Some(system), &hdd.mount_unit()).await {
        Ok(true) => Comparison::Clean,
        Ok(false) => Comparison::Undetermined(
            "the HDD mount did not become active (the once-per-boot seal or a missing disk explain it)"
                .into(),
        ),
        Err(e) => Comparison::Undetermined(format!("could not read the HDD mount: {e}")),
    }
}

/// The `disk.ntfs-fix` plan requested from the root service. It only asks while the service is
/// in shadow mode: in active mode the request would really act, and the shadow daemon does not
/// act; with no answer, nothing.
async fn ntfs_plan(hdd: &NtfsVolume) -> Option<String> {
    tokio::time::timeout(BOOT_STATUS_DEADLINE, async {
        let mut stream = tokio::net::UnixStream::connect(featheryone::root::root_socket())
            .await
            .ok()?;
        let ping = featheryone::root::encode_root_request(&RootAction::Ping).ok()?;
        stream
            .write_all(format!("{ping}\n").as_bytes())
            .await
            .ok()?;
        let (read, mut write) = stream.into_split();
        let mut lines = tokio::io::BufReader::new(read).lines();
        let line = lines.next_line().await.ok()??;
        let reply: Envelope<RootReply> = serde_json::from_str(&line).ok()?;
        match reply.body {
            RootReply::Pong { shadow: true, .. } => {}
            _ => return None,
        }
        let ask = featheryone::root::encode_root_request(&RootAction::DiskNtfsFix {
            volume: hdd.clone(),
        })
        .ok()?;
        write.write_all(format!("{ask}\n").as_bytes()).await.ok()?;
        loop {
            let line = lines.next_line().await.ok()??;
            let reply: Envelope<RootReply> = serde_json::from_str(&line).ok()?;
            match reply.body {
                RootReply::Refused {
                    reason: Refusal::Shadow { plan },
                } => return Some(plan),
                RootReply::Accepted { .. } | RootReply::Progress { .. } => {}
                _ => return None,
            }
        }
    })
    .await
    .ok()?
}

/// The `boot.status` requested from the root service over its socket; `None` with no answer.
pub(crate) async fn boot_status() -> Option<Value> {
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
