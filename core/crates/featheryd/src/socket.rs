//! Socket local do daemon (`$XDG_RUNTIME_DIR/featheryone/featheryd.sock`).

use std::cell::RefCell;
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::rc::Rc;

use featheryone::log::{log, Priority};
use featheryone::notify::Notice;
use featheryone::protocol::{
    decode_request, Envelope, FailingRule, IntegrityFinding, Reply, Request,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::{notify_service, Core, DaemonError};

/// Opens the socket. A socket that still accepts connections belongs to another running
/// daemon; one that does not is left over from a dead daemon and can be replaced.
pub fn bind(path: &Path) -> Result<UnixListener, DaemonError> {
    if let Some(dir) = path.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(DaemonError::io(format!("create {}", dir.display())))?;
    }
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(DaemonError::AlreadyRunning(path.to_owned()));
        }
        fs::remove_file(path).map_err(DaemonError::io(format!("remove {}", path.display())))?;
    }
    UnixListener::bind(path).map_err(DaemonError::io(format!("open {}", path.display())))
}

async fn handle(request: Request, core: &Rc<RefCell<Core>>) -> Reply {
    match request {
        Request::Ping => Reply::Pong,
        Request::StreamStatus => crate::stream_audio::status(&core.borrow()),
        Request::StreamChoose { app, choice } => {
            crate::stream_audio::choose(&mut core.borrow_mut(), &app, choice)
        }
        Request::ShadowHistory => Reply::ShadowHistory {
            today: crate::shadow::today(),
            history: core.borrow().shadow_history.clone(),
        },
        Request::IntegrityStatus => {
            let core = core.borrow();
            Reply::IntegrityStatus {
                at: crate::integrity_daily::at_of(core.integrity_daily.last),
                findings: core
                    .integrity_daily
                    .findings
                    .iter()
                    .map(|finding| IntegrityFinding {
                        cause: finding.cause.clone(),
                        problem: finding.problem.clone(),
                        fix: finding.fix.clone(),
                    })
                    .collect(),
                failing: core
                    .integrity_daily
                    .attempts
                    .iter()
                    .filter(|(_, attempts)| attempts.is_failing())
                    .map(|(cause, attempts)| FailingRule {
                        cause: cause.clone(),
                        consecutive: attempts.consecutive,
                    })
                    .collect(),
            }
        }
        Request::ManifestStatus => {
            let c = core.borrow();
            Reply::ManifestStatus {
                path: c.manifest_path.clone(),
                loaded: c.loaded,
                error: c.error.clone(),
                launchers: c
                    .manifest
                    .launchers
                    .iter()
                    .map(|l| l.name().to_owned())
                    .collect(),
            }
        }
        Request::Notify {
            level,
            title,
            body,
            app,
            icon,
            cause,
        } => {
            let app = app.unwrap_or_else(|| core.borrow().manifest.notify.app.clone());
            let notice = Notice {
                level,
                title,
                body,
                app,
                icon,
                cause,
            };
            notify_service::submit(core, notice).await
        }
        Request::NotifyFlush => Reply::Flushed {
            count: notify_service::flush(core).await,
        },
        Request::HealthRun { notify } => {
            let (report, exit) =
                crate::health::round(core.clone(), crate::health::Trigger::Cli { notify }).await;
            Reply::HealthRun { report, exit }
        }
        Request::DaemonInfo => {
            let c = core.borrow();
            Reply::DaemonInfo {
                version: env!("CARGO_PKG_VERSION").into(),
                shadow: c.shadow,
                pid: std::process::id(),
                started: c.started.clone(),
            }
        }
        Request::GameStatus => {
            let game = core.borrow().game;
            Reply::Game {
                known: game.is_some(),
                open: game == Some(true),
            }
        }
    }
}

pub async fn serve(stream: UnixStream, core: Rc<RefCell<Core>>) {
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let reply = match decode_request(&line) {
            Ok(request) => handle(request, &core).await,
            Err(message) => Reply::Error { message },
        };
        let mut out = match serde_json::to_string(&Envelope::new(reply)) {
            Ok(out) => out,
            Err(e) => {
                log(
                    Priority::Error,
                    "core",
                    "socket.reply-unserializable",
                    &format!("reply that cannot be serialized: {e}"),
                );
                break;
            }
        };
        out.push('\n');
        if write.write_all(out.as_bytes()).await.is_err() {
            break;
        }
    }
}
