use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use featheryone::log::{log_with, Priority};

const MODULE: &str = "root";

const WANT: &str = "LastLoggedInSession=hyprland.desktop";

const GREETER_STATE: &str = "var/lib/plasmalogin/.local/state/plasma-login-greeterstaterc";

const STATE_MODE: u32 = 0o600;

type Step = fn(&Path, bool) -> Result<String, String>;

const STEPS: &[(&str, Step)] = &[("login.default-session", default_session)];

pub fn run_boot(root: &Path, shadow: bool) -> Vec<(String, Result<String, String>)> {
    run_steps(STEPS, root, shadow)
}

fn run_steps(
    steps: &[(&str, Step)],
    root: &Path,
    shadow: bool,
) -> Vec<(String, Result<String, String>)> {
    steps
        .iter()
        .map(|(name, step)| {
            let outcome = step(root, shadow);
            let text = match &outcome {
                Ok(text) => text.clone(),
                Err(error) => error.clone(),
            };
            let (priority, event) = match &outcome {
                Ok(_) if shadow => (Priority::Info, "boot.step-shadow"),
                Ok(_) => (Priority::Info, "boot.step-done"),
                Err(_) => (Priority::Warning, "boot.step-failed"),
            };
            log_with(priority, MODULE, event, &format!("{name}: {text}"), &[]);
            ((*name).to_owned(), outcome)
        })
        .collect()
}

fn default_session(root: &Path, shadow: bool) -> Result<String, String> {
    let state = greeter_state(root);
    let text = match fs::read_to_string(&state) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok("no greeter session file: nothing to do".into())
        }
        Err(e) => return Err(format!("read {}: {e}", state.display())),
    };
    if text.lines().any(|line| line == WANT) {
        return Ok("the preselected session is already Hyprland".into());
    }
    if shadow {
        return Ok("shadow: would write LastLoggedInSession=hyprland.desktop".into());
    }
    write_state(&state, &replace_sessions(&text))?;
    Ok("preselected session set to Hyprland".into())
}

fn greeter_state(root: &Path) -> PathBuf {
    root.join(GREETER_STATE)
}

fn replace_sessions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.starts_with("LastLoggedInSession=") {
            out.push_str(WANT);
            if line.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

fn write_state(state: &Path, content: &str) -> Result<(), String> {
    let meta =
        fs::metadata(state).map_err(|e| format!("read the owner of {}: {e}", state.display()))?;
    let name = match state.file_name() {
        Some(name) => name.to_string_lossy(),
        None => return Err(format!("no file name in path {}", state.display())),
    };
    let dir = state
        .parent()
        .ok_or_else(|| format!("no directory in path {}", state.display()))?;
    let temp = dir.join(format!(".{name}.featheryone"));
    let outcome = write_temp(&temp, content, meta.uid(), meta.gid()).and_then(|()| {
        fs::rename(&temp, state).map_err(|e| format!("swap {}: {e}", state.display()))
    });
    if outcome.is_err() {
        let _ = fs::remove_file(&temp);
    }
    outcome
}

fn write_temp(temp: &Path, content: &str, uid: u32, gid: u32) -> Result<(), String> {
    let mut file = File::create(temp).map_err(|e| format!("create {}: {e}", temp.display()))?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("write {}: {e}", temp.display()))?;
    file.set_permissions(fs::Permissions::from_mode(STATE_MODE))
        .map_err(|e| format!("change the mode of {}: {e}", temp.display()))?;

    if unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } != 0 {
        return Err(format!(
            "change the owner of {}: {}",
            temp.display(),
            io::Error::last_os_error()
        ));
    }
    file.sync_all()
        .map_err(|e| format!("sync {}: {e}", temp.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fails_always(_root: &Path, _shadow: bool) -> Result<String, String> {
        Err("failure on purpose".into())
    }

    fn does_nothing(_root: &Path, _shadow: bool) -> Result<String, String> {
        Ok("nada".into())
    }

    #[test]
    fn a_failing_step_does_not_stop_the_next() {
        let steps: &[(&str, Step)] = &[("que-falha", fails_always), ("que-passa", does_nothing)];
        let results = run_steps(steps, Path::new("/"), false);
        assert_eq!(results.len(), 2);
        assert!(results[0].1.is_err());
        assert_eq!(results[1].1, Ok("nada".into()));
    }

    #[test]
    fn replace_sessions_keeps_the_shape_of_the_file() {
        let text = "[Greeter]\nLastLoggedInSession=plasma.desktop\nTheme=breeze\n";
        assert_eq!(
            replace_sessions(text),
            "[Greeter]\nLastLoggedInSession=hyprland.desktop\nTheme=breeze\n"
        );
        assert_eq!(
            replace_sessions("LastLoggedInSession=plasma.desktop"),
            "LastLoggedInSession=hyprland.desktop"
        );
    }
}
