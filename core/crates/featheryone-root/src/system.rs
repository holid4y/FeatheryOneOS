use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use featheryone::root::{windows_entry, RestartableService, RootAction, WINDOWS_ENTRY};
use futures_util::StreamExt;
use serde_json::{json, Value};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath};

use crate::actions::{Actions, Progress};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

const CHILD_PATH: &str = "/usr/sbin:/usr/bin";

const PROGRAM_DEADLINE: Duration = Duration::from_secs(30);

const RESTART_DEADLINE: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
pub struct SystemActions {
    pub efibootmgr: PathBuf,

    pub system_bus: Option<String>,
}

impl Default for SystemActions {
    fn default() -> Self {
        Self {
            efibootmgr: PathBuf::from("/usr/bin/efibootmgr"),
            system_bus: None,
        }
    }
}

pub fn parse_efibootmgr(text: &str) -> Value {
    let mut current = Value::Null;
    let mut next = Value::Null;
    let mut timeout = Value::Null;
    let mut order = Vec::new();
    let mut entries = Vec::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("BootCurrent: ") {
            current = json!(value.trim());
        } else if let Some(value) = line.strip_prefix("BootNext: ") {
            next = json!(value.trim());
        } else if let Some(value) = line.strip_prefix("Timeout: ") {
            if let Some(seconds) = value.trim().strip_suffix("seconds") {
                if let Ok(seconds) = seconds.trim().parse::<u32>() {
                    timeout = json!(seconds);
                }
            }
        } else if let Some(value) = line.strip_prefix("BootOrder: ") {
            order = value
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| json!(id))
                .collect();
        } else if let Some(entry) = parse_boot_entry(line) {
            entries.push(entry);
        }
    }
    json!({
        "current": current,
        "next": next,
        "timeout": timeout,
        "order": order,
        "entries": entries,
    })
}

fn parse_boot_entry(line: &str) -> Option<Value> {
    let rest = line.strip_prefix("Boot")?;
    let mut id = String::new();
    let mut chars = rest.chars();
    for _ in 0..4 {
        let digit = chars.next()?;
        if !digit.is_ascii_hexdigit() {
            return None;
        }
        id.push(digit);
    }
    let rest = chars.as_str();
    let (active, rest) = match rest.strip_prefix('*') {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let rest = rest.strip_prefix(' ')?;
    let name = rest.split_once('\t').map_or(rest, |(name, _)| name);
    Some(json!({ "id": id, "name": name, "active": active }))
}

impl SystemActions {
    async fn boot_status(&self) -> Result<Value, String> {
        let output = run_checked(&self.efibootmgr, &[]).await?;
        Ok(parse_efibootmgr(&output))
    }

    async fn boot_next_windows(&self, progress: &Progress) -> Result<Value, String> {
        progress.send("boot", "looking for the Windows Boot Manager entry in UEFI");
        let output = run_checked(&self.efibootmgr, &[]).await?;
        let info = parse_efibootmgr(&output);
        let Some(id) = windows_entry(&info) else {
            return Err(format!("no '{WINDOWS_ENTRY}' entry in UEFI"));
        };
        progress.send("boot", &format!("writing BootNext to entry {id}"));
        run_checked(&self.efibootmgr, &["-q", "--bootnext", id]).await?;
        Ok(json!({ "next": id }))
    }

    async fn boot_clear_next(&self) -> Result<Value, String> {
        let _ = run_checked(&self.efibootmgr, &["-q", "--delete-bootnext"]).await;
        Ok(json!({ "next": null }))
    }

    async fn restart_service(&self, service: RestartableService) -> Result<Value, String> {
        let unit = service.unit();
        let conn = self.system_connection().await?;

        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(MANAGER)
            .member("JobRemoved")
            .path(MANAGER_PATH)
            .build()
            .map_err(|e| format!("subscribe to the job end: {e}"))?;
        let mut removed = MessageStream::for_match_rule(rule, &conn, None)
            .await
            .map_err(|e| format!("subscribe to the job end: {e}"))?;
        conn.call_method(Some(SYSTEMD), MANAGER_PATH, Some(MANAGER), "Subscribe", &())
            .await
            .map_err(|e| format!("systemd subscription: {e}"))?;
        let reply = conn
            .call_method(
                Some(SYSTEMD),
                MANAGER_PATH,
                Some(MANAGER),
                "RestartUnit",
                &(unit, "replace"),
            )
            .await
            .map_err(|e| format!("request the restart of {unit}: {e}"))?;
        let job: OwnedObjectPath = reply
            .body()
            .deserialize()
            .map_err(|e| format!("restart reply for {unit}: {e}"))?;
        let deadline = tokio::time::Instant::now() + RESTART_DEADLINE;
        loop {
            let message = match tokio::time::timeout_at(deadline, removed.next()).await {
                Err(_) => {
                    return Err(format!(
                        "{unit}: the restart did not finish within {} s",
                        RESTART_DEADLINE.as_secs()
                    ))
                }
                Ok(None) => {
                    return Err(format!(
                        "systemd went away in the middle of the restart of {unit}"
                    ))
                }
                Ok(Some(Err(e))) => return Err(format!("wait for the job end of {unit}: {e}")),
                Ok(Some(Ok(message))) => message,
            };
            let (_id, job_path, _unit, result): (u32, OwnedObjectPath, String, String) = message
                .body()
                .deserialize()
                .map_err(|e| format!("job end of {unit}: {e}"))?;
            if job_path == job {
                return match result.as_str() {
                    "done" => Ok(json!({ "unit": unit })),
                    result => Err(format!("{unit}: {result}")),
                };
            }
        }
    }

    async fn system_connection(&self) -> Result<Connection, String> {
        match &self.system_bus {
            Some(address) => {
                zbus::connection::Builder::address(address.as_str())
                    .build()
                    .await
            }
            None => Connection::system().await,
        }
        .map_err(|e| format!("no system D-Bus: {e}"))
    }
}

async fn run_program(program: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let child = tokio::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", CHILD_PATH)
        .env("LANG", "C")
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("run {}: {e}", program.display()))?;
    match tokio::time::timeout(PROGRAM_DEADLINE, child.wait_with_output()).await {
        Err(_) => Err(format!(
            "{} did not finish within {} s",
            program.display(),
            PROGRAM_DEADLINE.as_secs()
        )),
        Ok(Err(e)) => Err(format!("wait for {}: {e}", program.display())),
        Ok(Ok(output)) => Ok(output),
    }
}

async fn run_checked(program: &Path, args: &[&str]) -> Result<String, String> {
    let output = run_program(program, args).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("{} exited with {}", program.display(), output.status)
        } else {
            format!(
                "{} exited with {}: {}",
                program.display(),
                output.status,
                stderr
            )
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Actions for SystemActions {
    fn plan(&self, action: &RootAction) -> String {
        match action {
            RootAction::BootNextWindows => {
                "efibootmgr -q --bootnext <Windows Boot Manager entry>".to_owned()
            }
            RootAction::BootClearNext => "efibootmgr -q --delete-bootnext".to_owned(),
            RootAction::ServiceRestart { service } => {
                format!("systemctl restart {}", service.unit())
            }
            other => other.name().to_owned(),
        }
    }

    async fn run(&self, action: RootAction, progress: Progress) -> Result<Value, String> {
        match action {
            RootAction::BootStatus => self.boot_status().await,
            RootAction::BootNextWindows => self.boot_next_windows(&progress).await,
            RootAction::BootClearNext => self.boot_clear_next().await,
            RootAction::ServiceRestart { service } => self.restart_service(service).await,
            other => Err(format!(
                "action {} is not executable: the service answers it itself",
                other.name()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_the_real_output_shape() {
        let info = parse_efibootmgr(
            "BootCurrent: 0004\n\
             BootNext: 0001\n\
             Timeout: 1 seconds\n\
             BootOrder: 0004,0001,0002,0000\n\
             Boot0000* Ubuntu\tVenHw(99e275e7)\n\
             Boot0001* Windows Boot Manager\tHD(1,GPT)\n",
        );
        assert_eq!(info["current"], "0004");
        assert_eq!(info["next"], "0001");
        assert_eq!(info["timeout"], 1);
        assert_eq!(info["order"], json!(["0004", "0001", "0002", "0000"]));
        assert_eq!(info["entries"][0]["name"], "Ubuntu");
        assert_eq!(info["entries"][0]["active"], true);
        assert_eq!(windows_entry(&info), Some("0001"));
    }

    #[test]
    fn absent_fields_stay_null() {
        let info = parse_efibootmgr("Boot0001  Windows Boot Manager\tHD(1,GPT)\n");
        assert!(info["current"].is_null());
        assert!(info["next"].is_null());
        assert!(info["timeout"].is_null());
        assert_eq!(info["order"], json!([]));
        assert_eq!(
            info["entries"][0]["active"], false,
            "without the * it is not active"
        );
    }

    #[test]
    fn the_name_ends_at_the_first_tab() {
        let info = parse_efibootmgr("Boot0002* SteamOS\tVenHw(x)\tmais\n");
        assert_eq!(info["entries"][0]["name"], "SteamOS");
    }

    #[test]
    fn entry_without_tab_takes_the_rest_of_the_line() {
        let info = parse_efibootmgr("Boot000a* Fedora\n");
        assert_eq!(info["entries"][0]["id"], "000a");
        assert_eq!(info["entries"][0]["name"], "Fedora");
    }

    #[test]
    fn lines_without_four_hex_digits_are_not_entries() {
        let info = parse_efibootmgr(
            "BootCurrent: 0004\nBootOrder: 0004,0001\nBootTimeout: 30 seconds\nBoot0000* Ubuntu\n",
        );
        assert_eq!(info["entries"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn finds_only_the_windows_entry() {
        let info = parse_efibootmgr("Boot0000* Ubuntu\nBoot0002* Windows Boot Manager Live\n");
        assert_eq!(windows_entry(&info), Some("0002"));
        let no_windows = parse_efibootmgr("Boot0000* Ubuntu\n");
        assert_eq!(windows_entry(&no_windows), None);
    }
}
