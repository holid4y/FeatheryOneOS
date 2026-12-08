//! The daily integrity check inside the daemon: it runs at startup (catching up on the days
//! the daemon was not running) and every 24 h, sleeping in between. It only reads and warns:
//! fixing is up to the owning module. Findings are kept in the state for the doctor; in shadow
//! mode the warning goes no further than the log.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use featheryone::launch_env::find_in_path;
use featheryone::log::{log, Priority};
use featheryone::notify::{Level, Notice};
use featheryone::state::StateDir;
use featheryone_integrity::daily::{self, DailyState};
use featheryone_integrity::rule::Paths;
use tokio::time::sleep;

use crate::{notify_service, Core};

/// The state name in the `StateDir`.
pub const STATE: &str = "integrity-daily";

/// Loads the check state; if it is unreadable, starts over and logs a warning.
pub fn load(state: &StateDir) -> DailyState {
    state.load(STATE).unwrap_or_else(|e| {
        log(
            Priority::Warning,
            "integrity",
            "daily.unreadable",
            &format!("daily check state unreadable, starting over: {e}"),
        );
        DailyState::default()
    })
}

/// The check's clock: nothing else wakes up until it is due. The scheduler tracks its own last
/// run (even when the check does not run for lack of HOME): without that, the next deadline
/// would always be now and the loop would spin.
pub async fn daily_loop(core: Rc<RefCell<Core>>) {
    let mut last = core.borrow().integrity_daily.last;
    loop {
        let delay = daily::delay_until_due(last, unix_now());
        sleep(delay).await;
        run(&core).await;
        last = Some(unix_now());
    }
}

/// The daily check: `rpm -V` over the manifest list plus every rule, read-only. Findings go into
/// the state (the doctor reads it between checks) and each one becomes a notification.
pub async fn run(core: &Rc<RefCell<Core>>) {
    let Some(paths) = Paths::from_env() else {
        log(
            Priority::Warning,
            "integrity",
            "daily.no-home",
            "no HOME in the environment: daily check skipped",
        );
        return;
    };
    let rpm = find_in_path(Path::new("rpm"));
    let findings = {
        let core = core.borrow();
        daily::check(&core.manifest.integrity, &paths, rpm.as_deref())
    };
    let now = SystemTime::now();
    let app = core.borrow().manifest.notify.app.clone();
    {
        let mut core = core.borrow_mut();
        core.integrity_daily.last = Some(unix_of(now));
        core.integrity_daily.findings = findings.clone();
        if let Err(e) = core.state.save(STATE, &core.integrity_daily) {
            log(
                Priority::Warning,
                "integrity",
                "daily.save-failed",
                &format!("could not save the check state: {e}"),
            );
        }
    }
    log(
        Priority::Info,
        "integrity",
        "daily.done",
        &format!("daily check: {} finding(s)", findings.len()),
    );
    // Only system findings become notifications (nobody else owns `rpm -V`): a home rule
    // drift is already reported when the rule is reapplied, and the doctor lists every finding.
    for finding in findings
        .iter()
        .filter(|f| f.cause.starts_with("integrity.rpm."))
    {
        notify_service::submit(
            core,
            Notice {
                level: Level::Warning,
                title: "Integrity".into(),
                body: finding.problem.clone(),
                app: app.clone(),
                icon: None,
                cause: Some(finding.cause.clone()),
            },
        )
        .await;
    }
}

/// The local time of the last check, for the doctor; `None` if it never ran.
pub fn at_of(last: Option<u64>) -> Option<String> {
    last.map(|secs| featheryone::status::local_naive(UNIX_EPOCH + Duration::from_secs(secs)))
}

/// Current Unix time in seconds.
pub fn unix_now() -> u64 {
    unix_of(SystemTime::now())
}

fn unix_of(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0)
}
