use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const CONFIG_PATH: &str = "/etc/featheryone/root.toml";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{}: does not exist", path.display())]
    Missing { path: PathBuf },
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}:{line}: {message}", path.display())]
    Invalid {
        path: PathBuf,
        line: usize,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootConfig {
    pub user: String,
    pub uid: u32,
}

pub fn load(path: &Path) -> Result<RootConfig, ConfigError> {
    let text = fs::read_to_string(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => ConfigError::Missing { path: path.into() },
        _ => ConfigError::Read {
            path: path.into(),
            source,
        },
    })?;
    let invalid = |span: Option<Range<usize>>, message: String| ConfigError::Invalid {
        path: path.into(),
        line: line_at(&text, span.map_or(0, |s| s.start)),
        message,
    };
    toml::from_str(&text).map_err(|e| invalid(e.span(), e.message().to_owned()))
}

fn line_at(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}
