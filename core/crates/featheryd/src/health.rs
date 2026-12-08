//! PC health inside the daemon: a round of the same checks as the `health` module, the report
//! and the legacy files in active mode, the notice by single cause with the 20 h window, and the
//! shadow comparison against the legacy `pc-health` (findings in `problems.json`, notice and
//! NTFS).

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use featheryone::log::{log, Priority};
use featheryone::notify::{Level as NoticeLevel, Notice};
use featheryone::shadow::Comparison;
use featheryone_health::env::Env;
use featheryone_health::state::HealthState;
use featheryone_health::{self as health, Level};
use featheryone_health::{compare, report, window};

use crate::{notify_service, Core};

/// The app name and title of the health notice, the same ones the legacy script uses.
pub const NOTICE_APP: &str = "PC Health";
/// The single cause of the notice, so the notifier does not repeat what the 20 h window
/// already controls.
const NOTICE_CAUSE: &str = "health";
/// How long to wait for the legacy script's notice after its round: within this, the notice
/// belongs to the round (the settling delay, like the one for status).
pub const NOTICE_WINDOW: Duration = Duration::from_secs(60);
/// The first round of the internal timer, 10 min after the session starts (the legacy
/// `OnStartupSec`).
pub const FIRST_ROUND: Duration = Duration::from_secs(10 * 60);
/// The internal timer interval, 6 h after the last round (the legacy `OnUnitActiveSec`).
pub const ROUND_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// What requested the round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The legacy `problems.json` changed: a shadow round, with the comparison of the findings
    /// and of the notice.
    ScriptRound,
    /// The `pc-health` link asked for it; `notify` is the legacy `--notify`.
    Cli { notify: bool },
    /// The internal timer (active mode), replacing the legacy `pc-health.timer`.
    Timer,
}

/// The round's notice decision, waiting for the notice the legacy script delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingNotice {
    /// `None` while the round has not decided; inside, the level of the notice the core would
    /// show (`None` is the quiet 20 h window).
    pub decision: Option<Option<NoticeLevel>>,
    /// The level of the notice the script showed, if it appeared within the window.
    pub seen: Option<NoticeLevel>,
}

impl PendingNotice {
    pub fn new() -> Self {
        Self {
            decision: None,
            seen: None,
        }
    }
}

/// The legacy `pc-health` `problems.json`, the file that triggers the shadow round.
pub fn script_problems() -> Option<PathBuf> {
    home().map(|home| home.join(".local/state/pc-health/problems.json"))
}

/// The legacy `state.json`, the seed of the notice window in shadow mode.
pub fn script_state() -> Option<PathBuf> {
    home().map(|home| home.join(".local/state/pc-health/state.json"))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The Hyprland request socket, if the session has an instance of it.
fn hyprland_socket() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(runtime)
            .join("hypr")
            .join(signature)
            .join(".socket.sock"),
    )
}

/// The sources for the round: the legacy paths, the buses the daemon already has and the root
/// service; the list of safe units comes from the manifest.
fn env_of(core: &Core, system_bus: Option<zbus::Connection>) -> Env {
    let home = home().unwrap_or_default();
    let mut env = Env::today(home, !core.shadow).with_dual_boot(&core.manifest.dual_boot);
    env.user_bus = core.bus.clone();
    env.system_bus = system_bus;
    env.hyprland = hyprland_socket();
    // `$FEATHERYONE_FSTAB` replaces the fstab the health check reads (only tests use it); the
    // root service always reads its own `/etc/fstab`.
    if let Some(fstab) = std::env::var_os("FEATHERYONE_FSTAB").filter(|v| !v.is_empty()) {
        env.fstab = PathBuf::from(fstab);
    }
    env.safe_restart = core.manifest.health.safe_restart.clone();
    env.journald_conf = vec![PathBuf::from(
        "/etc/systemd/journald.conf.d/10-tamanho.conf",
    )];
    env
}

/// Runs the health round and returns the report with the legacy exit code (1 if the worst level
/// is critical). In active mode it writes the legacy files; in shadow mode with the script
/// running, it compares the findings and leaves the notice decision waiting for the script's
/// notice.
pub async fn round(core: Rc<RefCell<Core>>, trigger: Trigger) -> (String, u8) {
    let system_bus = match zbus::Connection::system().await {
        Ok(bus) => Some(bus),
        Err(e) => {
            log(
                Priority::Warning,
                "health",
                "system-bus-unavailable",
                &format!("no system D-Bus in this round ({e})"),
            );
            None
        }
    };
    let env = env_of(&core.borrow(), system_bus);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let mut state = core.borrow().health.clone();
    let outcome = health::run(&env, &mut state).await;
    let texts = outcome.texts();
    let worst = outcome.worst();
    // The 20 h window decides the notice; the same key with an expired window needs the
    // notifier's memory cleared, otherwise the notifier swallows the re-delivery the window wants.
    let previous_key = state.last_key.clone();
    let decision = window::decide(&texts, &mut state, now);
    if decision.notify && previous_key.as_deref() == Some(decision.key.as_str()) {
        core.borrow_mut().notifier.resolved(NOTICE_CAUSE);
    }
    state.last_run = Some(now);
    state.last_problems = outcome.problems.clone();
    if let Err(e) = state.save(&core.borrow().state) {
        log(
            Priority::Warning,
            "health",
            "state-save-failed",
            &format!("could not save the health state: {e}"),
        );
    }
    core.borrow_mut().health = state;
    core.borrow_mut().health_last_round = Some(Instant::now());
    let header = report::header_of(&crate::shadow::now());
    let report_text = report::text(&outcome, &header);
    let active = !core.borrow().shadow;
    if active {
        write_today_files(&outcome, &report_text, now);
    }
    match trigger {
        Trigger::Cli { notify } => {
            if notify {
                if let Some(level) = worst {
                    submit_notice(&core, &texts, level).await;
                }
            }
        }
        Trigger::Timer => {
            if let Some(level) = worst {
                submit_notice(&core, &texts, level).await;
            }
        }
        Trigger::ScriptRound => script_round(&core, &outcome, decision, worst).await,
    }
    let exit = u8::from(worst == Some(Level::Critical));
    (report_text, exit)
}

/// The notice: the worst level, the problem texts and the single cause.
async fn submit_notice(core: &Rc<RefCell<Core>>, texts: &[&str], level: Level) {
    let notice = Notice {
        level: level.notice(),
        title: NOTICE_APP.to_owned(),
        body: format!("{}\n\nDetails and how to fix: pc-health", texts.join("\n")),
        app: NOTICE_APP.to_owned(),
        icon: None,
        cause: Some(NOTICE_CAUSE.to_owned()),
    };
    notify_service::submit(core, notice).await;
}

/// The legacy script ran: compares the findings with its own and leaves the notice decision
/// waiting for the notice it delivers.
async fn script_round(
    core: &Rc<RefCell<Core>>,
    outcome: &featheryone_health::Outcome,
    decision: window::Decision,
    worst: Option<Level>,
) {
    let comparison = match script_problems()
        .map(fs::read_to_string)
        .and_then(|read| read.ok())
    {
        Some(text) => match compare::script_side(&text) {
            Some(side) => compare::compare(&side, outcome),
            None => {
                log(
                    Priority::Warning,
                    "health",
                    "problems-json-unreadable",
                    "could not read the legacy problems.json",
                );
                Comparison::Undetermined("could not read the legacy problems.json".into())
            }
        },
        None => Comparison::Undetermined("the legacy problems.json is not readable".into()),
    };
    core.borrow_mut().record_comparison("health", comparison);
    // The notice decision enters the 60 s window opened by the event; the script's notice may
    // have arrived before the round finished.
    let decided = Some(decision.notify.then(|| worst.map(Level::notice)).flatten());
    let mut c = core.borrow_mut();
    let judged = match c.health_notice.as_mut() {
        Some(pending) => {
            pending.decision = decided;
            pending
                .seen
                .map(|seen| judge_notice(decided.flatten(), seen))
        }
        None => None,
    };
    if let Some(comparison) = judged {
        c.health_notice = None;
        c.record_comparison("health-notice", comparison);
    }
}

/// Judges the core's decision against the notice the legacy script delivered.
fn judge_notice(decision: Option<NoticeLevel>, seen: NoticeLevel) -> Comparison {
    match decision {
        Some(expected) if expected == seen => Comparison::Clean,
        Some(expected) => Comparison::Differs(format!(
            "the script notified {seen} and the core would notify {expected}"
        )),
        None => {
            Comparison::Differs("the script notified and the core's 20 h window said quiet".into())
        }
    }
}

/// The health notice seen on D-Bus or in the legacy script's queue.
pub fn notice_seen(core: &Rc<RefCell<Core>>, level: NoticeLevel) {
    let mut c = core.borrow_mut();
    let decided = c
        .health_notice
        .as_ref()
        .and_then(|pending| pending.decision);
    match (c.health_notice.is_some(), decided) {
        // The round is still running: the notice waits for its decision.
        (true, None) => {
            if let Some(pending) = c.health_notice.as_mut() {
                pending.seen = Some(level);
            }
        }
        (true, Some(decision)) => {
            let comparison = judge_notice(decision, level);
            c.health_notice = None;
            c.record_comparison("health-notice", comparison);
        }
        (false, _) => {
            c.record_comparison(
                "health-notice",
                Comparison::Differs(format!(
                    "health notice with no round to explain it ({level})"
                )),
            );
        }
    }
}

/// The notice window closed without a judgment: deciding to notify without the script's
/// notice is a divergence; both staying quiet records nothing.
pub fn notice_window_passed(core: &Rc<RefCell<Core>>) {
    let mut c = core.borrow_mut();
    if let Some(pending) = c.health_notice.take() {
        if let Some(Some(level)) = pending.decision {
            c.record_comparison(
                "health-notice",
                Comparison::Differs(format!(
                    "the core would notify {level} and the script did not"
                )),
            );
        }
    }
}

/// When the internal timer first wakes up: 10 min after start; if the last round recorded in
/// the state is more recent than that, 6 h after it (a round just before start is not
/// repeated).
pub fn first_round_delay(since_last_round: Option<f64>) -> Duration {
    match since_last_round {
        Some(since) if since >= 0.0 && since < ROUND_INTERVAL.as_secs_f64() => {
            (ROUND_INTERVAL - Duration::from_secs_f64(since)).max(FIRST_ROUND)
        }
        _ => FIRST_ROUND,
    }
}

/// In active mode, the legacy files at the legacy path: `relatorio.txt` written directly and
/// `problems.json` through an atomic swap, the way the legacy script writes them.
fn write_today_files(outcome: &featheryone_health::Outcome, report_text: &str, now: f64) {
    let Some(dir) = home().map(|home| home.join(".local/state/pc-health")) else {
        return;
    };
    let write = || -> io::Result<()> {
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("relatorio.txt"), format!("{report_text}\n"))?;
        let problems = report::problems_json(now, outcome)?;
        fs::write(dir.join("problems.tmp"), problems)?;
        fs::rename(dir.join("problems.tmp"), dir.join("problems.json"))?;
        Ok(())
    };
    if let Err(e) = write() {
        log(
            Priority::Warning,
            "health",
            "files-write-failed",
            &format!("could not write the legacy files: {e}"),
        );
    }
}

/// The health state as the daemon leaves it at startup: in shadow mode, the window is seeded
/// from the legacy `state.json`; in active mode the script is gone and there is no seed.
pub fn load_state(state: &featheryone::state::StateDir, shadow: bool) -> HealthState {
    let seed = if shadow { script_state() } else { None };
    HealthState::load(state, seed.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_round_is_ten_minutes_after_start() {
        assert_eq!(first_round_delay(None), FIRST_ROUND);
        assert_eq!(first_round_delay(Some(-1.0)), FIRST_ROUND);
        // A last round more than 6 h ago gets the usual 10 min.
        assert_eq!(
            first_round_delay(Some(ROUND_INTERVAL.as_secs_f64())),
            FIRST_ROUND
        );
    }

    #[test]
    fn a_recent_round_pushes_the_first_round_to_six_hours_after_it() {
        let since = 3600.0;
        assert_eq!(
            first_round_delay(Some(since)),
            ROUND_INTERVAL - Duration::from_secs(3600)
        );
        // A round from just now: the first one runs only 6 h later, not 10 min after start.
        assert_eq!(first_round_delay(Some(0.0)), ROUND_INTERVAL);
        // With little left of the 6 h, it never waits less than the 10 min after start.
        let almost = ROUND_INTERVAL.as_secs_f64() - 60.0;
        assert_eq!(first_round_delay(Some(almost)), FIRST_ROUND);
    }

    #[test]
    fn the_notice_judgment_compares_the_levels() {
        assert_eq!(
            judge_notice(Some(NoticeLevel::Critical), NoticeLevel::Critical),
            Comparison::Clean
        );
        assert!(matches!(
            judge_notice(Some(NoticeLevel::Error), NoticeLevel::Critical),
            Comparison::Differs(_)
        ));
        assert!(matches!(
            judge_notice(None, NoticeLevel::Warning),
            Comparison::Differs(_)
        ));
    }
}
