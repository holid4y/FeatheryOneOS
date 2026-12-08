//! The root side of the FeatheryOne core: the actions that need privileges and who may request
//! them, with authorization by the connecting peer's UID and the configuration in
//! `/etc/featheryone/root.toml`.

pub mod actions;
pub mod activation;
pub mod boot;
pub mod config;
pub mod disks;
pub mod firmware;
pub mod service;
pub mod system;

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use crate::config::RootConfig;

/// Only root itself and the user from the configuration pass; any other UID is refused.
pub fn authorized(config: &RootConfig, peer_uid: u32) -> bool {
    peer_uid == 0 || peer_uid == config.uid
}

/// The root service (`featheryd root`): the socket comes ready-made from systemd
/// (`featheryd-root.socket`); without socket activation there is no service. It exits on its
/// own after 30 s with no connection and no work.
pub fn service_main(shadow: bool) -> ExitCode {
    let listener = match activation::systemd_listener() {
        Ok(Some(listener)) => listener,
        Ok(None) => {
            eprintln!(
                "no socket activation: the root service only starts through systemd, on \
                 featheryd-root.socket"
            );
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("the socket systemd passed could not be set up: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("could not start the single-thread runtime");
        return ExitCode::FAILURE;
    };
    tokio::task::LocalSet::new().block_on(&runtime, async move {
        match tokio::net::UnixListener::from_std(listener) {
            Ok(listener) => {
                service::serve(
                    listener,
                    service::Options {
                        config: Path::new(config::CONFIG_PATH).to_owned(),
                        shadow,
                        idle: Duration::from_secs(30),
                        actions: system::SystemActions::default(),
                    },
                )
                .await;
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("the socket systemd passed did not open: {e}");
                ExitCode::FAILURE
            }
        }
    })
}

/// The boot stage (`featheryd root boot`): runs the steps before the login screen. A failing
/// step is only logged: no step may stop the machine from booting.
pub fn boot_main(shadow: bool) -> ExitCode {
    boot::run_boot(Path::new("/"), shadow);
    ExitCode::SUCCESS
}
