//! FeatheryOne integrity rules: the desired state that currently lives in scripts and units
//! (`millennium-hooks-ensure`, `equicord-ensure`, the Widevine CDM of the Spotify profile, the
//! Glass Dusk trigger, the Caelestia icon reload, the WirePlumber prune and the Caelestia QML
//! patches), expressed here as manifest types, verified on events and reapplied when they
//! drift.

pub mod apply;
pub mod capture;
pub mod daily;
pub mod patch;
pub mod prune;
mod prune_json;
pub mod reload;
pub mod rule;
pub mod shadow;
pub mod theme;
