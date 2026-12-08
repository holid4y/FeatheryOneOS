//! The window loop: a single connection to the Hyprland events, feeding the launcher comparison
//! (shadow mode) and the session's game decision (both modes). Event reading lives in its own
//! task so that no event is lost when the `select` switches branches.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;

use tokio::sync::mpsc;

use crate::{hyprland, launch_watch, monitor_layout, session_game, Core};

enum Incoming {
    Event(Option<hyprland::Event>),
    Tick(Option<session_game::Tick>),
}

pub async fn follow(runtime: PathBuf, signature: Option<OsString>, core: Rc<RefCell<Core>>) {
    let (events, mut events_rx) = mpsc::unbounded_channel();
    tokio::task::spawn_local(async move {
        let mut hypr = hyprland::Hyprland::new(&runtime, signature);
        loop {
            let event = hypr.next_event().await;
            if events.send(event).is_err() {
                return;
            }
        }
    });
    let (ticks, mut ticks_rx) = mpsc::unbounded_channel();
    let mut game = session_game::Watch::new(core.clone(), ticks);
    let mut requests: Option<PathBuf> = None;
    loop {
        // Handling runs outside the `select`: cancelling an `await` midway would lose the step.
        let incoming = tokio::select! {
            event = events_rx.recv() => Incoming::Event(event),
            tick = ticks_rx.recv() => Incoming::Tick(tick),
        };
        match incoming {
            Incoming::Event(Some(hyprland::Event::Connected(socket))) => {
                monitor_layout::sync(&core, &socket).await;
                requests = Some(socket.clone());
                game.connected(socket);
            }
            Incoming::Event(Some(hyprland::Event::Open(window))) => {
                if core.borrow().shadow {
                    launch_watch::compare_window(&core, &window);
                }
                game.window_opened(&window.address);
            }
            Incoming::Event(Some(hyprland::Event::Close(address))) => {
                game.window_closed(&address).await;
            }
            Incoming::Event(Some(hyprland::Event::Title(address))) => {
                game.title_changed(&address);
            }
            Incoming::Event(Some(hyprland::Event::MonitorAdded)) => {
                if let Some(socket) = &requests {
                    monitor_layout::sync(&core, socket).await;
                }
                game.monitor_added();
            }
            Incoming::Event(Some(hyprland::Event::MonitorRemoved)) => {
                if let Some(socket) = &requests {
                    monitor_layout::sync(&core, socket).await;
                }
            }
            Incoming::Event(None) => return,
            Incoming::Tick(Some(tick)) => game.tick(tick).await,
            Incoming::Tick(None) => return,
        }
    }
}
