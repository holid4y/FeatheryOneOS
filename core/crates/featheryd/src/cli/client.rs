use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use featheryone::protocol::{Envelope, Reply, Request};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("missing environment variable XDG_RUNTIME_DIR")]
    NoRuntimeDir,
    #[error("featheryd is not running (socket {})", .0.display())]
    NotRunning(PathBuf),
    #[error("talking to featheryd failed: {0}")]
    Io(#[from] io::Error),
    #[error("invalid response from featheryd: {0}")]
    Protocol(#[from] serde_json::Error),
}

pub fn socket() -> Result<PathBuf, ClientError> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| featheryone::protocol::socket_path(&PathBuf::from(dir)))
        .ok_or(ClientError::NoRuntimeDir)
}

pub fn request(request: Request) -> Result<Reply, ClientError> {
    let path = socket()?;
    let mut stream = UnixStream::connect(&path).map_err(|_| ClientError::NotRunning(path))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut line = serde_json::to_string(&Envelope::new(request))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(serde_json::from_str::<Envelope<Reply>>(&answer)?.body)
}
