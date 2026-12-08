//! File watcher for the daemon. It watches directories, not files: anything that saves
//! atomically replaces the file (rename), and a watch on the file would die with the old one.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;

use futures_util::StreamExt;
use inotify::{EventStream, Inotify, WatchDescriptor, WatchMask, Watches};

use crate::DaemonError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watched {
    Manifest,
    /// One of the files `feathery status` reads.
    StatusSource,
    /// The `featheryone-notify` notice queue.
    NotifyQueue,
    /// The legacy `pc-health` `problems.json`: each of its rounds is compared in shadow mode.
    HealthProblems,
    /// Caelestia's `scheme.json`: the tablet panel's palette.
    PanelPalette,
    /// The PWSP slot list: the panel's soundboard.
    PanelSoundboard,
}

pub struct FileWatch<T> {
    events: EventStream<Vec<u8>>,
    watches: Watches,
    files: HashMap<WatchDescriptor, Vec<(Option<OsString>, T)>>,
}

impl<T: Copy> FileWatch<T> {
    pub fn new() -> Result<Self, DaemonError> {
        let inotify = Inotify::init().map_err(DaemonError::io("inotify"))?;
        let events = inotify
            .into_event_stream(vec![0u8; 4096])
            .map_err(DaemonError::io("inotify"))?;
        let watches = events.watches();
        Ok(Self {
            events,
            watches,
            files: HashMap::new(),
        })
    }

    /// Starts reporting when `file` is written, replaced or deleted. The directory must exist.
    pub fn add(&mut self, file: &Path, what: T) -> io::Result<()> {
        let dir = file.parent().unwrap_or(Path::new("."));
        let name = file.file_name().map(OsString::from).unwrap_or_default();
        // A direct write ends in CLOSE_WRITE; an atomic save, in MOVED_TO. No MODIFY: it arrives
        // mid-write and would make us read a half-written file.
        let wd = self.watches.add(
            dir,
            WatchMask::CLOSE_WRITE
                | WatchMask::MOVED_TO
                | WatchMask::MOVED_FROM
                | WatchMask::DELETE,
        )?;
        self.files.entry(wd).or_default().push((Some(name), what));
        Ok(())
    }

    /// Starts reporting when anything inside `dir` changes (the equivalent of the legacy units'
    /// `PathChanged`, for directories watched as a whole). The directory must exist.
    pub fn add_dir(&mut self, dir: &Path, what: T) -> io::Result<()> {
        let wd = self.watches.add(
            dir,
            WatchMask::CLOSE_WRITE
                | WatchMask::MOVED_TO
                | WatchMask::MOVED_FROM
                | WatchMask::DELETE
                | WatchMask::CREATE,
        )?;
        self.files.entry(wd).or_default().push((None, what));
        Ok(())
    }

    /// Waits until a watched file changes and says which one it was.
    pub async fn next(&mut self) -> io::Result<T> {
        loop {
            let event = match self.events.next().await {
                Some(event) => event?,
                None => return Err(io::Error::other("inotify closed")),
            };
            let hit = self.files.get(&event.wd).and_then(|files| {
                files.iter().find(|(name, _)| match name {
                    None => true,
                    Some(want) => event.name.as_deref() == Some(want.as_os_str()),
                })
            });
            if let Some((_, what)) = hit {
                return Ok(*what);
            }
        }
    }
}
