//! The panel's audio, read from `pw-dump`: per-application volume and the microphone mute. A
//! single dump feeds both. Reading the dump (rather than keeping a PipeWire client inside the
//! daemon) is a cost decision: the whole dump is about 400 KB and takes 40 ms, and it is only read
//! after a `pactl subscribe` event and only while the tablet is watching.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;

use crate::state::{Hub, Mic, VolumeEntry};

const DUMP_TIMEOUT: Duration = Duration::from_secs(3);

const PLAYBACK: &str = "Stream/Output/Audio";
/// System beeps and alerts (the `pw-play` from mic-toggle, notification sounds) live for half a
/// second and are not what anyone wants to control.
const SKIPPED_ROLE: &str = "Notification";

/// The `pw-dump` output already filtered: only the nodes, and from each node only what the panel
/// reads (state, properties and `Props`). A whole dump is about 400 KB with ports, links, modules
/// and devices; building the full tree would peak at megabytes in the daemon on every read.
pub async fn read_dump(pw_dump: &Path) -> Result<Vec<Value>, String> {
    let output = tokio::process::Command::new(pw_dump)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(DUMP_TIMEOUT, output)
        .await
        .map_err(|_| "pw-dump took too long".to_owned())?
        .map_err(|e| format!("could not run {}: {e}", pw_dump.display()))?;
    if !output.status.success() {
        return Err("pw-dump exited with an error".into());
    }
    parse_dump(&output.stdout)
}

const NODE: &str = "PipeWire:Interface:Node";

/// Reads the `pw-dump` JSON keeping only the nodes (see [`read_dump`]); each node comes out as
/// `{"type", "id", "info": {"state", "props", "params": {"Props": [...]}}}`.
pub fn parse_dump(json: &[u8]) -> Result<Vec<Value>, String> {
    serde_json::from_slice::<Nodes>(json)
        .map(|nodes| nodes.0)
        .map_err(|e| format!("pw-dump did not produce JSON: {e}"))
}

struct Nodes(Vec<Value>);

impl<'de> Deserialize<'de> for Nodes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Items;
        impl<'de> Visitor<'de> for Items {
            type Value = Nodes;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the list of pw-dump objects")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Nodes, A::Error> {
                let mut nodes = Vec::new();
                while let Some(object) = seq.next_element::<Object>()? {
                    nodes.extend(object.0);
                }
                Ok(Nodes(nodes))
            }
        }
        deserializer.deserialize_seq(Items)
    }
}

/// A dump object: `Some` only if it is a node.
struct Object(Option<Value>);

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = Object;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a pw-dump object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Object, A::Error> {
                let (mut id, mut kind, mut info) = (None, None::<String>, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "id" => id = Some(map.next_value::<Value>()?),
                        "type" => kind = Some(map.next_value::<String>()?),
                        // `type` comes before `info` in the dump; if it ever comes after, `info`
                        // is read whole and filtered at the end, without losing the node.
                        "info" => match kind.as_deref() {
                            Some(NODE) => info = Some(Info::Slim(map.next_value::<NodeInfo>()?)),
                            Some(_) => {
                                map.next_value::<IgnoredAny>()?;
                            }
                            None => info = Some(Info::Whole(map.next_value::<Value>()?)),
                        },
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                if kind.as_deref() != Some(NODE) {
                    return Ok(Object(None));
                }
                let info = match info {
                    Some(Info::Slim(slim)) => slim.into_value(),
                    Some(Info::Whole(whole)) => NodeInfo::from_value(&whole),
                    None => Value::Null,
                };
                Ok(Object(Some(serde_json::json!({
                    "type": NODE,
                    "id": id.unwrap_or(Value::Null),
                    "info": info,
                }))))
            }
        }
        deserializer.deserialize_map(Fields)
    }
}

enum Info {
    Slim(NodeInfo),
    Whole(Value),
}

#[derive(Deserialize)]
struct NodeInfo {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    props: serde_json::Map<String, Value>,
    #[serde(default)]
    params: NodeParams,
}

#[derive(Deserialize, Default)]
struct NodeParams {
    #[serde(rename = "Props", default)]
    props: Vec<Value>,
}

impl NodeInfo {
    fn into_value(self) -> Value {
        serde_json::json!({
            "state": self.state,
            "props": self.props,
            "params": {"Props": self.params.props},
        })
    }

    /// The same cut, from an `info` that was already read whole.
    fn from_value(whole: &Value) -> Value {
        serde_json::json!({
            "state": whole["state"],
            "props": whole["props"],
            "params": {"Props": whole["params"]["Props"]},
        })
    }
}

/// The playback streams of an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStreams {
    /// `application.name`, the stable key of the contract (the node id changes with every stream).
    pub app: String,
    pub nodes: Vec<i64>,
    pub volume: u32,
    pub muted: bool,
}

/// The scale `wpctl` shows and accepts: the cube root of the channel mean.
fn percent(channels: &[f64]) -> Option<u32> {
    if channels.is_empty() {
        return None;
    }
    let mean = channels.iter().sum::<f64>() / channels.len() as f64;
    Some((mean.max(0.0).cbrt() * 100.0).round() as u32)
}

/// A playback node: (application, id, volume, muted). `None` if it is not application playback.
fn playback(node: &Value) -> Option<(String, i64, u32, bool)> {
    if node["type"].as_str() != Some("PipeWire:Interface:Node") {
        return None;
    }
    let props = &node["info"]["props"];
    if props["media.class"].as_str() != Some(PLAYBACK)
        || props["media.role"].as_str() == Some(SKIPPED_ROLE)
    {
        return None;
    }
    let app = ["application.name", "application.process.binary"]
        .iter()
        .find_map(|key| props[key].as_str().filter(|s| !s.is_empty()))?
        .to_owned();
    let entry = node["info"]["params"]["Props"]
        .as_array()?
        .iter()
        .find(|p| p.get("channelVolumes").is_some())?;
    let channels: Vec<f64> = entry["channelVolumes"]
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    let muted = entry["mute"].as_bool().unwrap_or(false);
    Some((app, node["id"].as_i64()?, percent(&channels)?, muted))
}

/// The applications playing (or paused with the stream open), by name. Several streams of the
/// same application become one row: the volume is the loudest one, and it is muted only if all are.
pub fn app_streams(dump: &[Value]) -> Vec<AppStreams> {
    let mut apps: Vec<AppStreams> = Vec::new();
    for (app, id, volume, muted) in dump.iter().filter_map(playback) {
        match apps.iter_mut().find(|a| a.app == app) {
            Some(existing) => {
                existing.nodes.push(id);
                existing.volume = existing.volume.max(volume);
                existing.muted &= muted;
            }
            None => apps.push(AppStreams {
                app,
                nodes: vec![id],
                volume,
                muted,
            }),
        }
    }
    apps.sort_by_key(|a| a.app.to_lowercase());
    apps
}

pub fn entries(dump: &[Value]) -> Vec<VolumeEntry> {
    app_streams(dump)
        .into_iter()
        .map(|a| VolumeEntry {
            name: a.app.clone(),
            id: a.app,
            volume: a.volume,
            muted: a.muted,
        })
        .collect()
}

/// The nodes of an application right now, so `wpctl` acts on what exists at this moment.
pub fn nodes_of(dump: &[Value], app: &str) -> Vec<i64> {
    app_streams(dump)
        .into_iter()
        .find(|a| a.app == app)
        .map(|a| a.nodes)
        .unwrap_or_default()
}

/// Puts each application's volume (from the dump) and the microphone (from [`read_mic`]) into
/// the state.
pub fn publish(hub: &Hub, dump: &[Value], mic: Option<bool>) {
    hub.update(|state| {
        state.volume = entries(dump);
        state.mic = mic.map(|muted| Mic { muted });
    });
}

/// The mute of each physical input through `wpctl get-volume`, the same reading as `mic-toggle`:
/// the dump's `Props` do not always carry the mute. If `wpctl` fails, the dump's value stands.
pub async fn read_mic(wpctl: &Path, dump: &[Value]) -> Option<bool> {
    let sources = featheryone_session::mic::source_mutes(dump);
    let mut states = Vec::with_capacity(sources.len());
    for (id, declared) in sources {
        let output = tokio::process::Command::new(wpctl)
            .args(["get-volume", &id.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(DUMP_TIMEOUT, output).await {
            // Without a wpctl reading, what the Props declare stands, as in mic-toggle.
            Ok(Ok(out)) if out.status.success() => states.push(
                featheryone_session::mic::wpctl_muted(&String::from_utf8_lossy(&out.stdout))
                    .or(declared),
            ),
            _ => return mic_muted(dump),
        }
    }
    featheryone_session::mic::all_muted(&states)
}

/// The text `wpctl set-volume` receives for a percentage.
pub fn wpctl_volume(percent: u32) -> String {
    format!("{:.2}", f64::from(percent) / 100.0)
}

/// The mute of the physical inputs, the same reading as `mic-toggle status`.
pub fn mic_muted(dump: &[Value]) -> Option<bool> {
    featheryone_session::mic::muted_in(dump)
}

/// A `pactl subscribe` line that may have changed volume or mute: playback streams
/// (`sink-input`) and inputs (`source`; `source-output` is what records, so it does not count).
pub fn is_audio_event(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("Event '") else {
        return false;
    };
    let Some((_, target)) = rest.split_once("' on ") else {
        return false;
    };
    let facility = target.split_once(" #").map_or(target, |(f, _)| f);
    matches!(facility.trim(), "sink-input" | "source")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Value> {
        let text = include_str!("../tests/fixtures/pw-dump-nodes.json");
        serde_json::from_str(text).unwrap()
    }

    /// Finds the node by id and returns its `Props` with the channels.
    fn props_of(dump: &mut [Value], id: i64) -> &mut Value {
        let node = dump.iter_mut().find(|n| n["id"] == id).unwrap();
        node["info"]["params"]["Props"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p.get("channelVolumes").is_some())
            .unwrap()
    }

    fn node_mut(dump: &mut [Value], id: i64) -> &mut Value {
        dump.iter_mut().find(|n| n["id"] == id).unwrap()
    }

    /// The dump as `pw-dump` emits it: objects of several types, each with its `info`.
    fn raw_dump() -> String {
        let mut objects: Vec<Value> = vec![
            serde_json::json!({"id": 1, "type": "PipeWire:Interface:Core", "version": 4,
                "info": {"props": {"core.name": "pipewire-0"}, "params": {}}}),
            serde_json::json!({"id": 40, "type": "PipeWire:Interface:Port", "version": 3,
                "info": {"direction": "output", "props": {"port.name": "output_FL"}}}),
            serde_json::json!({"id": 50, "type": "PipeWire:Interface:Link",
                "info": {"state": "active"}}),
        ];
        objects.extend(fixture().into_iter().map(|mut node| {
            // What a real dump carries on top: formats and settings nobody reads here.
            node["version"] = serde_json::json!(3);
            node["permissions"] = serde_json::json!(["r", "w", "x"]);
            node["info"]["params"]["EnumFormat"] =
                serde_json::json!([{"mediaType": "audio", "rate": [48000, 1, 192000]}]);
            node["info"]["max-input-ports"] = serde_json::json!(128);
            node
        }));
        serde_json::to_string(&objects).unwrap()
    }

    #[test]
    fn parse_dump_keeps_only_nodes_and_only_what_the_panel_reads() {
        let nodes = parse_dump(raw_dump().as_bytes()).unwrap();
        assert_eq!(nodes.len(), fixture().len(), "no core, port or link");
        for node in &nodes {
            assert_eq!(node["type"], NODE);
            let info = node["info"].as_object().unwrap();
            let mut keys: Vec<&str> = info.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["params", "props", "state"]);
            let params = info["params"].as_object().unwrap();
            assert_eq!(params.keys().collect::<Vec<_>>(), ["Props"]);
        }
        // The cut reads the same as the full dump: the same applications, volumes and microphone.
        assert_eq!(entries(&nodes), entries(&fixture()));
        assert_eq!(mic_muted(&nodes), mic_muted(&fixture()));
    }

    #[test]
    fn parse_dump_still_finds_the_node_when_info_comes_before_type() {
        let dump = serde_json::json!([
            {"info": {"state": "running", "props": {"media.class": "Stream/Output/Audio",
                "application.name": "Player"},
                "params": {"Props": [{"channelVolumes": [0.125], "mute": true}]}},
             "id": 7, "type": NODE},
            {"info": {"x": 1}, "id": 8, "type": "PipeWire:Interface:Port"}
        ]);
        let nodes = parse_dump(dump.to_string().as_bytes()).unwrap();
        assert_eq!(nodes.len(), 1);
        let apps = app_streams(&nodes);
        assert_eq!(
            (apps[0].app.as_str(), apps[0].volume, apps[0].muted),
            ("Player", 50, true)
        );
        assert_eq!(apps[0].nodes, vec![7]);
    }

    #[test]
    fn parse_dump_refuses_what_is_not_a_list_of_objects() {
        assert!(parse_dump(b"").is_err());
        assert!(parse_dump(b"{}").is_err());
        assert!(parse_dump(b"[1, 2]").is_err());
        assert_eq!(parse_dump(b"[]").unwrap(), Vec::<Value>::new());
        assert!(parse_dump(b"[{\"type\": \"x\", ").is_err());
    }

    #[test]
    fn real_dump_lists_playback_apps_only() {
        let apps = app_streams(&fixture());
        let names: Vec<&str> = apps.iter().map(|a| a.app.as_str()).collect();
        // The capturing Discord (122), the sinks, sources and the virtual mic are left out.
        assert_eq!(
            names,
            [
                "Discord",
                "speech-dispatcher-dummy",
                "speech-dispatcher-generic"
            ]
        );
        let discord = &apps[0];
        assert_eq!(discord.nodes, vec![117]);
        assert_eq!(discord.volume, 100);
        assert!(!discord.muted);
    }

    #[test]
    fn real_dump_gives_the_contract_entries() {
        let entries = entries(&fixture());
        assert_eq!(
            entries[0],
            VolumeEntry {
                id: "Discord".into(),
                name: "Discord".into(),
                volume: 100,
                muted: false
            }
        );
    }

    #[test]
    fn volume_uses_the_cubic_scale_of_wpctl() {
        let mut dump = fixture();
        // wpctl shows 0.50 for channels at 0.125 (0.5 cubed).
        props_of(&mut dump, 117)["channelVolumes"] = serde_json::json!([0.125, 0.125]);
        assert_eq!(entries(&dump)[0].volume, 50);
        props_of(&mut dump, 117)["channelVolumes"] = serde_json::json!([3.375, 3.375]);
        assert_eq!(entries(&dump)[0].volume, 150);
        props_of(&mut dump, 117)["channelVolumes"] = serde_json::json!([0.0]);
        assert_eq!(entries(&dump)[0].volume, 0);
    }

    #[test]
    fn mute_is_read_from_props() {
        let mut dump = fixture();
        props_of(&mut dump, 117)["mute"] = serde_json::json!(true);
        assert!(entries(&dump)[0].muted);
    }

    #[test]
    fn streams_of_one_app_merge_with_the_loudest_volume_and_all_muted() {
        let mut dump = fixture();
        let mut twin = dump.iter().find(|n| n["id"] == 117).unwrap().clone();
        twin["id"] = serde_json::json!(200);
        dump.push(twin);
        props_of(&mut dump, 117)["channelVolumes"] = serde_json::json!([0.125, 0.125]);
        props_of(&mut dump, 117)["mute"] = serde_json::json!(true);
        let apps = app_streams(&dump);
        let discord = apps.iter().find(|a| a.app == "Discord").unwrap();
        assert_eq!(discord.nodes, vec![117, 200]);
        assert_eq!(discord.volume, 100);
        assert!(!discord.muted, "only one of the two is muted");
        assert_eq!(nodes_of(&dump, "Discord"), vec![117, 200]);
        assert!(nodes_of(&dump, "Other").is_empty());
    }

    #[test]
    fn notification_role_and_nameless_streams_are_skipped() {
        let mut dump = fixture();
        let node = dump.iter_mut().find(|n| n["id"] == 117).unwrap();
        node["info"]["props"]["media.role"] = serde_json::json!("Notification");
        assert!(app_streams(&dump).iter().all(|a| a.app != "Discord"));
        node_mut(&mut dump, 100)["info"]["props"]["application.name"] = serde_json::json!("");
        node_mut(&mut dump, 100)["info"]["props"]["application.process.binary"] =
            serde_json::json!("sd_generic");
        assert!(app_streams(&dump).iter().any(|a| a.app == "sd_generic"));
        node_mut(&mut dump, 100)["info"]["props"]["application.process.binary"] =
            serde_json::json!("");
        assert!(app_streams(&dump).iter().all(|a| a.nodes != vec![100]));
    }

    #[test]
    fn a_stream_without_channel_volumes_is_skipped() {
        let mut dump = fixture();
        let node = dump.iter_mut().find(|n| n["id"] == 117).unwrap();
        node["info"]["params"] = serde_json::json!({"Props": [{"mute": false}]});
        assert!(app_streams(&dump).iter().all(|a| a.app != "Discord"));
    }

    #[test]
    fn wpctl_volume_is_a_two_decimal_fraction() {
        assert_eq!(wpctl_volume(0), "0.00");
        assert_eq!(wpctl_volume(80), "0.80");
        assert_eq!(wpctl_volume(150), "1.50");
        assert_eq!(wpctl_volume(7), "0.07");
    }

    #[test]
    fn mic_state_comes_from_the_same_dump() {
        let mut dump = fixture();
        // In the real dump the three physical inputs are open.
        assert_eq!(mic_muted(&dump), Some(false));
        for node in dump.iter_mut() {
            if node["info"]["props"]["media.class"] == "Audio/Source" {
                for p in node["info"]["params"]["Props"].as_array_mut().unwrap() {
                    if p.get("mute").is_some() {
                        p["mute"] = serde_json::json!(true);
                    }
                }
            }
        }
        assert_eq!(mic_muted(&dump), Some(true));
        assert_eq!(mic_muted(&[]), None);
    }

    #[test]
    fn publish_puts_volume_and_mic_in_the_state() {
        let hub = Hub::new(0);
        publish(&hub, &fixture(), mic_muted(&fixture()));
        hub.read(|s| {
            assert_eq!(s.volume.len(), 3);
            assert_eq!(s.mic.map(|m| m.muted), Some(false));
        });
        assert_eq!(hub.version(), 1);
        publish(&hub, &fixture(), mic_muted(&fixture()));
        assert_eq!(hub.version(), 1, "the same dump does not change the state");
    }

    #[test]
    fn pactl_events_that_matter() {
        assert!(is_audio_event("Event 'change' on sink-input #117"));
        assert!(is_audio_event("Event 'new' on sink-input #118"));
        assert!(is_audio_event("Event 'remove' on sink-input #117"));
        assert!(is_audio_event("Event 'change' on source #72"));
        assert!(!is_audio_event("Event 'change' on source-output #9"));
        assert!(!is_audio_event("Event 'change' on sink #70"));
        assert!(!is_audio_event("Event 'change' on server"));
        assert!(!is_audio_event("garbage"));
        assert!(!is_audio_event(""));
    }
}
