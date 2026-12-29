//! Notices a saved config while the player runs.

use super::Config;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// An atomic save gives the file a new inode.
#[derive(Clone, PartialEq)]
pub struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    inode: u64,
}

/// `None` when there is no such file.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp { len: meta.len(), modified: meta.modified().ok(), inode: meta.ino() })
}

/// Calls `changed` with the file once a change has held for one poll, until it returns false.
/// `read` is the file's stamp from just before it was read.
pub fn watch(
    path: PathBuf,
    read: Option<Stamp>,
    every: Duration,
    mut changed: impl FnMut(anyhow::Result<Config>) -> bool + Send + 'static,
) {
    let mut watcher = Watcher::new(path, read);
    std::thread::spawn(move || loop {
        std::thread::sleep(every);
        if let Some(read) = watcher.poll() {
            if !changed(read) {
                break;
            }
        }
    });
}

struct Watcher {
    path: PathBuf,
    read: Option<Stamp>,
    seen: Option<Stamp>,
}

impl Watcher {
    fn new(path: PathBuf, read: Option<Stamp>) -> Self {
        Self { path, seen: read.clone(), read }
    }

    /// The file, once a change has looked the same on two polls in a row.
    fn poll(&mut self) -> Option<anyhow::Result<Config>> {
        let now = stamp(&self.path)?;
        if self.seen.as_ref() != Some(&now) {
            self.seen = Some(now);
            return None;
        }
        if self.read == self.seen {
            return None;
        }
        self.read = self.seen.clone();
        Some(Config::read(&self.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrolloff(w: &mut Watcher) -> Option<Result<usize, String>> {
        w.poll().map(|r| r.map(|c| c.ui.scrolloff).map_err(|e| e.to_string()))
    }

    #[test]
    fn a_saved_file_is_read_once_and_an_untouched_one_never() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\nscrolloff = 3\n").unwrap();
        let mut w = Watcher::new(path.clone(), stamp(&path));
        assert_eq!(scrolloff(&mut w), None, "untouched");
        assert_eq!(scrolloff(&mut w), None, "untouched");

        crate::cache::write_private_atomic(&path, b"[ui]\nscrolloff = 9\n").unwrap();
        assert_eq!(scrolloff(&mut w), None, "not held for a poll yet");
        assert_eq!(scrolloff(&mut w), Some(Ok(9)));
        assert_eq!(scrolloff(&mut w), None, "read once");

        std::fs::write(&path, "[ui]\nscrolloff = \"many\"\n").unwrap();
        scrolloff(&mut w);
        let err = scrolloff(&mut w).unwrap().unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn a_change_made_before_the_watch_starts_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\nscrolloff = 3\n").unwrap();
        let read = stamp(&path);
        std::fs::write(&path, "[ui]\nscrolloff = 12\n").unwrap();
        let mut w = Watcher::new(path, read);
        assert_eq!([scrolloff(&mut w), scrolloff(&mut w)], [None, Some(Ok(12))]);
    }

    #[test]
    fn a_file_still_being_written_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[ui]\nscrolloff = 3\n").unwrap();
        let mut w = Watcher::new(path.clone(), stamp(&path));
        std::fs::write(&path, "[ui]\n").unwrap();
        assert_eq!(scrolloff(&mut w), None);
        std::fs::write(&path, "[ui]\nscrolloff = 9\n").unwrap();
        assert_eq!(scrolloff(&mut w), None);
        assert_eq!(scrolloff(&mut w), Some(Ok(9)));
    }
}
