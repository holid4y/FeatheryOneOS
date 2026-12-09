//! Session helpers that live inside `featheryd`: games and replay, notification sounds, the tray,
//! the COSMIC app bridge, Bluetooth pairing and the shortcuts (`mic-toggle`,
//! `hypr-peek-desktop`, `hypr-window-audio`, `swappy-screenshot`).

pub mod bluetooth;
pub mod cosmic;
pub mod game;
pub mod game_mode;
pub mod glass;
pub mod hdr;
pub mod mic;
pub mod peek;
pub mod replay;
pub mod screenshot;
pub mod sounds;
pub mod tf2_focus;
pub mod tray;
pub mod window_audio;
pub mod workspace_cycle;
