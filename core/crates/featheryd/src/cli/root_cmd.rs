//! `feathery root`: talks to the root service over its socket, shows the progress of each
//! job and prints the result as text.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use featheryone::protocol::Envelope;
use featheryone::root::{encode_root_request, Refusal, RestartableService, RootAction, RootReply};
use serde_json::Value;

/// Deadline for each `ping` reply: the service answers immediately, with no job in between.
const PING_DEADLINE: Duration = Duration::from_secs(10);
/// Deadline between replies of a job: the service bounds each of its actions (a restart can take
/// up to 90 s with no progress line in between), and the CLI follows it to the end.
const FOLLOW_DEADLINE: Duration = Duration::from_secs(120);

pub const USAGE: &str = "usage: feathery root ping|jobs|attach <job>|boot.status|boot.next-windows|boot.clear-next|firmware.accept|service.restart <bluetooth|rede|tailscale>";

/// What to say when the root service is not there: it may not even be installed yet.
const NOT_THERE: &str =
    "the root service is not installed or its socket is not active; check with: systemctl status featheryd-root.socket";

/// The socket exists, but belongs only to the session owner (their group, mode 0660).
const NO_PERMISSION: &str =
    "no permission on the root service socket: only the session owner can request root actions";

/// The request the arguments describe; the error is the usage message (exit code 2).
fn parse(args: &[String]) -> Result<RootAction, String> {
    let mut rest = args.iter();
    let action = match rest.next().map(String::as_str) {
        Some("ping") => RootAction::Ping,
        Some("jobs") => RootAction::Jobs,
        Some("attach") => {
            let job = rest
                .next()
                .ok_or_else(|| "feathery root: missing job number".to_owned())?;
            let job = job
                .parse::<u64>()
                .map_err(|_| format!("feathery root: invalid job: {job}"))?;
            RootAction::Attach { job }
        }
        Some("boot.status") => RootAction::BootStatus,
        Some("boot.next-windows") => RootAction::BootNextWindows,
        Some("boot.clear-next") => RootAction::BootClearNext,
        Some("firmware.accept") => RootAction::FirmwareAccept,
        Some("service.restart") => {
            let name = rest
                .next()
                .ok_or_else(|| "feathery root: missing service".to_owned())?;
            let service: RestartableService =
                name.parse().map_err(|e| format!("feathery root: {e}"))?;
            RootAction::ServiceRestart { service }
        }
        Some(other) => {
            return Err(format!(
                "feathery root: unknown subcommand: {other}\n{USAGE}"
            ))
        }
        None => return Err(USAGE.to_owned()),
    };
    if let Some(extra) = rest.next() {
        return Err(format!("feathery root: too many arguments: {extra}"));
    }
    Ok(action)
}

/// One reply line from the root service.
fn decode(line: &str) -> Result<RootReply, String> {
    serde_json::from_str::<Envelope<RootReply>>(line)
        .map(|envelope| envelope.body)
        .map_err(|e| format!("invalid response from the root service: {e}"))
}

/// Sends the request and returns the reply reader; any error means the service is not there.
fn send(
    action: &RootAction,
    deadline: Duration,
) -> std::io::Result<std::io::Lines<BufReader<UnixStream>>> {
    let mut stream = UnixStream::connect(featheryone::root::root_socket())?;
    stream.set_read_timeout(Some(deadline))?;
    stream.set_write_timeout(Some(deadline))?;
    let line = encode_root_request(action).map_err(std::io::Error::other)?;
    stream.write_all(format!("{line}\n").as_bytes())?;
    Ok(BufReader::new(stream).lines())
}

/// Only the time of a `YYYY-MM-DDTHH:MM:SS` moment; without the T, returned as is.
fn hour_of(moment: &str) -> &str {
    moment.split_once('T').map_or(moment, |(_, hour)| hour)
}

/// The name of the UEFI entry with that number, if there is one.
fn entry_name<'a>(info: &'a Value, id: &str) -> Option<&'a str> {
    info.get("entries")?
        .as_array()?
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|entry| entry.get("name"))
        .and_then(Value::as_str)
}

/// A UEFI entry number with its name: `0004 (Fedora)`; without a number, `none`.
fn boot_id(info: &Value, id: &Value) -> String {
    let Some(id) = id.as_str() else {
        return "none".into();
    };
    match entry_name(info, id) {
        Some(name) => format!("{id} ({name})"),
        None => id.to_owned(),
    }
}

/// The boot order as entry names; an id without a name appears as its number.
fn boot_order(info: &Value) -> String {
    let names: Vec<String> = info["order"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|id| match id.as_str() {
            Some(id) => entry_name(info, id).unwrap_or(id).to_owned(),
            None => "none".to_owned(),
        })
        .collect();
    names.join(", ")
}

/// The UEFI state as text, what `os-switch status` shows without sudo.
fn print_boot_status(info: &Value) {
    println!("current: {}", boot_id(info, &info["current"]));
    println!("next: {}", boot_id(info, &info["next"]));
    println!("order: {}", boot_order(info));
}

/// The refusal as text: in shadow mode it is expected (exit code 0); anything else is an error.
fn refused(reason: Refusal) -> u8 {
    match reason {
        Refusal::Shadow { plan } => {
            println!("shadow mode, nothing done; would do: {plan}");
            0
        }
        Refusal::Busy { action, since } => {
            eprintln!("busy with {action} since {}", hour_of(&since));
            1
        }
        Refusal::Unauthorized => {
            eprintln!("this user cannot request root actions");
            1
        }
        Refusal::Invalid { message } => {
            eprintln!("{message}");
            1
        }
    }
}

/// `doctor` asks whether the root service is there: a ping and the first reply.
pub(crate) fn answers_ping() -> bool {
    let mut replies = match send(&RootAction::Ping, PING_DEADLINE) {
        Ok(replies) => replies,
        Err(_) => return false,
    };
    let Some(Ok(line)) = replies.next() else {
        return false;
    };
    matches!(decode(&line), Ok(RootReply::Pong { .. }))
}

pub fn run(args: &[String]) -> u8 {
    let action = match parse(args) {
        Ok(action) => action,
        Err(message) => {
            eprintln!("{message}");
            return 2;
        }
    };
    let readable_boot_status = matches!(action, RootAction::BootStatus);
    let mut replies = match send(&action, FOLLOW_DEADLINE) {
        Ok(replies) => replies,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("{NO_PERMISSION}");
            return 1;
        }
        Err(_) => {
            eprintln!("{NOT_THERE}");
            return 1;
        }
    };
    loop {
        let line = match replies.next() {
            Some(Ok(line)) => line,
            _ => {
                eprintln!("{NOT_THERE}");
                return 1;
            }
        };
        match decode(&line) {
            Ok(RootReply::Pong {
                version,
                shadow,
                jobs,
            }) => {
                let mode = if shadow { "shadow" } else { "active" };
                println!("root service {version} ({mode}), {jobs} job(s) running");
                return 0;
            }
            Ok(RootReply::Jobs { jobs }) => {
                for job in jobs {
                    let state = if job.running { "running" } else { "finished" };
                    println!(
                        "#{} {} since {} {state}",
                        job.job,
                        job.action,
                        hour_of(&job.since)
                    );
                }
                return 0;
            }
            Ok(RootReply::Accepted { job }) => println!("job {job} accepted"),
            Ok(RootReply::Progress { phase, text, .. }) => println!("  {phase}: {text}"),
            Ok(RootReply::Done { result, .. }) => {
                if readable_boot_status {
                    print_boot_status(&result);
                } else {
                    println!("done: {result}");
                }
                return 0;
            }
            Ok(RootReply::Failed { error, .. }) => {
                eprintln!("failed: {error}");
                return 1;
            }
            Ok(RootReply::Refused { reason }) => return refused(reason),
            Err(message) => {
                eprintln!("{message}");
                return 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn parses_every_subcommand() {
        assert_eq!(parse(&args(&["ping"])).unwrap(), RootAction::Ping);
        assert_eq!(parse(&args(&["jobs"])).unwrap(), RootAction::Jobs);
        assert_eq!(
            parse(&args(&["attach", "3"])).unwrap(),
            RootAction::Attach { job: 3 }
        );
        assert_eq!(
            parse(&args(&["boot.status"])).unwrap(),
            RootAction::BootStatus
        );
        assert_eq!(
            parse(&args(&["boot.next-windows"])).unwrap(),
            RootAction::BootNextWindows
        );
        assert_eq!(
            parse(&args(&["boot.clear-next"])).unwrap(),
            RootAction::BootClearNext
        );
        assert_eq!(
            parse(&args(&["firmware.accept"])).unwrap(),
            RootAction::FirmwareAccept
        );
        for (name, service) in [
            ("bluetooth", RestartableService::Bluetooth),
            ("rede", RestartableService::Rede),
            ("tailscale", RestartableService::Tailscale),
        ] {
            assert_eq!(
                parse(&args(&["service.restart", name])).unwrap(),
                RootAction::ServiceRestart { service },
                "{name}"
            );
        }
    }

    #[test]
    fn wrong_arguments_are_usage_errors() {
        for case in [
            vec![],
            vec!["dance"],
            vec!["attach"],
            vec!["attach", "x"],
            vec!["service.restart"],
            vec!["service.restart", "sshd"],
            vec!["ping", "here"],
            vec!["boot.status", "--active"],
            vec!["firmware.accept", "--now"],
        ] {
            let error = parse(&args(&case)).unwrap_err();
            assert!(
                error.starts_with("feathery root:") || error.starts_with("usage:"),
                "{case:?}: {error}"
            );
        }
    }

    #[test]
    fn hour_of_takes_only_the_time() {
        assert_eq!(hour_of("2026-12-01T10:20:30"), "10:20:30");
        assert_eq!(hour_of("10:20:30"), "10:20:30");
    }

    #[test]
    fn boot_ids_carry_the_entry_name() {
        let info = serde_json::json!({
            "entries": [
                {"id": "0004", "name": "Fedora"},
                {"id": "0001", "name": "Windows Boot Manager"},
            ]
        });
        assert_eq!(boot_id(&info, &serde_json::json!("0004")), "0004 (Fedora)");
        assert_eq!(
            boot_id(&info, &serde_json::json!("0001")),
            "0001 (Windows Boot Manager)"
        );
        assert_eq!(boot_id(&info, &serde_json::json!("0007")), "0007");
        assert_eq!(boot_id(&info, &serde_json::Value::Null), "none");
    }

    #[test]
    fn boot_order_shows_only_names() {
        let info = serde_json::json!({
            "order": ["0004", "0001", "0007"],
            "entries": [
                {"id": "0004", "name": "Fedora"},
                {"id": "0001", "name": "Windows Boot Manager"},
            ]
        });
        assert_eq!(boot_order(&info), "Fedora, Windows Boot Manager, 0007");
        assert_eq!(boot_order(&serde_json::json!({ "order": [] })), "");
    }
}
