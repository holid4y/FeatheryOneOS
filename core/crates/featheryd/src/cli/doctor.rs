use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use featheryone::protocol::{Reply, Request};

use super::client::{self, ClientError};

const INSTALLED: &str = "/usr/local/libexec/featheryone/featheryd";

const ROOT_CONFIG: &str = "/etc/featheryone/root.toml";

const INSTALL_FIX: &str = "core/install.sh in your FeatheryOneOS clone";

fn path_problem(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let parts = root_only_problems(&meta);
    (!parts.is_empty()).then(|| format!("{}: {}", path.display(), parts.join("; ")))
}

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

fn install_problems(binary: &Path) -> Vec<String> {
    [binary, binary.parent().unwrap_or(binary)]
        .into_iter()
        .filter_map(path_problem)
        .collect()
}

fn root_config_problems(config: &Path, uid: u32) -> Vec<String> {
    let parsed = match featheryone_root::config::load(config) {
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
        println!("  how to fix: {INSTALL_FIX}");
    } else if installed.exists() {
        println!("ok: root binary at {}", installed.display());
    }
    let config = Path::new(ROOT_CONFIG);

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
                println!("  the previous one stays in effect; fix the file and save again");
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
    u8::from(problems > 0)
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
        fs::write(&binary, b"binario").unwrap();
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
        assert!(install_problems(&dir.path().join("nada/featheryd")).is_empty());
    }

    fn current_uid() -> u32 {
        unsafe { libc::getuid() }
    }

    #[test]
    fn a_root_config_owned_by_the_test_user_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("root.toml");
        let uid = current_uid();
        fs::write(&config, format!("user = \"eu\"\nuid = {uid}\n")).unwrap();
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
        fs::write(&config, format!("user = \"outro\"\nuid = {}\n", uid + 1)).unwrap();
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
        fs::write(&config, "user = \"eu\"\nuid = 1000\ngid = 0\n").unwrap();
        let problems = root_config_problems(&config, 1000);
        assert!(
            problems
                .iter()
                .any(|p| p.contains(&format!("{}:3:", config.display()))),
            "{problems:?}"
        );
    }
}
