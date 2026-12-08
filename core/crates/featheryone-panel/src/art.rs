//! Cover art: the active player's `mpris:artUrl` becomes a file served to the tablet. The real
//! address (local path or internet URL) never leaves the PC; the tablet only sees a key that
//! changes along with the cover.

use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::process::Command;

use crate::sha256::sha256_hex;

/// Largest accepted cover. Player covers stay well below this (Spotify: 640x640, ~60 KB).
pub const MAX_ART: usize = 8 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The key the tablet sees: it changes when the cover address changes.
pub fn key(url: &str) -> String {
    sha256_hex(url.as_bytes())[..16].to_owned()
}

/// The type from the file header; only formats Android 5.1 can decode.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else {
        None
    }
}

/// `file:///path%20with%20space` becomes the local path.
pub fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Art {
    pub content_type: &'static str,
    pub bytes: Arc<Vec<u8>>,
}

async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = file_path(url) {
        let read = tokio::task::spawn_blocking(move || {
            if std::fs::metadata(&path)?.len() > MAX_ART as u64 {
                return Err(std::io::Error::other("cover is too large"));
            }
            std::fs::read(&path)
        });
        return read
            .await
            .map_err(|e| format!("local cover: {e}"))?
            .map_err(|e| format!("local cover: {e}"));
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("unsupported cover address".into());
    }
    let output = Command::new("curl")
        .args(["-sfL", "--proto", "=http,https", "--max-time", "10"])
        .args(["--max-filesize", &MAX_ART.to_string(), "--", url])
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(FETCH_TIMEOUT + Duration::from_secs(2), output)
        .await
        .map_err(|_| "the cover did not download in time".to_owned())?
        .map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(format!("curl exited with {}", output.status));
    }
    Ok(output.stdout)
}

/// Keeps only the last cover: the tablet asks for the same one repeatedly (reconnects), never a history.
#[derive(Default)]
pub struct ArtCache {
    last: Mutex<Option<(String, Art)>>,
}

impl ArtCache {
    pub async fn get(&self, url: &str) -> Result<Art, String> {
        if let Some((cached, art)) = &*self.last.lock().unwrap_or_else(PoisonError::into_inner) {
            if cached == url {
                return Ok(art.clone());
            }
        }
        let bytes = fetch(url).await?;
        if bytes.len() > MAX_ART {
            return Err("cover is too large".into());
        }
        let content_type = sniff(&bytes).ok_or("the cover is not a known image format")?;
        let art = Art {
            content_type,
            bytes: Arc::new(bytes),
        };
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((url.to_owned(), art.clone()));
        Ok(art)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_are_decoded_and_others_are_not_paths() {
        assert_eq!(
            file_path("file:///tmp/new%20cover.jpg"),
            Some(PathBuf::from("/tmp/new cover.jpg"))
        );
        assert_eq!(
            file_path("file://localhost/a/b.png"),
            Some(PathBuf::from("/a/b.png"))
        );
        assert_eq!(file_path("https://i.scdn.co/image/x"), None);
        assert_eq!(file_path("file://relative"), None);
        assert_eq!(
            file_path("file:///broken%2"),
            Some(PathBuf::from("/broken%2"))
        );
    }

    #[test]
    fn sniff_knows_the_formats_android_decodes() {
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"<html>"), None);
    }

    #[test]
    fn key_is_short_and_follows_the_url() {
        assert_eq!(key("a").len(), 16);
        assert_ne!(key("a"), key("b"));
        assert_eq!(key("a"), key("a"));
    }

    #[tokio::test]
    async fn cache_reads_a_local_cover_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\ndata").unwrap();
        let url = format!("file://{}", path.display());
        let cache = ArtCache::default();
        let art = cache.get(&url).await.unwrap();
        assert_eq!(art.content_type, "image/png");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cache.get(&url).await.unwrap(), art, "served from the cache");
        assert!(cache.get("file:///does/not/exist.png").await.is_err());
        assert!(cache.get("ftp://x/y").await.is_err());
    }
}
