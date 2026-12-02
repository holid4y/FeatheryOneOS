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

    StatusSource,

    NotifyQueue,
}

pub struct FileWatch {
    events: EventStream<Vec<u8>>,
    watches: Watches,
    files: HashMap<WatchDescriptor, Vec<(OsString, Watched)>>,
}

impl FileWatch {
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

    pub fn add(&mut self, file: &Path, what: Watched) -> io::Result<()> {
        let dir = file.parent().unwrap_or(Path::new("."));
        let name = file.file_name().map(OsString::from).unwrap_or_default();

        let wd = self.watches.add(
            dir,
            WatchMask::CLOSE_WRITE
                | WatchMask::MOVED_TO
                | WatchMask::MOVED_FROM
                | WatchMask::DELETE,
        )?;
        self.files.entry(wd).or_default().push((name, what));
        Ok(())
    }

    pub async fn next(&mut self) -> io::Result<Watched> {
        loop {
            let event = match self.events.next().await {
                Some(event) => event?,
                None => return Err(io::Error::other("inotify ended")),
            };
            let hit = self.files.get(&event.wd).and_then(|files| {
                files
                    .iter()
                    .find(|(name, _)| event.name.as_deref() == Some(name.as_os_str()))
            });
            if let Some((_, what)) = hit {
                return Ok(*what);
            }
        }
    }
}
