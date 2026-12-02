use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("invalid module name: {0:?}")]
    BadModule(String),
    #[error("{}: corrupted state ({message})", path.display())]
    Corrupt { path: PathBuf, message: String },
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Clone)]
pub struct StateDir {
    root: PathBuf,
}

impl StateDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self, module: &str) -> Result<PathBuf, StateError> {
        let valid = !module.is_empty()
            && !module.starts_with('.')
            && module
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(StateError::BadModule(module.to_owned()));
        }
        Ok(self.root.join(format!("{module}.json")))
    }

    pub fn load<T: DeserializeOwned + Default>(&self, module: &str) -> Result<T, StateError> {
        let path = self.path(module)?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
            Err(source) => return Err(StateError::Io { path, source }),
        };
        serde_json::from_str(&text).map_err(|e| StateError::Corrupt {
            path,
            message: e.to_string(),
        })
    }

    pub fn save<T: Serialize>(&self, module: &str, value: &T) -> Result<(), StateError> {
        let path = self.path(module)?;
        let io_err = |source| StateError::Io {
            path: path.clone(),
            source,
        };
        fs::create_dir_all(&self.root).map_err(io_err)?;
        let tmp = self
            .root
            .join(format!(".{module}.json.{}.tmp", std::process::id()));
        let written = write_json(&tmp, value).and_then(|()| fs::rename(&tmp, &path));
        if let Err(source) = written {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(source));
        }
        File::open(&self.root)
            .and_then(|dir| dir.sync_all())
            .map_err(io_err)
    }
}

fn write_json<T: Serialize>(tmp: &Path, value: &T) -> io::Result<()> {
    let file = File::create(tmp)?;
    let mut out = BufWriter::new(file);
    serde_json::to_writer_pretty(&mut out, value)?;
    out.write_all(b"\n")?;
    let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.sync_all()
}
