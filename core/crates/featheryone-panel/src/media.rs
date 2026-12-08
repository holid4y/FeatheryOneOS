//! Media over MPRIS: the active player is picked the way `playerctl` picks it (whoever is
//! playing first; with nobody playing, the one that last played or appeared) and its controls.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use zbus::{Connection, OwnedVariant};

use crate::actions::{ActionError, MediaAction};
use crate::state::Media;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
/// `playerctld` mirrors the active player under another name; counting it would list one player
/// twice.
const PROXY: &str = "org.mpris.MediaPlayer2.playerctld";
pub const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const CALL_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
}

impl Status {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "Playing" => Some(Self::Playing),
            "Paused" => Some(Self::Paused),
            "Stopped" => Some(Self::Stopped),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

/// A player seen right now: its bus name, its state and how recent it is (higher = more
/// recent: it appeared or started playing later).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub bus: String,
    pub status: Status,
    pub rank: u64,
}

/// The index of the active player: the most recent among those playing; with none playing, the
/// most recent of all.
pub fn choose(players: &[Candidate]) -> Option<usize> {
    let best = |only_playing: bool| {
        players
            .iter()
            .enumerate()
            .filter(|(_, p)| !only_playing || p.status == Status::Playing)
            .max_by_key(|(_, p)| p.rank)
            .map(|(i, _)| i)
    };
    best(true).or_else(|| best(false))
}

/// `org.mpris.MediaPlayer2.spotify` becomes `spotify`; browsers append `.instance<pid>`, which
/// is dropped.
pub fn short_name(bus: &str) -> String {
    let name = bus.strip_prefix(PREFIX).unwrap_or(bus);
    match name.rsplit_once(".instance") {
        Some((base, pid)) if !base.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()) => {
            base.to_owned()
        }
        _ => name.to_owned(),
    }
}

/// What a player shows, from the `GetAll` call on the `Player` interface.
pub fn read_player(bus: &str, props: &HashMap<String, OwnedVariant>) -> Option<(Status, Media)> {
    let status = props
        .get("PlaybackStatus")
        .and_then(|v| String::try_from(v.clone()).ok())
        .and_then(|s| Status::parse(&s))?;
    let flag = |name: &str| {
        props
            .get(name)
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(false)
    };
    let metadata: HashMap<String, OwnedVariant> = props
        .get("Metadata")
        .and_then(|v| HashMap::<String, OwnedVariant>::try_from(v.clone()).ok())
        .unwrap_or_default();
    let title = metadata
        .get("xesam:title")
        .and_then(|v| String::try_from(v.clone()).ok())
        .filter(|t| !t.is_empty());
    // Players send the artist as a list of strings; some send a single string.
    let artist = metadata
        .get("xesam:artist")
        .and_then(|v| {
            Vec::<String>::try_from(v.clone())
                .map(|names| names.join(", "))
                .or_else(|_| String::try_from(v.clone()))
                .ok()
        })
        .filter(|a| !a.is_empty());
    let micros = |value: &OwnedVariant| {
        i64::try_from(value.clone()).ok().or_else(|| {
            u64::try_from(value.clone())
                .ok()
                .and_then(|n| i64::try_from(n).ok())
        })
    };
    let art_url = metadata
        .get("mpris:artUrl")
        .and_then(|v| String::try_from(v.clone()).ok())
        .filter(|u| !u.is_empty());
    let seconds = |micros: i64| (micros.max(0) as f64 / 10_000.0).round() / 100.0;
    Some((
        status,
        Media {
            player: short_name(bus),
            title,
            artist,
            status: status.as_str().to_owned(),
            position: props.get("Position").and_then(micros).map(seconds),
            length: metadata
                .get("mpris:length")
                .and_then(micros)
                .filter(|m| *m > 0)
                .map(seconds),
            can_next: flag("CanGoNext"),
            can_previous: flag("CanGoPrevious"),
            art: art_url.as_deref().map(crate::art::key),
            art_url,
        },
    ))
}

/// Tracks recency: the counter goes up when a player appears and when it starts playing.
#[derive(Default)]
pub struct Mpris {
    ranks: HashMap<String, u64>,
    playing: HashSet<String>,
    counter: u64,
}

impl Mpris {
    pub fn new() -> Self {
        Self::default()
    }

    /// The active player and what it shows: `None` when no player is on the bus.
    pub async fn active(&mut self, conn: &Connection) -> Option<(String, Media)> {
        let names = list_players(conn).await?;
        let mut seen: Vec<(String, Status, Media)> = Vec::new();
        for bus in names {
            let Some(props) = get_all(conn, &bus).await else {
                continue;
            };
            if let Some((status, media)) = read_player(&bus, &props) {
                seen.push((bus, status, media));
            }
        }
        let present: HashSet<&str> = seen.iter().map(|(bus, ..)| bus.as_str()).collect();
        self.ranks.retain(|bus, _| present.contains(bus.as_str()));
        self.playing.retain(|bus| present.contains(bus.as_str()));
        for (bus, status, _) in &seen {
            if !self.ranks.contains_key(bus) {
                self.counter += 1;
                self.ranks.insert(bus.clone(), self.counter);
            }
            if *status == Status::Playing {
                if self.playing.insert(bus.clone()) {
                    self.counter += 1;
                    self.ranks.insert(bus.clone(), self.counter);
                }
            } else {
                self.playing.remove(bus);
            }
        }
        let candidates: Vec<Candidate> = seen
            .iter()
            .map(|(bus, status, _)| Candidate {
                bus: bus.clone(),
                status: *status,
                rank: self.ranks[bus],
            })
            .collect();
        let index = choose(&candidates)?;
        let (bus, _, media) = seen.swap_remove(index);
        Some((bus, media))
    }

    /// Sends the command to the currently active player.
    pub async fn control(
        &mut self,
        conn: &Connection,
        action: MediaAction,
    ) -> Result<(), ActionError> {
        let Some((bus, _)) = self.active(conn).await else {
            return Err(ActionError::new(
                409,
                "no-player",
                "No media player is open.",
            ));
        };
        let member = match action {
            MediaAction::PlayPause => "PlayPause",
            MediaAction::Next => "Next",
            MediaAction::Previous => "Previous",
        };
        let call = conn.call_method(Some(bus.as_str()), OBJECT_PATH, Some(PLAYER), member, &());
        match tokio::time::timeout(CALL_TIMEOUT, call).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(ActionError::failed(format!(
                "The {} player rejected the command: {e}",
                short_name(&bus)
            ))),
            Err(_) => Err(ActionError::failed(format!(
                "The {} player did not respond.",
                short_name(&bus)
            ))),
        }
    }
}

async fn list_players(conn: &Connection) -> Option<Vec<String>> {
    let call = conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "ListNames",
        &(),
    );
    let reply = tokio::time::timeout(CALL_TIMEOUT, call).await.ok()?.ok()?;
    let mut names: Vec<String> = reply.body().deserialize().ok()?;
    names.retain(|n| n.starts_with(PREFIX) && n != PROXY);
    names.sort();
    Some(names)
}

async fn get_all(conn: &Connection, bus: &str) -> Option<HashMap<String, OwnedVariant>> {
    let call = conn.call_method(
        Some(bus),
        OBJECT_PATH,
        Some("org.freedesktop.DBus.Properties"),
        "GetAll",
        &(PLAYER,),
    );
    let reply = tokio::time::timeout(CALL_TIMEOUT, call).await.ok()?.ok()?;
    reply.body().deserialize().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::{Array, Dict, Signature, Variant};

    fn candidate(bus: &str, status: Status, rank: u64) -> Candidate {
        Candidate {
            bus: bus.into(),
            status,
            rank,
        }
    }

    #[test]
    fn a_playing_player_beats_a_more_recent_paused_one() {
        let players = [
            candidate("a", Status::Playing, 1),
            candidate("b", Status::Paused, 9),
        ];
        assert_eq!(choose(&players), Some(0));
    }

    #[test]
    fn among_playing_players_the_most_recent_wins() {
        let players = [
            candidate("a", Status::Playing, 3),
            candidate("b", Status::Playing, 7),
            candidate("c", Status::Paused, 9),
        ];
        assert_eq!(choose(&players), Some(1));
    }

    #[test]
    fn with_nobody_playing_the_most_recent_one_is_chosen() {
        let players = [
            candidate("a", Status::Paused, 2),
            candidate("b", Status::Stopped, 5),
            candidate("c", Status::Paused, 4),
        ];
        assert_eq!(choose(&players), Some(1));
        assert_eq!(choose(&[]), None);
    }

    #[test]
    fn short_names_drop_the_prefix_and_the_browser_instance() {
        assert_eq!(short_name("org.mpris.MediaPlayer2.spotify"), "spotify");
        assert_eq!(
            short_name("org.mpris.MediaPlayer2.chromium.instance41873"),
            "chromium"
        );
        assert_eq!(short_name("org.mpris.MediaPlayer2.vlc"), "vlc");
        assert_eq!(
            short_name("org.mpris.MediaPlayer2.kdeconnect.mpris_abc"),
            "kdeconnect.mpris_abc"
        );
        assert_eq!(
            short_name("org.mpris.MediaPlayer2.x.instanceabc"),
            "x.instanceabc"
        );
    }

    fn value(v: impl Into<Variant<'static>>) -> OwnedVariant {
        OwnedVariant::try_from(v.into()).unwrap()
    }

    fn metadata(entries: Vec<(&str, OwnedVariant)>) -> OwnedVariant {
        let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
        for (key, val) in entries {
            dict.append(
                Variant::from(key),
                Variant::Variant(Box::new(Variant::from(val))),
            )
            .unwrap();
        }
        OwnedVariant::try_from(Variant::from(dict)).unwrap()
    }

    fn props(extra: Vec<(&str, OwnedVariant)>) -> HashMap<String, OwnedVariant> {
        extra.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
    }

    fn artists(names: &[&str]) -> OwnedVariant {
        let mut array = Array::new(&Signature::Str);
        for name in names {
            array.append(Variant::from(*name)).unwrap();
        }
        OwnedVariant::try_from(Variant::from(array)).unwrap()
    }

    #[test]
    fn a_full_player_reads_into_the_contract_fields() {
        let all = props(vec![
            ("PlaybackStatus", value("Playing")),
            ("CanGoNext", value(true)),
            ("CanGoPrevious", value(false)),
            ("Position", value(61_200_000i64)),
            (
                "Metadata",
                metadata(vec![
                    ("xesam:title", value("Track")),
                    ("xesam:artist", artists(&["One", "Other"])),
                    ("mpris:length", value(200_000_000i64)),
                ]),
            ),
        ]);
        let (status, media) = read_player("org.mpris.MediaPlayer2.spotify", &all).unwrap();
        assert_eq!(status, Status::Playing);
        assert_eq!(media.player, "spotify");
        assert_eq!(media.title.as_deref(), Some("Track"));
        assert_eq!(media.artist.as_deref(), Some("One, Other"));
        assert_eq!(media.status, "Playing");
        assert_eq!(media.position, Some(61.2));
        assert_eq!(media.length, Some(200.0));
        assert!(media.can_next && !media.can_previous);
    }

    #[test]
    fn missing_metadata_is_null_not_invented() {
        let all = props(vec![("PlaybackStatus", value("Paused"))]);
        let (_, media) = read_player("org.mpris.MediaPlayer2.vlc", &all).unwrap();
        assert_eq!(media.title, None);
        assert_eq!(media.artist, None);
        assert_eq!(media.position, None);
        assert_eq!(media.length, None);
        assert!(!media.can_next && !media.can_previous);
    }

    #[test]
    fn artist_as_plain_text_and_unsigned_length_are_accepted() {
        let all = props(vec![
            ("PlaybackStatus", value("Playing")),
            (
                "Metadata",
                metadata(vec![
                    ("xesam:artist", value("Solo")),
                    ("mpris:length", value(90_000_000u64)),
                    ("xesam:title", value("")),
                ]),
            ),
        ]);
        let (_, media) = read_player("org.mpris.MediaPlayer2.x", &all).unwrap();
        assert_eq!(media.artist.as_deref(), Some("Solo"));
        assert_eq!(media.length, Some(90.0));
        assert_eq!(media.title, None, "an empty title means no title");
    }

    #[test]
    fn a_player_without_a_known_status_is_ignored() {
        assert!(read_player("org.mpris.MediaPlayer2.x", &props(vec![])).is_none());
        let odd = props(vec![("PlaybackStatus", value("Sleeping"))]);
        assert!(read_player("org.mpris.MediaPlayer2.x", &odd).is_none());
    }
}
