//! The patch rule: one `.patch` per file in a clone under HOME, verified with
//! `git apply --check -R` (an applied patch is reversible) and reapplied with
//! `git apply --3way`. Git still does the work: patching is not reimplemented in Rust.

use std::io;
use std::process::Command;

use featheryone::launch_env::expand;
use featheryone::manifest::PatchRule;

use crate::rule::{IntegrityError, Paths, Verdict};

/// Checks the patch without changing anything: applied and reversible is the desired state.
pub fn verify(r: &PatchRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let (repo, patch) = resolved(r, &paths.home);
    if !repo.is_dir() {
        return Ok(Verdict::OutOfScope(format!(
            "the clone {} does not exist (out of scope)",
            r.repo.display()
        )));
    }
    match std::fs::metadata(&patch) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Verdict::OutOfScope(format!(
                "the patch {} does not exist (out of scope; run feathery integrity capture)",
                patch.display()
            )));
        }
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "inspect the patch".into(),
                path: patch,
                source: e,
            })
        }
    }
    let out = Command::new(&paths.git)
        .arg("-C")
        .arg(&repo)
        .args(["apply", "--check", "-R"])
        .arg(&patch)
        .output()
        .map_err(IntegrityError::io("run git", &paths.git))?;
    if out.status.success() {
        Ok(Verdict::Met)
    } else {
        Ok(Verdict::Deviates {
            problem: format!(
                "{} missing the patch from {}",
                r.files.join(", "),
                patch.display()
            ),
            plan: format!("apply {} with git apply --3way", patch.display()),
        })
    }
}

/// The clone and the patch resolved under HOME.
pub fn resolved(r: &PatchRule, home: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    (expand(&r.repo, home), expand(&r.patch, home))
}

/// Reapplies the patch with `git apply --3way`, as the `desktop-auto-update` script does
/// when staging.
pub fn reapply(r: &PatchRule, paths: &Paths) -> Result<(), IntegrityError> {
    let (repo, patch) = resolved(r, &paths.home);
    let out = Command::new(&paths.git)
        .arg("-C")
        .arg(&repo)
        .args(["apply", "--3way"])
        .arg(&patch)
        .output()
        .map_err(IntegrityError::io("run git", &paths.git))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(IntegrityError::Failed {
            what: format!(
                "git apply --3way rejected {}: {}",
                patch.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        })
    }
}
