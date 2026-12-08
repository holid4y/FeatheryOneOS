//! Pure verification of the integrity rules: each kind answers whether the state matches what
//! the manifest wants, without changing anything. Decision and action are kept apart: in
//! shadow mode only the decision exists, and the executor (active mode) builds on it.

use std::io;
use std::path::{Path, PathBuf};

use featheryone::launch_env::expand;
use featheryone::manifest::{CdmRule, FileRule, InjectRule, RuleKind, SymlinkRule, ThemeRule};

use crate::prune;

#[derive(Debug, thiserror::Error)]
pub enum IntegrityError {
    #[error("{what} {}: {source}", path.display())]
    Io {
        what: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The operation failed for a reason other than I/O (git rejected the patch, the
    /// generator failed, nothing to capture).
    #[error("{what}")]
    Failed { what: String },
}

impl IntegrityError {
    pub(crate) fn io(what: impl Into<String>, path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        let what = what.into();
        move |source| Self::Io {
            what,
            path: path.to_owned(),
            source,
        }
    }
}

/// What the verification of a rule found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Exactly as the manifest wants.
    Met,
    /// The rule's gate does not hold (Millennium uninstalled, loader missing, theme missing):
    /// not a drift, not an error, and no on-screen notification.
    OutOfScope(String),
    /// Drift: the problem and what reapplication would do (the plan).
    Deviates { problem: String, plan: String },
}

/// The paths the rules use: HOME (for `~/...`), the state directory and the external tools,
/// by absolute path as the specification requires.
#[derive(Debug, Clone)]
pub struct Paths {
    pub home: PathBuf,
    pub state: PathBuf,
    /// The git that applies and checks the patches.
    pub git: PathBuf,
}

impl Paths {
    /// The default paths for the given HOME.
    pub fn for_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let state = home.join(".local/state");
        Self {
            home,
            state,
            git: PathBuf::from("/usr/bin/git"),
        }
    }

    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)?;
        let state = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        Some(Self {
            home,
            state,
            git: PathBuf::from("/usr/bin/git"),
        })
    }

    /// WirePlumber's saved state, where the prune works.
    pub fn wireplumber(&self) -> PathBuf {
        self.state.join("wireplumber")
    }
}

/// Checks a rule without changing anything.
pub fn verify(kind: RuleKind<'_>, paths: &Paths) -> Result<Verdict, IntegrityError> {
    match kind {
        RuleKind::Symlink(r) => verify_symlink(r, paths),
        RuleKind::Patch(r) => crate::patch::verify(r, paths),
        RuleKind::File(r) => verify_file(r, paths),
        RuleKind::Cdm(r) => verify_cdm(r, paths),
        RuleKind::Inject(r) => verify_inject(r, paths),
        RuleKind::Theme(r) => verify_theme(r, paths),
        // The reload is an event action (the icon index changed); there is no state to check.
        RuleKind::ReloadIcons => Ok(Verdict::Met),
        RuleKind::Prune => prune::verify(&paths.wireplumber()),
    }
}

fn verify_symlink(r: &SymlinkRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let path = expand(&r.path, &paths.home);
    let target = expand(&r.target, &paths.home);
    if let Some(requires) = &r.requires {
        let gate = expand(requires, &paths.home);
        if !gate.exists() {
            return Ok(Verdict::OutOfScope(format!(
                "{} does not exist (out of scope)",
                requires.display()
            )));
        }
    }
    // The runtime directory does not exist (Steam not installed): the existing script does
    // nothing either.
    let Some(parent) = path.parent() else {
        return Ok(Verdict::OutOfScope(format!(
            "{} has no parent directory",
            path.display()
        )));
    };
    if !parent.exists() {
        return Ok(Verdict::OutOfScope(format!(
            "{} does not exist (out of scope)",
            parent.display()
        )));
    }
    let plan = format!("point {} at {}", path.display(), target.display());
    match std::fs::read_link(&path) {
        Ok(actual) if actual == target => Ok(Verdict::Met),
        Ok(actual) => Ok(Verdict::Deviates {
            problem: format!(
                "{} points to {}, not to {}",
                path.display(),
                actual.display(),
                target.display()
            ),
            plan,
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Verdict::Deviates {
            problem: format!("{} does not exist", path.display()),
            plan,
        }),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(Verdict::Deviates {
            problem: format!("{} is not a symlink", path.display()),
            plan,
        }),
        Err(e) => Err(IntegrityError::Io {
            what: "read the symlink".into(),
            path,
            source: e,
        }),
    }
}

/// The maximum size of an injected asar: the loader is tiny, the original is huge.
pub(crate) const LOADER_MAX: u64 = 10_000;

fn verify_inject(r: &InjectRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let loader = expand(&r.loader, &paths.home);
    match std::fs::metadata(&loader) {
        // Like the script's `[ -s LOADER ]`: it exists and is not empty.
        Ok(meta) if meta.is_file() && meta.len() > 0 => {}
        Ok(_) => {
            return Ok(Verdict::OutOfScope(format!(
                "the loader {} is empty (out of scope)",
                loader.display()
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Verdict::OutOfScope(format!(
                "the loader {} does not exist (out of scope)",
                loader.display()
            )))
        }
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "inspect the loader".into(),
                path: loader,
                source: e,
            })
        }
    }
    let watch = expand(&r.watch, &paths.home);
    let targets = inject_targets(&watch)?;
    let mut problems: Vec<String> = Vec::new();
    let mut plans: Vec<String> = Vec::new();
    for res in targets {
        let asar = res.join("app.asar");
        let meta = match std::fs::metadata(&asar) {
            Ok(meta) if meta.is_file() => meta,
            _ => {
                // A flaw in the existing script: a missing app.asar was skipped forever. Here it
                // counts as drift.
                problems.push(format!("{} has no app.asar", res.display()));
                plans.push(format!("install the loader in {}", asar.display()));
                continue;
            }
        };
        let injected = meta.len() < LOADER_MAX
            && contains_marker(
                &std::fs::read(&asar).map_err(IntegrityError::io("read app.asar", &asar))?,
                &r.marker,
            );
        if !injected {
            problems.push(format!("{} is not the loader", asar.display()));
            plans.push(format!(
                "back up the original to {} and install the loader in {}",
                res.join("_app.asar").display(),
                asar.display()
            ));
        }
    }
    if problems.is_empty() {
        Ok(Verdict::Met)
    } else {
        Ok(Verdict::Deviates {
            problem: problems.join("; "),
            plan: plans.join("; "),
        })
    }
}

/// The `app-*/resources` directories inside the watched directory, in name order.
pub(crate) fn inject_targets(watch: &Path) -> Result<Vec<PathBuf>, IntegrityError> {
    let entries = match std::fs::read_dir(watch) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "open the watched directory".into(),
                path: watch.to_owned(),
                source: e,
            })
        }
    };
    let mut names: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(IntegrityError::io("read the watched directory", watch))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("app-") {
            names.push((name.to_owned(), entry.path()));
        }
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|(_, dir)| dir.join("resources"))
        .filter(|res| res.is_dir())
        .collect())
}

/// The marker in the contents, like the script's `grep -qa`; an empty marker always matches.
pub(crate) fn contains_marker(bytes: &[u8], marker: &str) -> bool {
    if marker.is_empty() {
        return true;
    }
    bytes.windows(marker.len()).any(|w| w == marker.as_bytes())
}

/// The newest CDM version: the newest of the `[0-9]*` directories in the main profile, like
/// the script's `sort -V | tail -n1`.
fn verify_cdm(r: &CdmRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let main = expand(&r.main, &paths.home);
    let profile = expand(&r.profile, &paths.home);
    let Some(version) = newest_version(&main)? else {
        return Ok(Verdict::OutOfScope(format!(
            "{} has no CDM versions (out of scope)",
            r.main.display()
        )));
    };
    let lib = profile
        .join("WidevineCdm")
        .join(&version)
        .join("_platform_specific/linux_x64/libwidevinecdm.so");
    if lib.is_file() {
        return Ok(Verdict::Met);
    }
    Ok(Verdict::Deviates {
        problem: format!(
            "the profile {} is missing CDM {}",
            profile.display(),
            version
        ),
        plan: format!(
            "copy {} into the profile and point latest-component-updated-widevine-cdm at it",
            main.join(&version).display()
        ),
    })
}

/// The newest version directory that starts with a digit, in `sort -V` order.
pub(crate) fn newest_version(main: &Path) -> Result<Option<String>, IntegrityError> {
    let entries = match std::fs::read_dir(main) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "open the main CDM".into(),
                path: main.to_owned(),
                source: e,
            })
        }
    };
    let mut newest: Option<String> = None;
    for entry in entries {
        let entry = entry.map_err(IntegrityError::io("read the main CDM", main))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        if !entry.path().is_dir() {
            continue;
        }
        if newest
            .as_deref()
            .is_none_or(|current| version_cmp(name, current) == std::cmp::Ordering::Greater)
        {
            newest = Some(name.to_owned());
        }
    }
    Ok(newest)
}

/// The `sort -V` order: segment by segment, numbers compare numerically and the rest by byte.
fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let runs = |s: &str| {
        s.chars()
            .fold(Vec::new(), |mut runs: Vec<(bool, String)>, c| {
                let digit = c.is_ascii_digit();
                match runs.last_mut() {
                    Some((is_digit, text)) if *is_digit == digit => text.push(c),
                    _ => runs.push((digit, c.to_string())),
                }
                runs
            })
    };
    let (left, right) = (runs(a), runs(b));
    for ((da, ta), (db, tb)) in left.iter().zip(right.iter()) {
        let order = match (da, db) {
            (true, true) => match (ta.parse::<u64>(), tb.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                _ => ta.cmp(tb),
            },
            _ => ta.cmp(tb),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

fn verify_file(r: &FileRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let source = expand(&r.source, &paths.home);
    let destination = expand(&r.destination, &paths.home);
    let want = match std::fs::read(&source) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Verdict::OutOfScope(format!(
                "the canonical copy {} does not exist (out of scope)",
                source.display()
            )))
        }
        Err(e) => {
            return Err(IntegrityError::Io {
                what: "read the canonical copy".into(),
                path: source,
                source: e,
            })
        }
    };
    let plan = format!("copy {} to {}", source.display(), destination.display());
    match std::fs::read(&destination) {
        Ok(have) if have == want => Ok(Verdict::Met),
        Ok(_) => Ok(Verdict::Deviates {
            problem: format!(
                "{} differs from the canonical copy {}",
                destination.display(),
                source.display()
            ),
            plan,
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Verdict::Deviates {
            problem: format!("{} does not exist", destination.display()),
            plan,
        }),
        Err(e) => Err(IntegrityError::Io {
            what: "read the destination".into(),
            path: destination,
            source: e,
        }),
    }
}

/// The 6 original theme files that the existing `.path` unit watches.
const THEME_ORIGINALS: [&str; 6] = [
    "skin.json",
    "css/steam.css",
    "css/shared.css",
    "css/webkit.css",
    "css/plugins.css",
    "css/bigpicture.css",
];

/// The theme's original files, for the daemon to watch (the same ones as the existing `.path`
/// unit).
pub fn theme_originals() -> &'static [&'static str; 6] {
    &THEME_ORIGINALS
}

/// The 7 outputs of the Glass Dusk generator that shadow mode checks for existence after the
/// existing unit runs; content parity is covered by the `palette` test bench.
const THEME_OUTPUTS: [&str; 7] = [
    "css/caelestia-palette.css",
    "css/caelestia/css/steam.css",
    "css/caelestia/css/shared.css",
    "css/caelestia/css/plugins.css",
    "css/caelestia/css/bigpicture.css",
    "css/webkit-caelestia.css",
    "css/caelestia-scheme.json",
];

/// The theme generator's outputs, for shadow mode to check for existence.
pub fn theme_outputs() -> &'static [&'static str; 7] {
    &THEME_OUTPUTS
}

fn verify_theme(r: &ThemeRule, paths: &Paths) -> Result<Verdict, IntegrityError> {
    let theme = expand(&r.theme, &paths.home);
    if !theme.is_dir() {
        return Ok(Verdict::OutOfScope(format!(
            "the theme {} does not exist (out of scope)",
            r.theme.display()
        )));
    }
    for file in THEME_ORIGINALS {
        if !theme.join(file).is_file() {
            return Ok(Verdict::OutOfScope(format!(
                "the theme has no {file} (out of scope)"
            )));
        }
    }
    // The generated content belongs to `palette`: only the gate and the originals count here.
    Ok(Verdict::Met)
}
