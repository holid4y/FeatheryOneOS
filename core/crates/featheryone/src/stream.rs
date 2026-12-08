//! Data shared by the stream audio bus, the daemon and the CLI: the per-app choice, the policy
//! decision and the snapshot of the PipeWire graph seen from the bus.

use serde::{Deserialize, Serialize};

/// A user's choice for one app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Include,
    Exclude,
}

/// Why a stream is or is not on the bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    Default,
    NodeProperty,
    Choice,
    ExcludedApp,
    ExcludedRole,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub include: bool,
    pub reason: Reason,
}

/// The graph from the bus's point of view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub connected: bool,
    pub bus: Option<BusStatus>,
    pub apps: Vec<AppStatus>,
    pub captures: Vec<CaptureStatus>,
    /// Requests PipeWire refused since the connection started.
    pub errors: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusStatus {
    pub node: u32,
    pub name: String,
    /// Inputs the bus has; fewer than two means it is not usable.
    pub inputs: usize,
    /// Apps recording the bus right now (a share in progress).
    pub consumers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStatus {
    pub node: u32,
    pub app: String,
    pub media: String,
    pub decision: Decision,
    /// Links from this stream into the bus right now.
    pub links: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureStatus {
    pub node: u32,
    pub app: String,
    pub redirected: bool,
}

impl Snapshot {
    /// Streams whose links disagree with their decision: included without links, or excluded
    /// with links. Empty when the bus is doing what it should.
    pub fn mismatches(&self) -> Vec<&AppStatus> {
        if self.bus.as_ref().is_none_or(|b| b.inputs < 2) {
            return Vec::new();
        }
        self.apps
            .iter()
            .filter(|a| a.decision.include == (a.links == 0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(include: bool, links: usize) -> AppStatus {
        AppStatus {
            node: 1,
            app: "x".into(),
            media: String::new(),
            decision: Decision {
                include,
                reason: Reason::Default,
            },
            links,
        }
    }

    fn snapshot(inputs: usize, apps: Vec<AppStatus>) -> Snapshot {
        Snapshot {
            connected: true,
            bus: Some(BusStatus {
                node: 9,
                name: "feathery_stream".into(),
                inputs,
                consumers: Vec::new(),
            }),
            apps,
            captures: Vec::new(),
            errors: 0,
        }
    }

    #[test]
    fn mismatches_are_included_without_links_or_excluded_with_links() {
        let s = snapshot(
            2,
            vec![app(true, 2), app(true, 0), app(false, 0), app(false, 1)],
        );
        let wrong: Vec<(bool, usize)> = s
            .mismatches()
            .iter()
            .map(|a| (a.decision.include, a.links))
            .collect();
        assert_eq!(wrong, [(true, 0), (false, 1)]);
    }

    #[test]
    fn without_a_usable_bus_nothing_is_a_mismatch() {
        assert!(snapshot(0, vec![app(true, 0)]).mismatches().is_empty());
        let mut none = snapshot(2, vec![app(true, 0)]);
        none.bus = None;
        assert!(none.mismatches().is_empty());
    }
}
