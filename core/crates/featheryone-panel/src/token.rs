//! The panel tokens: 32 random bytes per device, delivered only through the `am start` extras and
//! stored on disk only as SHA-256, in `devices.json` (0600, atomic write).

use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sha256::sha256_hex;

const TOKEN_BYTES: usize = 32;
const FILE_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}: unreadable devices file ({message})", path.display())]
    Corrupt { path: PathBuf, message: String },
    #[error("no random bytes from the system: {0}")]
    Random(#[source] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    serial: String,
    sha256: String,
    created: String,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    devices: Vec<Entry>,
}

/// URL-safe base64 (RFC 4648 §5), without padding.
pub fn base64url(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    out
}

/// A new token: 32 bytes from `/dev/urandom` as base64url (43 characters).
pub fn random_token() -> Result<String, TokenError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(TokenError::Random)?;
    Ok(base64url(&bytes))
}

/// Comparison that does not exit at the first differing byte.
fn same_hash(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

/// The known devices. The token text only exists here, in memory, from when it was generated in
/// this run: after the daemon restarts only the hash is left, so the device gets a new token
/// (the old one stops working).
#[derive(Debug)]
pub struct TokenStore {
    path: PathBuf,
    entries: Vec<Entry>,
    issued: HashMap<String, String>,
}

impl TokenStore {
    /// With no file yet, the list is empty.
    pub fn open(path: &Path) -> Result<Self, TokenError> {
        let entries = match fs::read_to_string(path) {
            Ok(text) => {
                let parsed: FileFormat =
                    serde_json::from_str(&text).map_err(|e| TokenError::Corrupt {
                        path: path.into(),
                        message: e.to_string(),
                    })?;
                if parsed.version != FILE_VERSION {
                    return Err(TokenError::Corrupt {
                        path: path.into(),
                        message: format!("unknown version {}", parsed.version),
                    });
                }
                parsed.devices
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(source) => {
                return Err(TokenError::Io {
                    path: path.into(),
                    source,
                })
            }
        };
        Ok(Self::with_entries(path, entries))
    }

    /// An empty list that writes to `path`, for when the existing file cannot be read.
    pub fn empty(path: &Path) -> Self {
        Self::with_entries(path, Vec::new())
    }

    fn with_entries(path: &Path, entries: Vec<Entry>) -> Self {
        Self {
            path: path.into(),
            entries,
            issued: HashMap::new(),
        }
    }

    /// This device's token generated in this run, if any.
    pub fn current(&self, serial: &str) -> Option<&str> {
        self.issued.get(serial).map(String::as_str)
    }

    /// Generates a new token for the device, replaces its hash on disk and returns the text.
    pub fn rotate(&mut self, serial: &str, created: &str) -> Result<String, TokenError> {
        let token = random_token()?;
        self.install(serial, token.clone(), created)?;
        Ok(token)
    }

    fn install(&mut self, serial: &str, token: String, created: &str) -> Result<(), TokenError> {
        let entry = Entry {
            serial: serial.to_owned(),
            sha256: sha256_hex(token.as_bytes()),
            created: created.to_owned(),
        };
        let previous = self.entries.clone();
        match self.entries.iter_mut().find(|e| e.serial == serial) {
            Some(existing) => *existing = entry,
            None => self.entries.push(entry),
        }
        if let Err(e) = self.save() {
            self.entries = previous;
            return Err(e);
        }
        self.issued.insert(serial.to_owned(), token);
        Ok(())
    }

    /// The serial of the device that owns the token, or `None` if no device has it.
    pub fn verify(&self, token: &str) -> Option<&str> {
        let hash = sha256_hex(token.as_bytes());
        // Walk all of them, without stopping at the first, so the timing does not reveal which
        // device matched.
        let mut found = None;
        for entry in &self.entries {
            if same_hash(&entry.sha256, &hash) {
                found = Some(entry.serial.as_str());
            }
        }
        found
    }

    /// Writes to a temporary file in the same directory (0600, fsync) and renames it over the final
    /// one.
    fn save(&self) -> Result<(), TokenError> {
        let io_err = |source| TokenError::Io {
            path: self.path.clone(),
            source,
        };
        let dir = self.path.parent().unwrap_or(Path::new("."));
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(io_err)?;
        let body = serde_json::to_string_pretty(&FileFormat {
            version: FILE_VERSION,
            devices: self.entries.clone(),
        })
        .map_err(|e| io_err(io::Error::other(e)))?;
        let tmp = dir.join(format!(".devices.json.{}.tmp", std::process::id()));
        let written = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(body.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            fs::rename(&tmp, &self.path)?;
            File::open(dir)?.sync_all()
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(io_err(e));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn store(dir: &tempfile::TempDir) -> TokenStore {
        TokenStore::open(&dir.path().join("panel/devices.json")).unwrap()
    }

    #[test]
    fn base64url_matches_rfc_vectors_without_padding() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(b"foob"), "Zm9vYg");
        assert_eq!(base64url(&[0xfb, 0xff, 0xfe]), "-__-");
    }

    #[test]
    fn random_tokens_are_43_url_safe_chars_and_differ() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn rotate_stores_only_the_hash_with_mode_0600() {
        let dir = tempfile::tempdir().unwrap();
        let mut tokens = store(&dir);
        let token = tokens.rotate("SERIAL1", "2025-01-01T10:00:00").unwrap();
        let path = dir.path().join("panel/devices.json");
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token), "the token text never goes to disk");
        assert!(text.contains(&sha256_hex(token.as_bytes())));
        assert!(text.contains("SERIAL1") && text.contains("2025-01-01T10:00:00"));
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(tokens.current("SERIAL1"), Some(token.as_str()));
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            leftovers.len(),
            1,
            "no temporary file left behind: {leftovers:?}"
        );
    }

    #[test]
    fn verify_finds_the_device_and_refuses_others() {
        let dir = tempfile::tempdir().unwrap();
        let mut tokens = store(&dir);
        let one = tokens.rotate("A", "t").unwrap();
        let two = tokens.rotate("B", "t").unwrap();
        assert_eq!(tokens.verify(&one), Some("A"));
        assert_eq!(tokens.verify(&two), Some("B"));
        assert_eq!(tokens.verify("nothing"), None);
        assert_eq!(tokens.verify(""), None);
    }

    #[test]
    fn rotating_again_invalidates_the_old_token() {
        let dir = tempfile::tempdir().unwrap();
        let mut tokens = store(&dir);
        let old = tokens.rotate("A", "t1").unwrap();
        let new = tokens.rotate("A", "t2").unwrap();
        assert_eq!(tokens.verify(&old), None);
        assert_eq!(tokens.verify(&new), Some("A"));
        let text = fs::read_to_string(dir.path().join("panel/devices.json")).unwrap();
        assert_eq!(text.matches("\"serial\"").count(), 1);
    }

    #[test]
    fn reopening_keeps_hashes_but_not_the_plain_token() {
        let dir = tempfile::tempdir().unwrap();
        let token = store(&dir).rotate("A", "t").unwrap();
        let again = store(&dir);
        assert_eq!(again.verify(&token), Some("A"));
        assert_eq!(again.current("A"), None);
    }

    #[test]
    fn corrupt_or_foreign_version_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        fs::write(&path, "{ not json").unwrap();
        assert!(matches!(
            TokenStore::open(&path),
            Err(TokenError::Corrupt { .. })
        ));
        fs::write(&path, r#"{"version":9,"devices":[]}"#).unwrap();
        assert!(matches!(
            TokenStore::open(&path),
            Err(TokenError::Corrupt { .. })
        ));
        let mut fresh = TokenStore::empty(&path);
        fresh.rotate("A", "t").unwrap();
        assert!(TokenStore::open(&path).is_ok());
    }

    #[test]
    fn a_failed_write_keeps_the_previous_list() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "x").unwrap();
        // The state "directory" is a file: the write fails and nothing is left half-written.
        let mut tokens = TokenStore::empty(&blocker.join("devices.json"));
        assert!(tokens.rotate("A", "t").is_err());
        assert_eq!(tokens.current("A"), None);
        assert!(tokens.entries.is_empty());
    }
}
