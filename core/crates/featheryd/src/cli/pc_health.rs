//! `pc-health` is a request to the daemon for a health round: a single implementation, with
//! the printed report, the exit codes and `--notify` preserved.

use featheryone::protocol::{Reply, Request};

use super::client::{self, ClientError};

pub fn run(args: &[String]) -> u8 {
    let notify = args.iter().any(|arg| arg == "--notify");
    match client::request(Request::HealthRun { notify }) {
        Ok(Reply::HealthRun { report, exit }) => {
            println!("{report}");
            exit
        }
        Ok(other) => {
            eprintln!("pc-health: unexpected reply from featheryd: {other:?}");
            2
        }
        Err(e @ (ClientError::NotRunning(_) | ClientError::NoRuntimeDir)) => {
            eprintln!("pc-health: {e}");
            eprintln!("  how to fix: systemctl --user start featheryd.service");
            eprintln!("  log: journalctl --user -u featheryd.service -b");
            2
        }
        Err(e) => {
            eprintln!("pc-health: {e}");
            2
        }
    }
}
