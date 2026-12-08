//! Which streams go to the bus, and how their channels map onto it. Pure: every decision is a
//! function of node properties and the configured lists, so it is tested without PipeWire.

use std::collections::BTreeMap;

pub use featheryone::stream::{Choice, Decision, Reason};

/// Node property that overrides every list for one stream: `include` or `exclude`.
pub const OVERRIDE_PROP: &str = "feathery.stream";
/// Node property that marks a capture stream as a "system audio" capture to redirect: `redirect`.
pub const CAPTURE_PROP: &str = "feathery.stream.capture";

/// The lists that decide where audio goes. App names are matched case-insensitively against
/// `application.process.binary` and `application.name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// `node.name` of the bus (a virtual source declared in the PipeWire configuration).
    pub bus: String,
    /// Apps never sent to the bus: calls and voice chat, so friends never leak into a share.
    pub exclude: Vec<String>,
    /// `media.role` values never sent to the bus (calls, notification sounds).
    pub exclude_roles: Vec<String>,
    /// Apps whose capture of a sink monitor (their "share system audio") is pointed at the bus.
    pub system_capture: Vec<String>,
    /// Per-app choices made by the user; they win over `exclude`.
    pub choices: BTreeMap<String, Choice>,
}

/// Read access to a node's properties, so the policy works on PipeWire dicts and on test maps.
pub trait Props {
    fn get(&self, key: &str) -> Option<&str>;
}

impl Props for BTreeMap<String, String> {
    fn get(&self, key: &str) -> Option<&str> {
        BTreeMap::get(self, key).map(String::as_str)
    }
}

/// The names an app answers to, lowercase: binary first, then the application name.
pub fn app_names(props: &impl Props) -> Vec<String> {
    let mut names = Vec::new();
    for key in ["application.process.binary", "application.name"] {
        if let Some(value) = props.get(key).map(str::trim).filter(|v| !v.is_empty()) {
            let value = value.to_lowercase();
            if !names.contains(&value) {
                names.push(value);
            }
        }
    }
    names
}

/// The name used to list and choose an app: its binary, or its application name.
pub fn app_key(props: &impl Props) -> Option<String> {
    app_names(props).into_iter().next()
}

fn listed(list: &[String], names: &[String]) -> bool {
    list.iter()
        .any(|entry| names.iter().any(|name| name.eq_ignore_ascii_case(entry)))
}

impl Policy {
    /// Whether an audio output stream feeds the bus.
    pub fn decide(&self, props: &impl Props) -> Decision {
        let decision = |include, reason| Decision { include, reason };
        let node_name = props.get("node.name").unwrap_or_default();
        if node_name == self.bus || node_name.starts_with("feathery-selftest-sink") {
            return decision(false, Reason::Internal);
        }
        match props.get(OVERRIDE_PROP) {
            Some("include") => return decision(true, Reason::NodeProperty),
            Some("exclude") => return decision(false, Reason::NodeProperty),
            _ => {}
        }
        let names = app_names(props);
        for name in &names {
            match self.choices.get(name) {
                Some(Choice::Include) => return decision(true, Reason::Choice),
                Some(Choice::Exclude) => return decision(false, Reason::Choice),
                None => {}
            }
        }
        if listed(&self.exclude, &names) {
            return decision(false, Reason::ExcludedApp);
        }
        if let Some(role) = props.get("media.role") {
            if self
                .exclude_roles
                .iter()
                .any(|r| r.eq_ignore_ascii_case(role))
            {
                return decision(false, Reason::ExcludedRole);
            }
        }
        decision(true, Reason::Default)
    }

    /// Whether a capture stream is a "system audio" capture to point at the bus: it records a
    /// sink monitor and comes from an app listed in `system_capture`.
    pub fn redirects(&self, props: &impl Props) -> bool {
        props.get("stream.capture.sink") == Some("true")
            && (props.get(CAPTURE_PROP) == Some("redirect")
                || listed(&self.system_capture, &app_names(props)))
    }
}

/// The bus inputs an output channel feeds. Stereo goes straight across; mono and the centre go
/// to both sides; surround folds onto its side; LFE is dropped. Unknown positions (`AUX0`...)
/// alternate left and right by index.
pub fn bus_channels(channel: &str, index: usize) -> &'static [&'static str] {
    const LEFT: &[&str] = &["FL"];
    const RIGHT: &[&str] = &["FR"];
    const BOTH: &[&str] = &["FL", "FR"];
    match channel {
        "FL" | "RL" | "SL" | "FLC" | "TFL" | "TRL" => LEFT,
        "FR" | "RR" | "SR" | "FRC" | "TFR" | "TRR" => RIGHT,
        "MONO" | "FC" | "RC" | "TC" | "TFC" => BOTH,
        "LFE" | "LFE2" => &[],
        _ if index.is_multiple_of(2) => LEFT,
        _ => RIGHT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn policy() -> Policy {
        Policy {
            bus: "feathery_stream".into(),
            exclude: vec!["discord".into(), "trivo".into()],
            exclude_roles: vec!["phone".into(), "notification".into()],
            system_capture: vec!["helium".into(), "chromium".into()],
            choices: BTreeMap::new(),
        }
    }

    #[test]
    fn apps_go_to_the_bus_unless_they_are_voice_chat() {
        let p = policy();
        let game = props(&[
            ("application.process.binary", "cs2"),
            ("application.name", "Counter-Strike 2"),
        ]);
        assert_eq!(
            p.decide(&game),
            Decision {
                include: true,
                reason: Reason::Default
            }
        );
        let discord = props(&[
            ("application.process.binary", "Discord"),
            ("application.name", "Discord"),
        ]);
        assert_eq!(
            p.decide(&discord),
            Decision {
                include: false,
                reason: Reason::ExcludedApp
            }
        );
    }

    #[test]
    fn the_application_name_matches_when_the_binary_is_generic() {
        let p = policy();
        let trivo = props(&[
            ("application.process.binary", "electron"),
            ("application.name", "Trivo"),
        ]);
        assert!(!p.decide(&trivo).include);
    }

    #[test]
    fn call_and_notification_roles_stay_out() {
        let p = policy();
        let call = props(&[("application.name", "Chromium"), ("media.role", "Phone")]);
        assert_eq!(p.decide(&call).reason, Reason::ExcludedRole);
        let music = props(&[("application.name", "Chromium"), ("media.role", "Music")]);
        assert!(p.decide(&music).include);
    }

    #[test]
    fn a_choice_wins_over_the_exclude_list_and_over_the_default() {
        let mut p = policy();
        p.choices.insert("discord".into(), Choice::Include);
        p.choices.insert("spotify".into(), Choice::Exclude);
        let discord = props(&[("application.process.binary", "Discord")]);
        assert_eq!(
            p.decide(&discord),
            Decision {
                include: true,
                reason: Reason::Choice
            }
        );
        let spotify = props(&[("application.name", "Spotify")]);
        assert_eq!(
            p.decide(&spotify),
            Decision {
                include: false,
                reason: Reason::Choice
            }
        );
    }

    #[test]
    fn the_node_property_wins_over_everything() {
        let mut p = policy();
        p.choices.insert("discord".into(), Choice::Include);
        let forced = props(&[
            ("application.process.binary", "Discord"),
            (OVERRIDE_PROP, "exclude"),
        ]);
        assert_eq!(p.decide(&forced).reason, Reason::NodeProperty);
        assert!(!p.decide(&forced).include);
        let test = props(&[("application.name", "x"), (OVERRIDE_PROP, "include")]);
        assert!(p.decide(&test).include);
    }

    #[test]
    fn the_bus_itself_and_the_self_test_sink_are_never_fed() {
        let p = policy();
        assert_eq!(
            p.decide(&props(&[("node.name", "feathery_stream")])).reason,
            Reason::Internal
        );
        assert_eq!(
            p.decide(&props(&[("node.name", "feathery-selftest-sink-1")]))
                .reason,
            Reason::Internal
        );
    }

    #[test]
    fn only_monitor_captures_of_listed_apps_are_redirected() {
        let p = policy();
        let share = props(&[
            ("application.process.binary", "helium"),
            ("stream.capture.sink", "true"),
        ]);
        assert!(p.redirects(&share));
        let mic = props(&[("application.process.binary", "helium")]);
        assert!(!p.redirects(&mic));
        let recorder = props(&[
            ("application.process.binary", "gpu-screen-recorder"),
            ("stream.capture.sink", "true"),
        ]);
        assert!(!p.redirects(&recorder));
    }

    #[test]
    fn app_key_prefers_the_binary_and_skips_blanks() {
        assert_eq!(
            app_key(&props(&[
                ("application.process.binary", "Steam"),
                ("application.name", "Steam Client")
            ])),
            Some("steam".into())
        );
        assert_eq!(
            app_key(&props(&[
                ("application.process.binary", " "),
                ("application.name", "Firefox")
            ])),
            Some("firefox".into())
        );
        assert_eq!(app_key(&props(&[])), None);
    }

    #[test]
    fn channels_fold_onto_the_stereo_bus() {
        assert_eq!(bus_channels("FL", 0), ["FL"]);
        assert_eq!(bus_channels("FR", 1), ["FR"]);
        assert_eq!(bus_channels("MONO", 0), ["FL", "FR"]);
        assert_eq!(bus_channels("FC", 2), ["FL", "FR"]);
        assert!(bus_channels("LFE", 3).is_empty());
        assert_eq!(bus_channels("RR", 5), ["FR"]);
        assert_eq!(bus_channels("AUX0", 0), ["FL"]);
        assert_eq!(bus_channels("AUX1", 1), ["FR"]);
    }
}
