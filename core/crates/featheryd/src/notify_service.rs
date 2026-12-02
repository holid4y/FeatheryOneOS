use std::cell::RefCell;
use std::rc::Rc;

use featheryone::log::{log, Priority};
use featheryone::notify::{self, Notice, Outcome};
use featheryone::protocol::{NotifyOutcome, Reply};

use crate::Core;

pub async fn submit(core: &Rc<RefCell<Core>>, notice: Notice) -> Reply {
    let (outcome, shadow) = {
        let mut c = core.borrow_mut();
        let game_open = c.game == Some(true);
        (c.notifier.submit(notice, game_open), c.shadow)
    };
    let outcome = match outcome {
        Outcome::Send(notice) => {
            deliver(core, &notice).await;
            NotifyOutcome::Sent
        }
        Outcome::Queued => NotifyOutcome::Queued,
        Outcome::Duplicate => NotifyOutcome::Duplicate,
    };
    Reply::Notify { outcome, shadow }
}

pub async fn flush(core: &Rc<RefCell<Core>>) -> usize {
    let waiting = core.borrow_mut().notifier.game_closed();
    for notice in &waiting {
        deliver(core, notice).await;
    }
    waiting.len()
}

async fn deliver(core: &Rc<RefCell<Core>>, notice: &Notice) {
    let (shadow, bus) = {
        let c = core.borrow();
        (c.shadow, c.bus.clone())
    };
    if shadow {
        log(
            Priority::Info,
            "core",
            "notify.shadow",
            &format!(
                "[shadow] would show {}: {} ({})",
                notice.level, notice.title, notice.app
            ),
        );
        return;
    }
    let Some(bus) = bus else {
        log(
            Priority::Warning,
            "core",
            "notify.lost",
            &format!("no session D-Bus, notification lost: {}", notice.title),
        );
        return;
    };
    if let Err(e) = notify::send(&bus, notice).await {
        log(
            Priority::Warning,
            "core",
            "notify.failed",
            &format!("notification not shown ({}): {e}", notice.title),
        );
    }
}
