//! Capturing the `.patch` files: the desired content comes from the working tree (the live
//! system is the source of truth), one `.patch` per file, as the single set that `updates`
//! applies when preparing a new Caelestia version. Capture never runs on its own: the CLI
//! calls it.

use std::fs;
use std::process::Command;

use featheryone::manifest::PatchRule;

use crate::patch;
use crate::rule::{IntegrityError, Paths};

/// Regenerates the rule's `.patch` from the diff of the clone's working tree.
pub fn patch(r: &PatchRule, paths: &Paths) -> Result<(), IntegrityError> {
    let (repo, patch_path) = patch::resolved(r, &paths.home);
    if !repo.is_dir() {
        return Err(IntegrityError::Failed {
            what: format!("the clone {} does not exist", r.repo.display()),
        });
    }
    // `--full-index`: full blob hashes, identical in any clone with the same content (the
    // default abbreviation depends on the repo size) and what `git apply --3way` prefers.
    let mut cmd = Command::new(&paths.git);
    cmd.arg("-C")
        .arg(&repo)
        .args(["diff", "HEAD", "--full-index", "--"]);
    for file in &r.files {
        cmd.arg(file);
    }
    let out = cmd
        .output()
        .map_err(IntegrityError::io("run git", &paths.git))?;
    if !out.status.success() {
        return Err(IntegrityError::Failed {
            what: format!(
                "git diff HEAD em {}: {}",
                r.repo.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        });
    }
    if out.stdout.is_empty() {
        return Err(IntegrityError::Failed {
            what: format!(
                "the working tree of {} matches HEAD: nothing to capture",
                r.files.join(", ")
            ),
        });
    }
    if let Some(parent) = patch_path.parent() {
        fs::create_dir_all(parent)
            .map_err(IntegrityError::io("create the patches directory", parent))?;
    }
    // Atomic write: anyone reading the `.patch` never sees it half-written.
    let tmp = patch_path.with_extension("capturing");
    fs::write(&tmp, &out.stdout).map_err(IntegrityError::io("write the patch", &tmp))?;
    fs::rename(&tmp, &patch_path).map_err(IntegrityError::io("replace the patch", &patch_path))?;
    Ok(())
}
