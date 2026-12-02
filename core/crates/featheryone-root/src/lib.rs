pub mod actions;
pub mod activation;
pub mod boot;
pub mod config;
pub mod service;
pub mod system;

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use crate::config::RootConfig;

pub fn authorized(config: &RootConfig, peer_uid: u32) -> bool {
    peer_uid == 0 || peer_uid == config.uid
}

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

pub fn boot_main(shadow: bool) -> ExitCode {
    boot::run_boot(Path::new("/"), shadow);
    ExitCode::SUCCESS
}
