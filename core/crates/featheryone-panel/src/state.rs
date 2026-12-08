//! The state the tablet reads (`GET /v1/state`): the model, the version that goes up on every
//! real change and the long-poll wait. Whatever feeds the state calls `Hub::update`; the version
//! only goes up if the state actually changed, so a source repeating the same value wakes no one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::watch;

/// Stored notifications, newest first.
pub const KEEP_NOTIFICATIONS: usize = 20;
/// Maximum length of the title and body of each stored notification, in characters.
const NOTIFICATION_TEXT: usize = 300;

/// The eleven colours the app uses, as `#rrggbb`, and the scheme mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub mode: String,
    pub primary: String,
    pub on_primary: String,
    pub primary_container: String,
    pub on_primary_container: String,
    pub surface: String,
    pub surface_container: String,
    pub surface_container_high: String,
    pub on_surface: String,
    pub on_surface_variant: String,
    pub outline: String,
    pub error: String,
}

/// PC numbers. Each field is `null` until there is a reading.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pc {
    pub cpu: Option<f64>,
    pub ram_used: Option<f64>,
    pub ram_total: Option<f64>,
    pub gpu: Option<u32>,
    pub gpu_temp: Option<i32>,
    pub cpu_temp: Option<i32>,
    pub uptime: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Game {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    pub player: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub status: String,
    pub position: Option<f64>,
    pub length: Option<f64>,
    pub can_next: bool,
    pub can_previous: bool,
    /// Cover art key (see [`crate::art::key`]); the image is served at `GET /v1/media/art`.
    pub art: Option<String>,
    /// The real `mpris:artUrl`: it stays on the PC.
    #[serde(skip)]
    pub art_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Mic {
    pub muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Replay {
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VolumeEntry {
    pub id: String,
    pub name: String,
    pub volume: u32,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Slot {
    pub slot: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notification {
    pub id: u64,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub time: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PanelState {
    pub palette: Option<Palette>,
    pub pc: Pc,
    pub game: Option<Game>,
    pub media: Option<Media>,
    pub mic: Option<Mic>,
    pub replay: Option<Replay>,
    pub volume: Vec<VolumeEntry>,
    pub soundboard: Vec<Slot>,
    pub notifications: Vec<Notification>,
}

#[derive(Serialize)]
struct Document<'a> {
    version: u64,
    #[serde(flatten)]
    state: &'a PanelState,
}

/// Cuts to `max` characters, with an ellipsis when it cut.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}\u{2026}", &text[..end]),
        None => text.to_owned(),
    }
}

struct Inner {
    state: PanelState,
    version: u64,
}

/// The state, the version and the change signals. Shared through an `Arc` between the sources
/// and the connections.
pub struct Hub {
    inner: Mutex<Inner>,
    version: watch::Sender<u64>,
    interest: watch::Sender<usize>,
    ready: watch::Sender<bool>,
    next_notification: AtomicU64,
}

impl Hub {
    /// `first_version` is the starting point of the count: starting from a value that never
    /// repeats across runs (the time) keeps a tablet whose `since` predates the restart from
    /// waiting on a state that has already changed.
    pub fn new(first_version: u64) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                state: PanelState::default(),
                version: first_version,
            }),
            version: watch::channel(first_version).0,
            interest: watch::channel(0).0,
            ready: watch::channel(true).0,
            next_notification: AtomicU64::new(1),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state; if it differs, bumps the version and wakes the waiters. Returns whether
    /// it changed.
    pub fn update<F: FnOnce(&mut PanelState)>(&self, change: F) -> bool {
        let mut inner = self.lock();
        let before = inner.state.clone();
        change(&mut inner.state);
        if inner.state == before {
            return false;
        }
        inner.version += 1;
        self.version.send_replace(inner.version);
        true
    }

    pub fn read<R>(&self, look: impl FnOnce(&PanelState) -> R) -> R {
        look(&self.lock().state)
    }

    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// The version and the JSON of its state, read together.
    pub fn snapshot(&self) -> (u64, Vec<u8>) {
        let inner = self.lock();
        let document = Document {
            version: inner.version,
            state: &inner.state,
        };
        (
            inner.version,
            serde_json::to_vec(&document).unwrap_or_default(),
        )
    }

    /// Waits up to `timeout` for the version to differ from `since`; returns the current version
    /// (equal to `since` if the deadline passed with no change).
    pub async fn wait_change(&self, since: u64, timeout: Duration) -> u64 {
        let mut changes = self.version.subscribe();
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        loop {
            let now = *changes.borrow_and_update();
            if now != since {
                return now;
            }
            tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        return now;
                    }
                }
                () = &mut deadline => return *changes.borrow(),
            }
        }
    }

    /// Stores a new notification at the top of the list with a sequential id (the D-Bus id only
    /// appears in the notification server's reply, which the daemon's listener does not see). A
    /// notification equal to the last one is not added again: apps that update the same
    /// notification (progress, now-playing track) send the same text many times and would fill
    /// the list.
    pub fn add_notification(&self, app: &str, summary: &str, body: &str, time: u64) -> bool {
        let (app, summary, body) = (
            clip(app, NOTIFICATION_TEXT),
            clip(summary, NOTIFICATION_TEXT),
            clip(body, NOTIFICATION_TEXT),
        );
        self.update(|state| {
            let repeated = state
                .notifications
                .first()
                .is_some_and(|n| n.app == app && n.summary == summary && n.body == body);
            if repeated {
                return;
            }
            let id = self.next_notification.fetch_add(1, Ordering::Relaxed);
            state.notifications.insert(
                0,
                Notification {
                    id,
                    app,
                    summary,
                    body,
                    time,
                },
            );
            state.notifications.truncate(KEEP_NOTIFICATIONS);
        })
    }

    /// The live sources (media, volume, PC numbers) say whether their state is current. False
    /// while they are off or starting up: the first response waits a little for them instead of
    /// showing stale data. With no live sources (tests), it is always true.
    pub fn set_live_ready(&self, ready: bool) {
        self.ready.send_replace(ready);
    }

    /// Waits up to `max` for the live sources; returns whether they are ready.
    pub async fn wait_ready(&self, max: Duration) -> bool {
        let mut ready = self.ready.subscribe();
        tokio::time::timeout(max, ready.wait_for(|r| *r))
            .await
            .is_ok_and(|r| r.is_ok())
    }

    /// Marks a request that needs live state (long-poll): while the mark exists, the sources
    /// that cost something stay on.
    pub fn watching(self: &Arc<Self>) -> Watching {
        self.interest.send_modify(|n| *n += 1);
        Watching { hub: self.clone() }
    }

    /// How many requests are marked right now; changes when one enters or leaves.
    pub fn interest(&self) -> watch::Receiver<usize> {
        self.interest.subscribe()
    }
}

pub struct Watching {
    hub: Arc<Hub>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.hub.interest.send_modify(|n| *n -= 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_only_moves_when_the_state_changes() {
        let hub = Hub::new(100);
        assert!(hub.update(|s| s.mic = Some(Mic { muted: true })));
        assert_eq!(hub.version(), 101);
        assert!(!hub.update(|s| s.mic = Some(Mic { muted: true })));
        assert_eq!(hub.version(), 101);
        assert!(hub.update(|s| s.mic = None));
        assert_eq!(hub.version(), 102);
    }

    #[test]
    fn snapshot_puts_the_version_first_with_camel_case_and_nulls() {
        let hub = Hub::new(7);
        hub.update(|s| {
            s.pc.ram_used = Some(6.1);
            s.media = Some(Media {
                player: "spotify".into(),
                title: Some("Track".into()),
                artist: None,
                status: "Playing".into(),
                position: Some(61.2),
                length: Some(200.0),
                can_next: true,
                can_previous: false,
                art: None,
                art_url: Some("file:///secret.jpg".into()),
            });
        });
        let (version, bytes) = hub.snapshot();
        assert_eq!(version, 8);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("{\"version\":8,"), "{text}");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["pc"]["ramUsed"], 6.1);
        assert!(json["pc"]["cpu"].is_null());
        assert_eq!(json["media"]["canNext"], true);
        assert!(json["media"]["artist"].is_null());
        assert!(json["media"]["art"].is_null());
        assert!(
            json["media"].get("artUrl").is_none(),
            "the real path never leaves the PC"
        );
        assert!(json["palette"].is_null() && json["game"].is_null() && json["mic"].is_null());
        assert_eq!(json["volume"], serde_json::json!([]));
        assert_eq!(json["notifications"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn wait_returns_at_once_when_the_version_already_differs() {
        let hub = Hub::new(5);
        assert_eq!(hub.wait_change(4, Duration::from_secs(30)).await, 5);
    }

    #[tokio::test]
    async fn wait_times_out_with_the_same_version() {
        let hub = Hub::new(5);
        let started = tokio::time::Instant::now();
        assert_eq!(hub.wait_change(5, Duration::from_millis(60)).await, 5);
        assert!(started.elapsed() >= Duration::from_millis(60));
    }

    #[tokio::test]
    async fn wait_wakes_on_a_change_made_while_waiting() {
        let hub = Hub::new(5);
        let waiter = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.wait_change(5, Duration::from_secs(30)).await })
        };
        tokio::time::sleep(Duration::from_millis(30)).await;
        hub.update(|s| s.replay = Some(Replay { active: true }));
        assert_eq!(waiter.await.unwrap(), 6);
    }

    #[tokio::test]
    async fn a_no_op_update_does_not_wake_the_waiter() {
        let hub = Hub::new(5);
        hub.update(|s| s.mic = Some(Mic { muted: false }));
        let waiter = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.wait_change(6, Duration::from_millis(120)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        hub.update(|s| s.mic = Some(Mic { muted: false }));
        assert_eq!(waiter.await.unwrap(), 6);
    }

    #[test]
    fn notifications_keep_the_newest_twenty_with_rising_ids() {
        let hub = Hub::new(0);
        for i in 0..25u64 {
            hub.add_notification("App", &format!("notice {i}"), "body", 1000 + i);
        }
        hub.read(|s| {
            assert_eq!(s.notifications.len(), KEEP_NOTIFICATIONS);
            assert_eq!(s.notifications[0].summary, "notice 24");
            assert_eq!(s.notifications[0].id, 25);
            assert_eq!(s.notifications[19].summary, "notice 5");
            assert!(s.notifications.windows(2).all(|w| w[0].id > w[1].id));
        });
    }

    #[test]
    fn a_notification_equal_to_the_last_one_is_not_added_again() {
        let hub = Hub::new(0);
        assert!(hub.add_notification("Spotify", "Track", "Artist", 1));
        let version = hub.version();
        assert!(!hub.add_notification("Spotify", "Track", "Artist", 2));
        assert_eq!(hub.version(), version, "nothing changed, nobody wakes up");
        assert!(hub.add_notification("Spotify", "Another", "Artist", 3));
        assert!(
            hub.add_notification("Spotify", "Track", "Artist", 4),
            "only the last one counts"
        );
        hub.read(|s| {
            assert_eq!(s.notifications.len(), 3);
            assert_eq!(s.notifications[0].id, 3);
        });
    }

    #[test]
    fn notification_text_is_clipped_on_a_char_boundary() {
        let hub = Hub::new(0);
        let long = "ã".repeat(400);
        hub.add_notification("App", &long, "short", 1);
        hub.read(|s| {
            let n = &s.notifications[0];
            assert_eq!(n.summary.chars().count(), NOTIFICATION_TEXT + 1);
            assert!(n.summary.ends_with('\u{2026}'));
            assert_eq!(n.body, "short");
        });
    }

    #[tokio::test]
    async fn wait_ready_blocks_until_the_live_sources_are_ready_or_time_runs_out() {
        let hub = Hub::new(0);
        assert!(
            hub.wait_ready(Duration::from_millis(10)).await,
            "starts ready"
        );
        hub.set_live_ready(false);
        assert!(!hub.wait_ready(Duration::from_millis(40)).await);
        let waiter = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.wait_ready(Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        hub.set_live_ready(true);
        assert!(waiter.await.unwrap());
    }

    #[tokio::test]
    async fn interest_counts_guards_and_drops() {
        let hub = Hub::new(0);
        let mut seen = hub.interest();
        assert_eq!(*seen.borrow(), 0);
        let first = hub.watching();
        let second = hub.watching();
        seen.changed().await.unwrap();
        assert_eq!(*seen.borrow_and_update(), 2);
        drop(first);
        drop(second);
        seen.changed().await.unwrap();
        assert_eq!(*seen.borrow(), 0);
    }
}
