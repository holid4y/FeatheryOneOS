//! The 20 h notification window: the same set of problems notifies once, and again when the
//! window expires; a new set notifies immediately. The key is the sha1 of the texts, the same
//! computation the legacy script does with `hashlib`.

use crate::state::HealthState;

/// 20 hours between notifications for the same set.
pub const WINDOW: f64 = 20.0 * 3600.0;

/// The round's decision about notifying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Whether the notification goes out now.
    pub notify: bool,
    /// The key of this round's set of problems (empty when there are none).
    pub key: String,
}

/// The window key: the sha1 of the problem texts joined by newlines.
pub fn key_of(texts: &[&str]) -> String {
    crate::sha1_hex(texts.join("\n").as_bytes())
}

/// Decides whether the notification goes out and leaves the state ready for the next round: a
/// new set or an expired window notifies and renews the window; with no problems the key is
/// cleared.
pub fn decide(texts: &[&str], state: &mut HealthState, now: f64) -> Decision {
    if texts.is_empty() {
        state.last_key = None;
        return Decision {
            notify: false,
            key: String::new(),
        };
    }
    let key = key_of(texts);
    let expired = now - state.last_time.unwrap_or(0.0) > WINDOW;
    let notify = state.last_key.as_deref() != Some(key.as_str()) || expired;
    if notify {
        state.last_key = Some(key.clone());
        state.last_time = Some(now);
    }
    Decision { notify, key }
}
