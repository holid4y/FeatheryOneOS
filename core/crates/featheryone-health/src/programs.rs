//! The external programs that are still called by absolute path, with `LANG=C` so their output
//! does not change language. `run` never fails: a spawn error or a timeout becomes exit code 1
//! with the message on stderr.

use std::path::Path;
use std::time::Duration;

use tokio::io::AsyncReadExt;

/// The result of a program: exit code, stdout and stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// Did the program succeed? Zero is yes, as with `pgrep`.
    pub fn success(&self) -> bool {
        self.exit == 0
    }
}

/// Runs the program; a spawn error or a timeout never propagates: it becomes exit code 1 with
/// the message on stderr.
pub async fn run(program: &Path, args: &[&str], deadline: Duration) -> Output {
    match spawn(program, args).await {
        Ok(mut child) => {
            let collected = async {
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let mut out = child.stdout.take();
                let mut err = child.stderr.take();
                // Read both without blocking: a process that fills one pipe while we wait on the
                // other cannot deadlock here.
                let read_err = async {
                    match err.as_mut() {
                        Some(err) => err.read_to_end(&mut stderr).await,
                        None => Ok(0),
                    }
                };
                let read_out = async {
                    match out.as_mut() {
                        Some(out) => out.read_to_end(&mut stdout).await,
                        None => Ok(0),
                    }
                };
                let _ = tokio::join!(read_out, read_err);
                let status = child.wait().await;
                Output {
                    exit: status.map(|s| s.code().unwrap_or(-1)).unwrap_or(1),
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                }
            };
            match tokio::time::timeout(deadline, collected).await {
                Ok(output) => output,
                Err(_) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    Output {
                        exit: 1,
                        stdout: String::new(),
                        stderr: format!("{program:?} did not finish within {deadline:?}"),
                    }
                }
            }
        }
        Err(e) => Output {
            exit: 1,
            stdout: String::new(),
            stderr: e.to_string(),
        },
    }
}

/// The spawned process: stdin closed, outputs captured, locale set to C.
async fn spawn(program: &Path, args: &[&str]) -> std::io::Result<tokio::process::Child> {
    tokio::process::Command::new(program)
        .args(args)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
}
