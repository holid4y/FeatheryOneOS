//! The stream audio bus.
//!
//! A screen share should carry the audio of the apps chosen for it and nothing else, while the
//! person sharing keeps hearing everything (friends in a call included). PipeWire lets an output
//! port feed several inputs, so the apps chosen for the stream get a second set of links into a
//! virtual source (the bus) next to their normal path to the speakers: nothing is rerouted and
//! local listening gains no latency. Apps that capture "system audio" through a sink monitor
//! (browsers sharing a screen) are pointed at the bus instead, so they get the same selection.
//!
//! [`policy`] decides, without touching PipeWire; [`graph`] follows the PipeWire registry on its
//! own thread and keeps the links in line with the policy.

pub mod graph;
pub mod policy;
