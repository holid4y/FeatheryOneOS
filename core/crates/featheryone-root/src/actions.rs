use std::cell::RefCell;
use std::rc::Rc;

use featheryone::root::RootAction;
use tokio::sync::broadcast;

pub trait Actions {
    fn plan(&self, action: &RootAction) -> String;

    fn run(
        &self,
        action: RootAction,
        progress: Progress,
    ) -> impl std::future::Future<Output = Result<serde_json::Value, String>>;
}

#[derive(Clone)]
pub struct Progress {
    history: Rc<RefCell<Vec<(String, String)>>>,
    events: broadcast::Sender<()>,
}

impl Progress {
    pub fn new() -> (Self, broadcast::Receiver<()>) {
        let (events, events_rx) = broadcast::channel(16);
        (
            Self {
                history: Rc::new(RefCell::new(Vec::new())),
                events,
            },
            events_rx,
        )
    }

    pub fn send(&self, phase: &str, text: &str) {
        self.history
            .borrow_mut()
            .push((phase.to_owned(), text.to_owned()));
        self.wake();
    }

    pub(crate) fn wake(&self) {
        let _ = self.events.send(());
    }

    pub fn lines_from(&self, seen: usize) -> Vec<(String, String)> {
        self.history.borrow().iter().skip(seen).cloned().collect()
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<()> {
        self.events.subscribe()
    }
}
