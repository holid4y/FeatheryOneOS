//! `feathery doctor`: what is fine, what is not and, for each problem, what to do about it.
//! The health part only reads the state the last round left behind, without running any check.
//! Exits with 0 when there are no problems and 1 otherwise.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use featheryone::protocol::{Reply, Request};
use featheryone_health::state::HealthState;

use super::client::{self, ClientError};

/// Where the root install puts the core binary.
const INSTALLED: &str = "/usr/local/libexec/featheryone/featheryd";
/// The root service configuration, as the install leaves it.
const ROOT_CONFIG: &str = "/etc/featheryone/root.toml";
/// The fix for everything that belongs to the root install.
const INSTALL_FIX: &str = "core/install.sh in your FeatheryOne clone";

/// Problems with a path that should belong to root only: owner other than root or write access
/// for group or others. `None` when it is right or when it does not exist.
fn path_problem(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let parts = root_only_problems(&meta);
    (!parts.is_empty()).then(|| format!("{}: {}", path.display(), parts.join("; ")))
}

/// What is wrong with a file that should belong to root only: owner and write access for group
/// or others. Empty means it is right.
fn root_only_problems(meta: &fs::Metadata) -> Vec<String> {
    let mut parts = Vec::new();
    if meta.uid() != 0 {
        parts.push(format!("owner is uid {}, not root", meta.uid()));
    }
    if meta.permissions().mode() & 0o022 != 0 {
        parts.push("writable by group or others".into());
    }
    parts
}

/// The binary installed at `binary` and its folder, as the root install should leave them:
/// owned by root, not writable by group or others: neither the session daemon nor the root
/// service runs anything the user can replace.
fn install_problems(binary: &Path) -> Vec<String> {
    [binary, binary.parent().unwrap_or(binary)]
        .into_iter()
        .filter_map(path_problem)
        .collect()
}

/// The root service configuration, as the install should leave it: it exists, is owned by root,
/// is not writable by group or others, and the authorized UID is that of whoever is checking.
fn root_config_problems(config: &Path, uid: u32) -> Vec<String> {
    let parsed = match featheryone_root::config::load(config) {
        // Read and format errors already carry the path and the line.
        Err(e) => return vec![e.to_string()],
        Ok(parsed) => parsed,
    };
    let mut parts = Vec::new();
    if let Ok(meta) = fs::metadata(config) {
        parts.extend(root_only_problems(&meta));
    }
    if parsed.uid != uid {
        parts.push(format!(
            "authorizes uid {}, not the {uid} of whoever ran the check",
            parsed.uid
        ));
    }
    (!parts.is_empty())
        .then(|| format!("{}: {}", config.display(), parts.join("; ")))
        .into_iter()
        .collect()
}

pub fn run() -> u8 {
    let mut problems = 0;
    let installed = Path::new(INSTALLED);
    let found = install_problems(installed);
    if !found.is_empty() {
        problems += found.len() as u8;
        for problem in &found {
            println!("error: {problem}");
        }
        println!("  how to fix: core/install.sh in your FeatheryOne clone");
    } else if installed.exists() {
        println!("ok: root binary at {}", installed.display());
    }
    let config = Path::new(ROOT_CONFIG);
    // SAFETY: getuid only reads the process UID and cannot fail.
    let found = root_config_problems(config, unsafe { libc::getuid() });
    if found.is_empty() {
        println!("ok: root config at {}", config.display());
    } else {
        problems += found.len() as u8;
        for problem in &found {
            println!("error: {problem}");
        }
        println!("  how to fix: {INSTALL_FIX}");
    }
    if super::root_cmd::answers_ping() {
        println!("ok: root service answers on the socket (stopped is normal: it starts when called and exits on its own when idle)");
    } else {
        problems += 1;
        println!("error: the root service did not answer the ping");
        println!("  how to fix: systemctl status featheryd-root.socket");
    }
    match client::request(Request::ManifestStatus) {
        Ok(Reply::ManifestStatus {
            path,
            loaded,
            error,
            launchers,
        }) => match error {
            Some(error) => {
                problems += 1;
                println!("error: manifest rejected: {error}");
                println!("  the previous one stays in effect; fix the file and save it again");
            }
            None if loaded => println!(
                "ok: manifest {} ({} launcher{})",
                path.display(),
                launchers.len(),
                if launchers.len() == 1 { "" } else { "s" }
            ),
            None => println!("ok: no manifest at {}; defaults apply", path.display()),
        },
        Ok(other) => {
            problems += 1;
            println!("error: unexpected response from featheryd: {other:?}");
        }
        Err(e @ (ClientError::NotRunning(_) | ClientError::NoRuntimeDir)) => {
            println!("error: {e}");
            println!("  how to fix: systemctl --user start featheryd.service");
            println!("  log: journalctl --user -u featheryd.service -b");
            return 1;
        }
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    }
    match client::request(Request::GameStatus) {
        Ok(Reply::Game { known: true, open }) => println!(
            "ok: game state: {}",
            if open { "game open" } else { "no game" }
        ),
        Ok(Reply::Game { known: false, .. }) => println!(
            "warning: no game state (no D-Bus or no unit): notifications do not wait for the game to close"
        ),
        Ok(other) => {
            problems += 1;
            println!("error: unexpected response from featheryd: {other:?}");
        }
        Err(e) => {
            problems += 1;
            println!("error: {e}");
        }
    }
    match health_state() {
        HealthRead::Fresh(state) => match state.last_run {
            Some(last) => {
                let ago = how_long(age_since(last));
                // The worst level is empty exactly when there is no problem.
                match state.worst() {
                    None => println!("ok: health: no problems in the last round ({ago} ago)"),
                    Some(worst) => {
                        println!(
                            "warning: health: worst level {} in the last round ({ago} ago)",
                            worst.as_str()
                        );
                        for problem in &state.last_problems {
                            problems += 1;
                            println!("  {}: {}", problem.level.as_str(), problem.text);
                            if !problem.fix.is_empty() {
                                println!("    how to fix: {}", problem.fix);
                            }
                        }
                    }
                }
            }
            None => println!(
                "warning: health: no round yet (the first one runs 10 min after the daemon starts)"
            ),
        },
        HealthRead::NeverRan => println!("warning: health: no round yet"),
        HealthRead::Unreadable(message) => {
            problems += 1;
            println!("error: health: {message}");
        }
    }
    match client::request(Request::IntegrityStatus) {
        Ok(Reply::IntegrityStatus {
            at,
            findings,
            failing,
        }) => {
            match (&at, findings.is_empty() && failing.is_empty()) {
                (Some(at), true) => {
                    println!("ok: daily integrity check at {at}, no findings")
                }
                (None, true) => println!("ok: daily integrity check has not run yet"),
                _ => {}
            }
            for finding in &findings {
                println!("warning: {}", finding.problem);
                println!("  how to fix: {}", finding.fix);
                println!("  cause: {}", finding.cause);
            }
            for rule in &failing {
                problems += 1;
                println!(
                    "error: rule {} fails to reapply ({} consecutive attempt(s))",
                    rule.cause, rule.consecutive
                );
                println!("  see the log: journalctl --user -u featheryd.service -b");
            }
        }
        Ok(other) => {
            problems += 1;
            println!("error: unexpected response from featheryd: {other:?}");
        }
        Err(e) => {
            problems += 1;
            println!("error: {e}");
        }
    }
    problems = problems.saturating_add(stream_problems());
    u8::from(problems > 0)
}

/// The stream audio bus: running, connected, the bus present, and every playing app linked the
/// way its decision says.
fn stream_problems() -> u8 {
    let (enabled, snapshot) = match client::request(Request::StreamStatus) {
        Ok(Reply::Stream {
            enabled, snapshot, ..
        }) => (enabled, snapshot),
        Ok(other) => {
            println!("error: unexpected response from featheryd: {other:?}");
            return 1;
        }
        Err(e) => {
            println!("error: stream: {e}");
            return 1;
        }
    };
    if !enabled {
        println!("ok: stream bus disabled in the manifest");
        return 0;
    }
    let Some(snapshot) = snapshot.filter(|s| s.connected) else {
        println!("error: stream bus has no connection to PipeWire");
        println!("  see the log: journalctl --user -u featheryd.service -b FEATHERY_MODULE=stream");
        return 1;
    };
    let Some(bus) = &snapshot.bus else {
        println!("error: the feathery_stream node does not exist in PipeWire");
        println!(
            "  how to fix: check ~/.config/pipewire/pipewire.conf.d/60-feathery-stream.conf and restart pipewire"
        );
        return 1;
    };
    if bus.inputs < 2 {
        println!("error: the stream bus has no inputs ({})", bus.inputs);
        return 1;
    }
    let wrong = snapshot.mismatches();
    for app in &wrong {
        println!(
            "error: stream: {} should {} and has {} links",
            app.app,
            if app.decision.include {
                "go to the bus"
            } else {
                "stay out"
            },
            app.links
        );
    }
    if wrong.is_empty() {
        let playing = snapshot.apps.iter().filter(|a| a.decision.include).count();
        println!(
            "ok: stream bus ready ({playing} app(s) going, {} out)",
            snapshot.apps.len() - playing
        );
    }
    if snapshot.errors > 0 {
        println!(
            "warning: PipeWire rejected {} bus request(s) in this session",
            snapshot.errors
        );
    }
    u8::try_from(wrong.len()).unwrap_or(u8::MAX)
}

/// What could be read from the health state.
#[derive(Debug)]
enum HealthRead {
    Fresh(HealthState),
    /// No `health.json`: no round has run yet, which is not a problem.
    NeverRan,
    Unreadable(String),
}

/// The state the last health round left behind (`health.json` in the daemon state directory).
fn health_state() -> HealthRead {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".local/state")));
    let Some(state) = state else {
        return HealthRead::Unreadable(
            "neither HOME nor XDG_STATE_HOME is set, cannot locate the state".into(),
        );
    };
    health_state_at(&state.join("featheryone/health.json"))
}

/// The read itself, split out so the test does not touch the process environment.
fn health_state_at(path: &Path) -> HealthRead {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HealthRead::NeverRan,
        Err(e) => HealthRead::Unreadable(format!("could not read {}: {e}", path.display())),
        Ok(text) => match serde_json::from_str(&text) {
            Ok(state) => HealthRead::Fresh(state),
            Err(e) => HealthRead::Unreadable(format!("could not read {}: {e}", path.display())),
        },
    }
}

/// How many seconds ago the last round ran.
fn age_since(last_run: f64) -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
        - last_run
}

/// How long ago, in a human-readable form.
fn how_long(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    if seconds < 60.0 {
        return "less than 1 min".into();
    }
    if seconds < 3600.0 {
        return format!("{} min", (seconds / 60.0).round() as u64);
    }
    if seconds < 86_400.0 {
        return format!("{} h", (seconds / 3600.0).round() as u64);
    }
    format!("{} days", (seconds / 86_400.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_binary_owned_by_the_test_user_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("featheryd");
        fs::write(&binary, b"binary").unwrap();
        let problems = install_problems(&binary);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems.iter().all(|p| p.contains("not root")),
            "{problems:?}"
        );
        assert!(
            problems[0].contains(&binary.display().to_string()),
            "{problems:?}"
        );
        assert!(
            problems[1].contains(&dir.path().display().to_string()),
            "{problems:?}"
        );
    }

    #[test]
    fn write_for_group_or_others_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("featheryd");
        fs::write(&binary, b"").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o775)).unwrap();
        let problems = install_problems(&binary);
        assert!(
            problems
                .iter()
                .any(|p| p.contains("writable by group or others")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_missing_install_has_no_problems() {
        let dir = tempfile::tempdir().unwrap();
        assert!(install_problems(&dir.path().join("missing/featheryd")).is_empty());
    }

    fn current_uid() -> u32 {
        unsafe { libc::getuid() }
    }

    #[test]
    fn a_root_config_owned_by_the_test_user_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("root.toml");
        let uid = current_uid();
        fs::write(&config, format!("user = \"me\"\nuid = {uid}\n")).unwrap();
        let problems = root_config_problems(&config, uid);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not root"), "{problems:?}");
        assert!(
            problems[0].contains(&config.display().to_string()),
            "{problems:?}"
        );
    }

    #[test]
    fn a_root_config_with_another_uid_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("root.toml");
        let uid = current_uid();
        fs::write(&config, format!("user = \"other\"\nuid = {}\n", uid + 1)).unwrap();
        let problems = root_config_problems(&config, uid);
        assert!(
            problems
                .iter()
                .any(|p| p.contains(&format!("not the {uid} of whoever ran the check"))),
            "{problems:?}"
        );
    }

    #[test]
    fn a_missing_root_config_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("root.toml");
        assert_eq!(
            root_config_problems(&config, 4242),
            vec![format!("{}: does not exist", config.display())]
        );
    }

    #[test]
    fn an_invalid_root_config_is_reported_with_its_line() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("root.toml");
        fs::write(&config, "user = \"me\"\nuid = 1000\ngid = 0\n").unwrap();
        let problems = root_config_problems(&config, 1000);
        assert!(
            problems
                .iter()
                .any(|p| p.contains(&format!("{}:3:", config.display()))),
            "{problems:?}"
        );
    }

    #[test]
    fn how_long_reads_in_minutes_hours_and_days() {
        assert_eq!(how_long(30.0), "less than 1 min");
        assert_eq!(how_long(120.0), "2 min");
        assert_eq!(how_long(7200.0), "2 h");
        assert_eq!(how_long(3.0 * 86_400.0), "3 days");
        // A clock that went backwards does not produce a negative number.
        assert_eq!(how_long(-5.0), "less than 1 min");
    }

    #[test]
    fn a_missing_health_state_is_never_ran() {
        let dir = tempfile::tempdir().unwrap();
        match health_state_at(&dir.path().join("health.json")) {
            HealthRead::NeverRan => {}
            other => panic!("expected NeverRan, got {other:?}"),
        }
    }

    #[test]
    fn a_fresh_health_state_reads_the_last_round() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("health.json");
        let state = HealthState {
            last_run: Some(1000.0),
            last_problems: vec![featheryone_health::Problem {
                level: featheryone_health::Level::Warning,
                text: "something".into(),
                fix: "do this".into(),
                kind: String::new(),
            }],
            ..HealthState::default()
        };
        fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        match health_state_at(&path) {
            HealthRead::Fresh(read) => {
                assert_eq!(read.last_run, Some(1000.0));
                assert_eq!(read.last_problems.len(), 1);
                assert_eq!(read.worst(), Some(featheryone_health::Level::Warning));
            }
            other => panic!("expected Fresh, got {other:?}"),
        }
    }
}
