//! The tablet panel: the loopback HTTP server the tablet app polls, the versioned state with
//! long-polling, token authorization and the ADB bridge. Anything that talks to the system
//! (media, microphone, replay, soundboard, volume) goes through the [`actions::Actions`] trait
//! and the [`state::Hub`]; `featheryd` wires the two together.

pub mod actions;
pub mod adb;
pub mod admin;
pub mod art;
pub mod audio;
pub mod http;
pub mod live;
pub mod media;
pub mod palette;
pub mod pc;
pub mod server;
pub mod sha256;
pub mod soundboard;
pub mod state;
pub mod token;
