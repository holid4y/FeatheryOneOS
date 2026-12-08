//! `feathery integrity check|capture`: runs the rules by hand (each finding with the command
//! that fixes it, exit code by what was found) and captures the `.patch` files from the current
//! working-tree diff, the single set that `updates` applies on the stage.

use std::path::Path;

use featheryone::launch_env::find_in_path;
use featheryone::manifest::{self, Manifest, RuleKind};
use featheryone_integrity::capture;
use featheryone_integrity::daily;
use featheryone_integrity::rule::Paths;

pub fn run(args: &[String]) -> u8 {
    match args.first().map(String::as_str) {
        Some("check") => check(),
        Some("capture") => capture(),
        _ => {
            eprintln!("usage: feathery integrity check|capture");
            2
        }
    }
}

/// The CLI manifest; without one, the defaults apply (as in the daemon).
fn manifest() -> Result<Manifest, u8> {
    let path = super::launch_manifest_path();
    match manifest::load(&path) {
        Ok(manifest) => Ok(manifest),
        Err(featheryone::manifest::ManifestError::Missing { .. }) => Ok(Manifest::default()),
        Err(e) => {
            eprintln!("{e}");
            Err(2)
        }
    }
}

fn paths() -> Result<Paths, u8> {
    Paths::from_env().ok_or_else(|| {
        eprintln!("feathery integrity: HOME is not set");
        2
    })
}

/// The manual check: `rpm -V` over the manifest list and every rule, read-only. Each finding
/// comes with the command that fixes it; exits with 1 when anything is found.
fn check() -> u8 {
    let (Ok(manifest), Ok(paths)) = (manifest(), paths()) else {
        return 2;
    };
    let rpm = find_in_path(Path::new("rpm"));
    let findings = daily::check(&manifest.integrity, &paths, rpm.as_deref());
    if findings.is_empty() {
        println!("integrity: all good");
        return 0;
    }
    for finding in &findings {
        println!("finding: {}", finding.problem);
        println!("  how to fix: {}", finding.fix);
        println!("  cause: {}", finding.cause);
    }
    1
}

/// The capture: one `.patch` per patch rule, regenerated from the current diff (`git diff HEAD
/// --full-index`) and written over the previous one in a single step.
fn capture() -> u8 {
    let (Ok(manifest), Ok(paths)) = (manifest(), paths()) else {
        return 2;
    };
    let mut captured = 0;
    let mut failed = 0;
    for spanned in &manifest.integrity.rules {
        let Some(kind) = spanned.get_ref().kind() else {
            continue;
        };
        let RuleKind::Patch(rule) = kind else {
            continue;
        };
        match capture::patch(rule, &paths) {
            Ok(()) => {
                println!("captured {}", rule.patch.display());
                captured += 1;
            }
            Err(e) => {
                eprintln!("{e}");
                failed += 1;
            }
        }
    }
    if captured == 0 && failed == 0 {
        println!("integrity capture: no patch rule in the manifest");
    }
    u8::from(failed > 0)
}
