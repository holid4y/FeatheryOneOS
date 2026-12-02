use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use featheryone::launch_env;
use featheryone::manifest::{Launcher, Manifest};
use featheryone::shadow::Comparison;

use crate::{hyprland::WindowOpened, Core};

const MAX_CHAIN: usize = 16;

pub fn compare_window(core: &Rc<RefCell<Core>>, window: &WindowOpened) {
    let Some(pid) = window.pid else { return };
    let found = {
        let core = core.borrow();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        compare_pid(&core.manifest, &home, pid)
    };
    let Some((name, comparison)) = found else {
        return;
    };
    let comparison = match comparison {
        Comparison::Differs(detail) => Comparison::Differs(format!("{name}: {detail}")),
        other => other,
    };
    core.borrow_mut().record_comparison("launcher", comparison);
}

fn compare_pid(manifest: &Manifest, home: &Path, pid: u32) -> Option<(String, Comparison)> {
    let programs: Vec<(&Launcher, PathBuf)> = manifest
        .launchers
        .iter()
        .filter_map(|l| {
            let program = launch_env::program(l, home)?;
            let canonical = fs::canonicalize(&program).ok()?;
            Some((l, canonical))
        })
        .collect();
    let mut pid = pid;
    for _ in 0..MAX_CHAIN {
        let running = programs_of(pid);
        if let Some((launcher, _)) = programs
            .iter()
            .find(|(_, program)| running.contains(program))
        {
            let environ = environ(pid)?;
            let expected = launch_env::expectations(manifest, launcher, home);
            return Some((
                launcher.name().to_owned(),
                launch_env::compare(&expected, &environ),
            ));
        }
        pid = parent_of(pid)?;
        if pid <= 1 {
            return None;
        }
    }
    None
}

fn programs_of(pid: u32) -> Vec<PathBuf> {
    let mut running = Vec::new();
    if let Ok(exe) = fs::canonicalize(format!("/proc/{pid}/exe")) {
        running.push(exe);
    }
    if let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) {
        running.extend(
            cmdline
                .split(|&b| b == 0)
                .take(2)
                .filter(|arg| !arg.is_empty())
                .filter_map(|arg| fs::canonicalize(Path::new(OsStr::from_bytes(arg))).ok()),
        );
    }
    running
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit_once(')')?.1;
    after.split_whitespace().nth(1)?.parse().ok()
}

fn environ(pid: u32) -> Option<BTreeMap<String, String>> {
    let raw = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let mut out = BTreeMap::new();
    for entry in raw.split(|&b| b == 0) {
        let text = String::from_utf8_lossy(entry);
        let Some((k, v)) = text.split_once('=') else {
            continue;
        };
        out.insert(k.to_owned(), v.to_owned());
    }
    Some(out)
}
