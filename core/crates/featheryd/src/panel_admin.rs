//! What the panel's admin actions actually do. The closed list lives in
//! `featheryone_panel::admin`; here each id becomes a known command (nothing coming from the
//! network reaches a shell) or a request to the root service.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use featheryone::root::{NtfsVolume, RestartableService, RootAction};
use featheryone_health::root_client::Root;
use featheryone_panel::actions::{ActionError, WindowAction};
use featheryone_panel::admin::{self, AdminAction, Window};
use tokio::process::Command;

const TIMEOUT: Duration = Duration::from_secs(15);
/// Size cap for the system journal when vacuuming.
const JOURNAL_MIB: u32 = 500;

pub struct Admin {
    pub hyprctl: PathBuf,
    pub qs: PathBuf,
    pub systemctl: PathBuf,
    pub root: Root,
    /// The shared HDD from the manifest (`[dual_boot] hdd`), used by the NTFS repair.
    pub hdd: Option<PathBuf>,
}

/// What a catalog id runs (program and arguments), for the session actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Hyprctl(Vec<String>),
    Qs(Vec<&'static str>),
    Systemctl(Vec<&'static str>),
    /// The daemon's own binary under another argv[0] (`workspace-cycle`).
    Tool(&'static str),
    Root(RootAction),
}

/// An `hl.dispatch(hl.dsp.exec_cmd(...))`: Hyprland launches the command in its own group, so
/// the new process (shell, wallpaper) does not die with featheryd if it restarts.
fn hypr_exec(command: &str) -> Plan {
    Plan::Hyprctl(vec![
        "eval".into(),
        format!(
            "hl.dispatch(hl.dsp.exec_cmd({}))",
            featheryone::python_json::string(command, true)
        ),
    ])
}

pub fn plan(id: &str, hdd: Option<&PathBuf>) -> Result<Plan, ActionError> {
    let restart = |service| Ok(Plan::Root(RootAction::ServiceRestart { service }));
    match id {
        "lock" => Ok(Plan::Qs(vec!["ipc", "call", "lock", "lock"])),
        "gamemode" => Ok(Plan::Qs(vec!["ipc", "call", "gameMode", "toggle"])),
        "dpms-off" => Ok(Plan::Hyprctl(vec![
            "eval".into(),
            "hl.dispatch(hl.dsp.dpms({action=\"off\"}))".into(),
        ])),
        "hypr-reload" => Ok(Plan::Hyprctl(vec!["reload".into()])),
        "workspace-next" => Ok(Plan::Tool("workspace-cycle")),
        "restart-shell" => Ok(hypr_exec("caelestia shell -r")),
        "restart-wallpaper" => Ok(hypr_exec(
            "pkill -x waywallen; sleep 1; exec ~/.local/bin/waywallen-start",
        )),
        "restart-audio" => Ok(Plan::Systemctl(vec![
            "--user",
            "--no-block",
            "restart",
            "pipewire.service",
            "pipewire-pulse.service",
            "wireplumber.service",
        ])),
        "restart-link" => Ok(Plan::Systemctl(vec![
            "--user",
            "--no-block",
            "restart",
            "featheryone-link.service",
        ])),
        "restart-bluetooth" => restart(RestartableService::Bluetooth),
        "restart-network" => restart(RestartableService::Rede),
        "restart-tailscale" => restart(RestartableService::Tailscale),
        "journal-vacuum" => Ok(Plan::Root(RootAction::JournalVacuum {
            size_mib: JOURNAL_MIB,
        })),
        "hdd-fix" => {
            let hdd = hdd.ok_or_else(|| {
                ActionError::new(
                    409,
                    "no-hdd",
                    "The manifest does not say which disk is the HDD.",
                )
            })?;
            let volume = NtfsVolume::try_from(hdd.clone())
                .map_err(|e| ActionError::new(409, "no-hdd", e))?;
            Ok(Plan::Root(RootAction::DiskNtfsFix { volume }))
        }
        _ => Err(ActionError::not_found(
            "unknown-action",
            "That action does not exist.",
        )),
    }
}

impl Admin {
    pub async fn run(&self, action: &AdminAction) -> Result<(), ActionError> {
        match plan(action.id, self.hdd.as_ref())? {
            Plan::Hyprctl(args) => self.command(&self.hyprctl, &args).await,
            Plan::Qs(args) => {
                let mut full = vec!["-c".to_owned(), "caelestia".to_owned()];
                full.extend(args.iter().map(|a| (*a).to_owned()));
                self.command(&self.qs, &full).await
            }
            Plan::Systemctl(args) => {
                let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
                self.command(&self.systemctl, &args).await
            }
            Plan::Tool(name) => {
                let exe = std::env::current_exe().map_err(|e| {
                    ActionError::failed(format!("Could not find the daemon's own executable: {e}"))
                })?;
                let mut cmd = Command::new(exe);
                cmd.arg0(name);
                self.finish(cmd).await
            }
            Plan::Root(action) => self
                .root
                .ask(&action)
                .await
                .map(|_| ())
                .map_err(|e| ActionError::failed(format!("The root service refused: {e}"))),
        }
    }

    async fn command(&self, program: &PathBuf, args: &[String]) -> Result<(), ActionError> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        self.finish(cmd).await
    }

    async fn finish(&self, mut cmd: Command) -> Result<(), ActionError> {
        let status = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status();
        let status = tokio::time::timeout(TIMEOUT, status)
            .await
            .map_err(|_| ActionError::failed("The action did not finish in time."))?
            .map_err(|e| ActionError::failed(format!("Could not run the action: {e}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(ActionError::failed("The action finished with an error."))
        }
    }

    pub async fn windows(&self) -> Vec<Window> {
        let output = Command::new(&self.hyprctl)
            .args(["-j", "clients"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(TIMEOUT, output).await {
            Ok(Ok(out)) if out.status.success() => serde_json::from_slice(&out.stdout)
                .map(|v| admin::windows(&v))
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Only acts on a window that is in the list right now: a stale or made-up address never
    /// reaches the dispatcher (there, a selector that matches nothing acts on the active window).
    pub async fn window(&self, address: &str, action: WindowAction) -> Result<(), ActionError> {
        let Some(window) = self
            .windows()
            .await
            .into_iter()
            .find(|w| w.address == address)
        else {
            return Err(ActionError::not_found(
                "no-window",
                "That window has already closed.",
            ));
        };
        match action {
            WindowAction::Close => {
                let lua = format!(
                    "hl.dispatch(hl.dsp.window.close({{window={}}}))",
                    featheryone::python_json::string(&format!("address:{}", window.address), true)
                );
                self.command(&self.hyprctl, &["eval".to_owned(), lua]).await
            }
            WindowAction::Kill => {
                let pid = i32::try_from(window.pid)
                    .ok()
                    .filter(|p| *p > 1)
                    .ok_or_else(|| ActionError::failed("The window has no known process."))?;
                // SAFETY: kill only sends a signal to a pid just read from Hyprland.
                if unsafe { libc::kill(pid, libc::SIGKILL) } == 0 {
                    Ok(())
                } else {
                    Err(ActionError::failed(format!(
                        "The signal was not delivered: {}",
                        std::io::Error::last_os_error()
                    )))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_id_has_a_plan() {
        let hdd = PathBuf::from("/run/media/x/HDD");
        for action in admin::CATALOG {
            assert!(
                plan(action.id, Some(&hdd)).is_ok(),
                "{} has no plan",
                action.id
            );
        }
    }

    #[test]
    fn root_actions_go_to_the_root_service_and_session_ones_do_not() {
        let hdd = PathBuf::from("/run/media/x/HDD");
        for action in admin::CATALOG {
            let is_root = matches!(plan(action.id, Some(&hdd)).unwrap(), Plan::Root(_));
            assert_eq!(is_root, action.runs == admin::Runs::Root, "{}", action.id);
        }
    }

    #[test]
    fn hdd_fix_without_the_manifest_hdd_is_refused() {
        assert_eq!(plan("hdd-fix", None).unwrap_err().status, 409);
        assert_eq!(plan("x", None).unwrap_err().status, 404);
    }

    #[test]
    fn exec_commands_are_quoted_for_lua() {
        let Plan::Hyprctl(args) = hypr_exec("a \"b\"") else {
            panic!("not a hyprctl plan");
        };
        assert_eq!(args[1], r#"hl.dispatch(hl.dsp.exec_cmd("a \"b\""))"#);
    }
}
