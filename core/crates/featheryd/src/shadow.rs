use std::cell::RefCell;
use std::rc::Rc;
use std::time::SystemTime;

use featheryone::log::{log_with, Priority};
use featheryone::shadow::{python_feathery, Comparison, ShadowHistory};
use featheryone::state::StateDir;
use featheryone::status::{local_naive, Sources};

use crate::Core;

const STATE_MODULE: &str = "shadow";

pub fn now() -> String {
    local_naive(SystemTime::now())
}

pub fn today() -> String {
    now()[..10].to_owned()
}

pub fn load_history(state: &StateDir) -> ShadowHistory {
    state.load(STATE_MODULE).unwrap_or_else(|e| {
        featheryone::log::log(
            Priority::Warning,
            "shadow",
            "history.unreadable",
            &format!("shadow history unreadable, starting over: {e}"),
        );
        ShadowHistory::default()
    })
}

pub async fn compare_status(core: Rc<RefCell<Core>>) {
    let Some(sources) = Sources::from_env() else {
        return;
    };
    let Some(python) = python_feathery(&sources.home) else {
        return;
    };
    let result =
        tokio::task::spawn_blocking(move || featheryone::shadow::compare_status(&sources, &python))
            .await;
    match result {
        Ok(comparison) => core.borrow_mut().record_comparison("status", comparison),
        Err(e) => featheryone::log::log(
            Priority::Warning,
            "shadow",
            "status.compare-failed",
            &format!("the status comparison did not finish: {e}"),
        ),
    }
}

impl Core {
    pub fn record_comparison(&mut self, kind: &str, comparison: Comparison) {
        let time = now();
        self.shadow_history.record(&time, kind, &comparison);
        self.shadow_history.prune(&time[..10]);
        let (priority, event, message) = match &comparison {
            Comparison::Clean => (
                Priority::Info,
                "compare.clean",
                format!("{kind}: same as the current system"),
            ),
            Comparison::Differs(detail) => (
                Priority::Warning,
                "compare.differs",
                format!("{kind}: {detail}"),
            ),
            Comparison::Undetermined(why) => (
                Priority::Info,
                "compare.undetermined",
                format!("{kind}: undetermined ({why})"),
            ),
        };
        log_with(
            priority,
            "shadow",
            event,
            &message,
            &[("FEATHERY_SHADOW_KIND", kind)],
        );
        if let Err(e) = self.state.save(STATE_MODULE, &self.shadow_history) {
            featheryone::log::log(
                Priority::Warning,
                "shadow",
                "history.save-failed",
                &format!("could not write the shadow history: {e}"),
            );
        }
    }
}
