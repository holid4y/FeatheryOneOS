//! Wiring of the integrity rules into the daemon: each rule watches its files through inotify
//! (the file's directory, filtered by name, so atomic writes do not break the watch) and an
//! event wakes only the rule that owns that path. In active mode a deviation is reapplied
//! right away, subject to the retry policy and with a notice when hooks are put back; in
//! shadow mode, only the comparison of the pieces that have no legacy unit (those with a unit
//! wait for it to finish before comparing).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use featheryone::launch_env::{expand, find_in_path};
use featheryone::log::{log, Priority};
use featheryone::manifest::{Manifest, RuleKind};
use featheryone::notify::{Level, Notice};
use featheryone_integrity::daily;
use featheryone_integrity::reload;
use featheryone_integrity::rule::{Paths, Verdict};
use featheryone_integrity::{apply, patch, prune, rule, shadow};
use tokio::time::sleep;

use crate::watch::FileWatch;
use crate::{notify_service, Core, DaemonError};

/// Settling time for the icon reload: a dnf burst rewrites the index several times (the same
/// 20 s the legacy unit used).
pub const RELOAD_SETTLE: Duration = Duration::from_secs(20);
/// The wait between lock and game checks: the same as the legacy piece.
const RELOAD_POLL: Duration = Duration::from_secs(30);
/// Between killing and restarting Caelestia (the same 1 s as the legacy script).
const RELOAD_GAP: Duration = Duration::from_secs(1);

/// The rule watcher: each watch token is the rule's position in the manifest, and reloading
/// the manifest rearms the whole watcher.
pub struct Watch(FileWatch<u32>);

impl Watch {
    /// Builds the watcher for the manifest rules. A file or directory that does not exist yet
    /// is left out (out of scope); the login check and the daily check cover it until it
    /// shows up.
    pub fn new(manifest: &Manifest, paths: &Paths) -> Result<Self, DaemonError> {
        let mut watch = FileWatch::new()?;
        for (index, spanned) in manifest.integrity.rules.iter().enumerate() {
            let Some(kind) = spanned.get_ref().kind() else {
                continue;
            };
            for watched in watched_paths(kind, paths) {
                let (path, added) = match watched {
                    Watched::File(file) => {
                        let added = watch.add(&file, index as u32);
                        (file, added)
                    }
                    Watched::Dir(dir) => {
                        let added = watch.add_dir(&dir, index as u32);
                        (dir, added)
                    }
                };
                if let Err(e) = added {
                    log(
                        Priority::Info,
                        "integrity",
                        "watch.skipped",
                        &format!("{} is not watched: {e}", path.display()),
                    );
                }
            }
        }
        Ok(Self(watch))
    }

    pub async fn next(&mut self) -> std::io::Result<u32> {
        self.0.next().await
    }
}

/// Saves the retry bookkeeping; a failed write only costs the history, so it is logged.
fn save_attempts(core: &Core) {
    if let Err(e) = core
        .state
        .save(crate::integrity_daily::STATE, &core.integrity_daily)
    {
        log(
            Priority::Warning,
            "integrity",
            "state.save-failed",
            &format!("attempts not saved: {e}"),
        );
    }
}

/// A path that wakes a rule: the file (filtered by name in its directory) or the whole
/// directory.
enum Watched {
    File(PathBuf),
    Dir(PathBuf),
}

/// The watched paths of each rule (the same ones as the legacy `.path` units).
fn watched_paths(kind: RuleKind<'_>, paths: &Paths) -> Vec<Watched> {
    let home = &paths.home;
    match kind {
        RuleKind::Symlink(r) => vec![Watched::File(expand(&r.path, home))],
        RuleKind::Patch(r) => {
            let (repo, _) = patch::resolved(r, home);
            r.files
                .iter()
                .map(|file| Watched::File(repo.join(file)))
                .collect()
        }
        RuleKind::File(r) => vec![
            Watched::File(expand(&r.source, home)),
            Watched::File(expand(&r.destination, home)),
        ],
        RuleKind::Cdm(r) => vec![
            Watched::Dir(expand(&r.main, home)),
            Watched::Dir(expand(&r.profile, home).join("WidevineCdm")),
        ],
        // The legacy trigger watches the whole profile directory, which changes every second
        // while Discord is open; the check is cheap and idempotent.
        RuleKind::Inject(r) => vec![Watched::Dir(expand(&r.watch, home))],
        RuleKind::Theme(r) => rule::theme_originals()
            .iter()
            .map(|file| Watched::File(expand(&r.theme, home).join(file)))
            .collect(),
        RuleKind::ReloadIcons => reload::caches(home)
            .into_iter()
            .map(Watched::File)
            .collect(),
        // The saved state only changes while WirePlumber is stopped (it writes on exit).
        RuleKind::Prune => prune::watched(paths)
            .into_iter()
            .map(Watched::File)
            .collect(),
    }
}

/// Arms the watcher for the rules of the `core`'s current manifest; without inotify, it warns
/// and carries on without the events (the login and daily checks still cover it).
pub fn arm(core: &Rc<RefCell<Core>>, paths: &Paths) -> Option<Watch> {
    let manifest = std::cell::Ref::map(core.borrow(), |core| &core.manifest);
    match Watch::new(&manifest, paths) {
        Ok(watch) => Some(watch),
        Err(e) => {
            log(
                Priority::Warning,
                "integrity",
                "watch.unavailable",
                &format!("not watching the rule files: {e}"),
            );
            None
        }
    }
}

/// Whether the rule at position `token` is the icon reload (the 20 s settling belongs to the
/// main loop, restarted on every index event).
pub fn is_reload_rule(core: &Rc<RefCell<Core>>, token: u32) -> bool {
    let core = core.borrow();
    let Some(spanned) = core.manifest.integrity.rules.get(token as usize) else {
        return false;
    };
    matches!(spanned.get_ref().kind(), Some(RuleKind::ReloadIcons))
}

/// The sweep at startup and on manifest reload, in active mode: checks every rule and
/// reapplies deviations, covering whatever happened while the daemon was down (the WirePlumber
/// cleanup comes along at startup, before it reads the state).
pub async fn sweep(core: Rc<RefCell<Core>>) {
    let count = core.borrow().manifest.integrity.rules.len();
    for token in 0..u32::try_from(count).unwrap_or(0) {
        if is_reload_rule(&core, token) {
            // The reload is an event action: there is no state to sweep.
            continue;
        }
        on_event(&core, token).await;
    }
}

/// An event for a watched file of the rule at position `token`.
pub async fn on_event(core: &Rc<RefCell<Core>>, token: u32) {
    let Some(rule) = rule_copy(core, token) else {
        return;
    };
    let Some(paths) = Paths::from_env() else {
        return;
    };
    let kind = rule.kind();
    let verdict = rule::verify(kind, &paths);
    if core.borrow().shadow {
        shadow_event(core, kind, &paths, verdict);
        return;
    }
    match verdict {
        Ok(Verdict::Deviates { problem, .. }) => {
            reapply(core, kind, &paths, &problem).await;
        }
        Ok(Verdict::OutOfScope(why)) => {
            log(Priority::Info, "integrity", "event.out-of-scope", &why);
        }
        Ok(Verdict::Met) => {}
        Err(e) => {
            log(
                Priority::Warning,
                "integrity",
                "event.verify-failed",
                &e.to_string(),
            );
        }
    }
}

/// In shadow mode an event does not act: pieces with no legacy unit (patches, the Nexus page,
/// widevine) record the post-event state as a comparison; those with a unit wait for it to
/// finish.
fn shadow_event(
    core: &Rc<RefCell<Core>>,
    kind: RuleKind<'_>,
    paths: &Paths,
    verdict: Result<Verdict, featheryone_integrity::rule::IntegrityError>,
) {
    let Ok(Verdict::Deviates { .. }) = verdict else {
        return;
    };
    match kind {
        RuleKind::Patch(_) | RuleKind::File(_) | RuleKind::Cdm(_) => {
            let comparison = shadow::lone_comparison(kind, paths);
            core.borrow_mut().record_comparison("integrity", comparison);
        }
        _ => log(
            Priority::Info,
            "integrity",
            "event.shadow",
            "deviation seen in shadow mode: the legacy unit compares when it finishes",
        ),
    }
}

/// Reapplication under the retry policy: at most one attempt per hour per rule, retried on the
/// next event or at the daily check; the verification runs again afterwards; hooks that were
/// put back notify as they did before (info level, Steam app); a rule that had nothing to do
/// does not notify.
async fn reapply(core: &Rc<RefCell<Core>>, kind: RuleKind<'_>, paths: &Paths, problem: &str) {
    let now = crate::integrity_daily::unix_now();
    let key = daily::rule_cause(kind);
    let allowed = {
        let mut core = core.borrow_mut();
        core.integrity_daily
            .attempts
            .entry(key.clone())
            .or_default()
            .allows(now)
    };
    if !allowed {
        log(
            Priority::Info,
            "integrity",
            "reapply.throttled",
            &format!(
                "{key}: attempted less than an hour ago; the next one comes on the next event"
            ),
        );
        return;
    }
    match apply::fix(kind, paths) {
        Ok(Verdict::Met) => {
            {
                let mut core = core.borrow_mut();
                core.integrity_daily
                    .attempts
                    .entry(key.clone())
                    .or_default()
                    .succeeded(now);
                save_attempts(&core);
            }
            log(
                Priority::Info,
                "integrity",
                "reapply.done",
                &format!("{key}: reapplied and verified"),
            );
            if let RuleKind::Symlink(_) = kind {
                notify_service::submit(
                    core,
                    Notice {
                        level: Level::Info,
                        title: "Millennium".into(),
                        body: "Hooks restored after a Steam update. Reopen Steam to bring the theme back.".into(),
                        app: "Steam".into(),
                        icon: Some("steam".into()),
                        cause: Some("integrity.millennium-hooks".into()),
                    },
                )
                .await;
            }
        }
        Ok(_) => {
            failure(
                core,
                kind,
                now,
                problem,
                "reapplying did not bring the rule back in line",
            )
            .await;
        }
        Err(e) => failure(core, kind, now, problem, &e.to_string()).await,
    }
}

/// A failure that is logged and notified: warning level, cause `integrity.<rule>`; three in a
/// row escalate to error (and the rule stays failing in the doctor until it verifies clean).
async fn failure(core: &Rc<RefCell<Core>>, kind: RuleKind<'_>, now: u64, problem: &str, why: &str) {
    let key = daily::rule_cause(kind);
    let (consecutive, failing) = {
        let mut core = core.borrow_mut();
        let attempts = core
            .integrity_daily
            .attempts
            .entry(key.clone())
            .or_default();
        attempts.failed(now);
        let state = (attempts.consecutive, attempts.is_failing());
        save_attempts(&core);
        state
    };
    log(
        Priority::Warning,
        "integrity",
        "reapply.failed",
        &format!("{key}: {problem}; {why} ({consecutive} consecutive failure(s))"),
    );
    let level = if failing {
        Level::Error
    } else {
        Level::Warning
    };
    let app = core.borrow().manifest.notify.app.clone();
    notify_service::submit(
        core,
        Notice {
            level,
            title: "Integrity".into(),
            body: format!("{problem} ({why})"),
            app,
            icon: None,
            cause: Some(key),
        },
    )
    .await;
}

/// The shell reload itself, after settling: waits for the screen to unlock and the game to
/// close (the same wait as the legacy piece, polling every 30 s), kills Caelestia, waits 1 s and
/// restarts it through Hyprland so the shell inherits the session environment.
pub async fn reload_shell(core: Rc<RefCell<Core>>) {
    let Some(caelestia) = find_in_path(Path::new("caelestia")) else {
        log(
            Priority::Warning,
            "integrity",
            "reload.no-caelestia",
            "no caelestia CLI in PATH: icons reload the next time the shell starts",
        );
        core.borrow_mut().reload_running = false;
        return;
    };
    let shell = reload::Shell { caelestia };
    loop {
        let locked = shell.is_locked().unwrap_or(false);
        let game = core.borrow().game == Some(true);
        if !locked && !game {
            break;
        }
        sleep(RELOAD_POLL).await;
    }
    shell.kill();
    sleep(RELOAD_GAP).await;
    match hyprland_socket() {
        Some(socket) => match reload::restart(&socket) {
            Ok(()) => log(
                Priority::Info,
                "integrity",
                "reload.done",
                "Caelestia restarted to reload the icons",
            ),
            Err(e) => log(
                Priority::Warning,
                "integrity",
                "reload.failed",
                &format!("the restart was not dispatched: {e}"),
            ),
        },
        None => log(
            Priority::Warning,
            "integrity",
            "reload.no-hyprland",
            "no Hyprland in the environment: icons reload the next time the shell starts",
        ),
    }
    core.borrow_mut().reload_running = false;
}

/// Hyprland's request socket (`$XDG_RUNTIME_DIR/hypr/<signature>/.socket.sock`).
fn hyprland_socket() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(
        PathBuf::from(runtime)
            .join("hypr")
            .join(signature)
            .join(".socket.sock"),
    )
}

/// A copy of the rule at position `token`, outside the manifest borrow: the work is async and
/// the manifest may be reloaded in the middle.
fn rule_copy(core: &Rc<RefCell<Core>>, token: u32) -> Option<OwnedRule> {
    let core = core.borrow();
    let spanned = core.manifest.integrity.rules.get(token as usize)?;
    let rule = spanned.get_ref();
    Some(match rule.kind()? {
        RuleKind::Symlink(r) => OwnedRule::Symlink(r.clone()),
        RuleKind::Patch(r) => OwnedRule::Patch(r.clone()),
        RuleKind::File(r) => OwnedRule::File(r.clone()),
        RuleKind::Cdm(r) => OwnedRule::Cdm(r.clone()),
        RuleKind::Inject(r) => OwnedRule::Inject(r.clone()),
        RuleKind::Theme(r) => OwnedRule::Theme(r.clone()),
        RuleKind::ReloadIcons => OwnedRule::ReloadIcons,
        RuleKind::Prune => OwnedRule::Prune,
    })
}

/// The copied rule, so work can proceed without borrowing the manifest.
enum OwnedRule {
    Symlink(featheryone::manifest::SymlinkRule),
    Patch(featheryone::manifest::PatchRule),
    File(featheryone::manifest::FileRule),
    Cdm(featheryone::manifest::CdmRule),
    Inject(featheryone::manifest::InjectRule),
    Theme(featheryone::manifest::ThemeRule),
    ReloadIcons,
    Prune,
}

impl OwnedRule {
    fn kind(&self) -> RuleKind<'_> {
        match self {
            Self::Symlink(r) => RuleKind::Symlink(r),
            Self::Patch(r) => RuleKind::Patch(r),
            Self::File(r) => RuleKind::File(r),
            Self::Cdm(r) => RuleKind::Cdm(r),
            Self::Inject(r) => RuleKind::Inject(r),
            Self::Theme(r) => RuleKind::Theme(r),
            Self::ReloadIcons => RuleKind::ReloadIcons,
            Self::Prune => RuleKind::Prune,
        }
    }
}
