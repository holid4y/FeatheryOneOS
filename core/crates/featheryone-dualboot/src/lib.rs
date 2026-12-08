//! The Linux/Windows switch and the state that travels with it: the three command names
//! (`os-switch`, `os-switch-sync`, `discord-vc`) all call the single binary, and their logic
//! lives here, kept pure, with paths, port and external programs injected (tests pass fakes).

pub mod devtools;
pub mod discord;
pub mod inspect;
pub mod json;
pub mod options;
pub mod os_switch;
pub mod os_switch_sync;
pub mod state;
