use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;

use tokio::sync::mpsc;

use crate::{hyprland, launch_watch, session_game, Core};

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
    loop {
        let incoming = tokio::select! {
            event = events_rx.recv() => Incoming::Event(event),
            tick = ticks_rx.recv() => Incoming::Tick(tick),
        };
        match incoming {
            Incoming::Event(Some(hyprland::Event::Connected(requests))) => {
                game.connected(requests);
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
                game.monitor_added();
            }
            Incoming::Event(None) => return,
            Incoming::Tick(Some(tick)) => game.tick(tick).await,
            Incoming::Tick(None) => return,
        }
    }
}
