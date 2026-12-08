//! The executor: fixes drift in the file-based kinds (`symlink`, `file`, `cdm`, `inject`,
//! `prune`) and verifies again at the end. Every action is idempotent: applying it twice leaves
//! the tree in the same state, so a race between reading and reapplying (the app writing in
//! the middle) never turns into a loop: one attempt per event, and the check afterwards decides.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::Path;

use featheryone::launch_env::expand;
use featheryone::manifest::{CdmRule, FileRule, InjectRule, RuleKind, SymlinkRule};
use featheryone::python_json;

use crate::patch;
use crate::prune;
use crate::rule::{self, IntegrityError, Paths, Verdict};

/// Reapplies the rule that drifted and verifies again: the verdict after the action.
pub fn fix(kind: RuleKind<'_>, paths: &Paths) -> Result<Verdict, IntegrityError> {
    reapply(kind, paths)?;
    rule::verify(kind, paths)
}

/// Fixes the drift without verifying; callers usually want `fix`, which verifies.
pub fn reapply(kind: RuleKind<'_>, paths: &Paths) -> Result<(), IntegrityError> {
    match kind {
        RuleKind::Symlink(r) => symlink_rule(r, paths),
        RuleKind::Patch(r) => patch::reapply(r, paths),
        RuleKind::File(r) => file_rule(r, paths),
        RuleKind::Cdm(r) => cdm_rule(r, paths),
        RuleKind::Inject(r) => inject_rule(r, paths),
        RuleKind::Prune => prune::apply(&paths.wireplumber()).map(|_| ()),
        // The theme and the reload act on events (the generator and the shell restart); their
        // verdict is never a drift, so there is nothing to reapply here.
        RuleKind::Theme(_) | RuleKind::ReloadIcons => Ok(()),
    }
}

/// The equivalent of `ln -sfn`: whatever is at the path goes away and the exact symlink goes in.
fn symlink_rule(r: &SymlinkRule, paths: &Paths) -> Result<(), IntegrityError> {
    let path = expand(&r.path, &paths.home);
    let target = expand(&r.target, &paths.home);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_dir() => {
            return Err(IntegrityError::Failed {
                what: format!(
                    "the symlink path {} is a directory; refusing to create a symlink inside it",
                    path.display()
                ),
            })
        }
        Ok(_) => fs::remove_file(&path).map_err(IntegrityError::io("remove the old one", &path))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "inspect the path".into(),
                path,
                source: e,
            })
        }
    }
    symlink(&target, &path).map_err(IntegrityError::io("create the symlink", &path))
}

/// The canonical copy at the destination, creating its directory if that vanished too.
fn file_rule(r: &FileRule, paths: &Paths) -> Result<(), IntegrityError> {
    let source = expand(&r.source, &paths.home);
    let destination = expand(&r.destination, &paths.home);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(IntegrityError::io(
            "create the destination directory",
            parent,
        ))?;
    }
    // The shell reads the destination while it may be rewritten: copy next to it, then rename.
    let partial = destination.with_extension("feathery-partial");
    fs::copy(&source, &partial).map_err(IntegrityError::io("copy", &source))?;
    fs::rename(&partial, &destination).map_err(|e| {
        let _ = fs::remove_file(&partial);
        IntegrityError::io("replace", &destination)(e)
    })
}

/// The main profile's CDM copied into the app profile, with the pointer file Chromium reads.
fn cdm_rule(r: &CdmRule, paths: &Paths) -> Result<(), IntegrityError> {
    let main = expand(&r.main, &paths.home);
    let profile = expand(&r.profile, &paths.home);
    let Some(version) = rule::newest_version(&main)? else {
        // Drift is only reported while the source exists; losing it midway is a real error.
        return Err(IntegrityError::Failed {
            what: format!(
                "the main CDM {} disappeared during reapplication",
                main.display()
            ),
        });
    };
    let root = profile.join("WidevineCdm");
    fs::create_dir_all(&root).map_err(IntegrityError::io("create", &root))?;
    let source = main.join(&version);
    copy_dir(&source, &root.join(&version))?;
    let pointer = format!(
        "{{\"Path\":{}}}",
        python_json::string(&root.join(&version).to_string_lossy(), false)
    );
    let file = root.join("latest-component-updated-widevine-cdm");
    fs::write(&file, pointer).map_err(IntegrityError::io("write the pointer", &file))?;
    Ok(())
}

/// The equivalent of `cp -a`: the whole directory, recursively.
fn copy_dir(from: &Path, to: &Path) -> Result<(), IntegrityError> {
    fs::create_dir_all(to).map_err(IntegrityError::io("create", to))?;
    let entries = fs::read_dir(from).map_err(IntegrityError::io("read", from))?;
    for entry in entries {
        let entry = entry.map_err(IntegrityError::io("read", from))?;
        let path = entry.path();
        let dest = to.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(IntegrityError::io("read", &path))?;
        if kind.is_symlink() {
            let target =
                fs::read_link(&path).map_err(IntegrityError::io("read the symlink", &path))?;
            match fs::remove_file(&dest) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(IntegrityError::io("replace", &dest)(e)),
            }
            symlink(&target, &dest).map_err(IntegrityError::io("create the symlink", &dest))?;
        } else if kind.is_dir() {
            copy_dir(&path, &dest)?;
        } else {
            fs::copy(&path, &dest).map_err(IntegrityError::io("copy", &path))?;
        }
    }
    Ok(())
}

/// The loader in place of the original (which moves to `_app.asar`), in every `app-*/resources`.
fn inject_rule(r: &InjectRule, paths: &Paths) -> Result<(), IntegrityError> {
    let loader = expand(&r.loader, &paths.home);
    let watch = expand(&r.watch, &paths.home);
    let loader_bytes = fs::read(&loader).map_err(IntegrityError::io("read the loader", &loader))?;
    for res in rule::inject_targets(&watch)? {
        let asar = res.join("app.asar");
        let injected = match fs::metadata(&asar) {
            Ok(meta) if meta.is_file() => {
                meta.len() < rule::LOADER_MAX
                    && rule::contains_marker(
                        &fs::read(&asar).map_err(IntegrityError::io("read app.asar", &asar))?,
                        &r.marker,
                    )
            }
            _ => false,
        };
        if injected {
            continue;
        }
        // The original (if any) moves to `_app.asar`, like `mv -f`: a backup from a previous
        // version is stale and gets overwritten.
        if fs::symlink_metadata(&asar).is_ok() {
            let backup = res.join("_app.asar");
            fs::rename(&asar, &backup)
                .map_err(IntegrityError::io("back up the original", &asar))?;
        }
        fs::write(&asar, &loader_bytes).map_err(IntegrityError::io("install the loader", &asar))?;
    }
    Ok(())
}
