//! mpv logs `loadfile` URLs with the token, so its log goes through a redacting FIFO.

use crate::redact::redact_secrets;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use tracing::warn;

pub(super) struct MpvLogPipe {
    pub(super) fifo: PathBuf,
    log: std::fs::File,
    reader: std::fs::File,
}

pub(super) fn mpv_log_pipe() -> Option<MpvLogPipe> {
    let dir = match crate::cache::try_ensure_cache_dir() {
        Ok(dir) => dir,
        Err(e) => {
            warn!(error = %e, "the cache dir is not private; mpv will not keep a log");
            return None;
        }
    };

    let log = crate::config::usable_log_dir()?.join("mpv.log");
    crate::cache::open_private(&log, false).ok()?;
    let log = crate::cache::open_private(&log, true).ok()?;

    remove_stale_pipes(&dir, STALE_PIPE_MAX_AGE);
    log_pipe_in(&dir, log)
}

fn log_pipe_in(dir: &Path, log: std::fs::File) -> Option<MpvLogPipe> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let fifo = dir.join(format!("mpv-{}-{}.pipe", std::process::id(), nonce()));
    let _ = std::fs::remove_file(&fifo);

    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is a valid NUL-terminated path.
    if unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } != 0 {
        warn!(
            path = %fifo.display(),
            error = %std::io::Error::last_os_error(),
            "cannot create the mpv log FIFO; mpv will not keep a log"
        );
        return None;
    }

    let reader =
        match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&fifo) {
            Ok(f) => f,
            Err(e) => {
                warn!(path = %fifo.display(), error = %e, "cannot open the mpv log FIFO");
                let _ = std::fs::remove_file(&fifo);
                return None;
            }
        };

    Some(MpvLogPipe { fifo, log, reader })
}

/// The returned flag says the reader is done.
pub(super) fn spawn_log_reader(pipe: MpvLogPipe) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    struct DoneOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for DoneOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    std::thread::spawn(move || {
        let _done = DoneOnDrop(flag);
        let MpvLogPipe { fifo, log: mut out, reader: held } = pipe;
        // `held` stays open until this returns, so mpv's own open never blocks.
        match std::fs::File::open(&fifo) {
            Ok(reader) => {
                drop(held);
                // Unlink now so a killed shmc leaves no FIFO behind.
                let _ = std::fs::remove_file(&fifo);
                copy_redacted(std::io::BufReader::new(reader), &mut out);
            }
            Err(e) => {
                warn!(path = %fifo.display(), error = %e, "cannot open the mpv log FIFO again");
                let polled = Polled { pipe: held, fifo: &fifo, connected: false };
                copy_redacted(std::io::BufReader::new(polled), &mut out);
                let _ = std::fs::remove_file(&fifo);
            }
        }
        let _ = out.flush();
    });
    done
}

const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Reads a non-blocking FIFO, which reports its end until mpv opens it. The FIFO must stay on
/// disk until then, or mpv writes a plain file there, token included.
struct Polled<'a> {
    pipe: std::fs::File,
    fifo: &'a Path,
    connected: bool,
}

impl Read for Polled<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            match self.pipe.read(buf) {
                Ok(0) if !self.connected && self.fifo.exists() => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => self.connected = true,
                other => {
                    self.connected = true;
                    return other;
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

/// mpv can log non-UTF-8 names, and a full pipe would block it.
fn copy_redacted(mut reader: impl BufRead, out: &mut impl Write) {
    let mut buf = Vec::new();
    let mut failed = false;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) if failed => {}
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                if let Err(e) = out.write_all(redact_secrets(&text).as_bytes()) {
                    warn!(error = %e, "cannot write the mpv log; discarding the rest");
                    failed = true;
                }
            }
            Err(e) => {
                warn!(error = %e, "reading the mpv log FIFO");
                break;
            }
        }
    }
}

/// A write-open frees a reader stuck in `open`.
pub(super) async fn abandon_log_pipe(fifo: &Path, done: &std::sync::atomic::AtomicBool) {
    use std::os::unix::fs::OpenOptionsExt;
    for _ in 0..50 {
        if done.load(Ordering::SeqCst) {
            break;
        }
        let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let _ = std::fs::remove_file(fifo);
}

/// The clock can be coarse, so a counter fills the low bits.
fn nonce() -> u128 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    (now << 8) | (seq & 0xFF)
}

/// A younger one may belong to a shmc that is still starting.
const STALE_PIPE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60);

fn remove_stale_pipes(dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("mpv-")
            && name.ends_with(".pipe")
            && touched_longer_ago_than(&entry.path(), now, max_age)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn touched_longer_ago_than(
    path: &Path,
    now: std::time::SystemTime,
    max_age: std::time::Duration,
) -> bool {
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else {
        return false;
    };
    match now.duration_since(modified) {
        Ok(age) => age > max_age,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_reader_keeps_draining_after_write_error() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk full"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let feed: Vec<u8> = (0..1000).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        let mut source = std::io::Cursor::new(feed.clone());
        copy_redacted(std::io::BufReader::with_capacity(64, &mut source), &mut Full);
        assert_eq!(source.position(), feed.len() as u64, "the pipe must be read to EOF");
    }

    #[test]
    fn a_pipe_that_cannot_be_opened_again_is_still_read() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: always succeeds.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("mpv.log");
        let pipe = log_pipe_in(tmp.path(), std::fs::File::create(&log).unwrap()).unwrap();
        let fifo = pipe.fifo.clone();
        std::fs::set_permissions(&fifo, std::fs::Permissions::from_mode(0o200)).unwrap();
        let done = spawn_log_reader(pipe);
        std::thread::sleep(std::time::Duration::from_millis(50));

        let mut mpv = std::fs::File::options().write(true).open(&fifo).expect("still a FIFO");
        // More than a pipe holds.
        std::thread::spawn(move || {
            for _ in 0..10_000 {
                writeln!(mpv, "http://x/y?X-Plex-Token=SECRET").unwrap();
            }
        });
        for _ in 0..500 {
            if done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.matches("X-Plex-Token=<redacted>").count(), 10_000);
        assert!(!text.contains("SECRET"));
    }

    #[test]
    fn only_old_log_pipes_are_swept() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("mpv-1-2.pipe");
        let fresh = tmp.path().join("mpv-3-4.pipe");
        let other = tmp.path().join("album.pipe");
        for f in [&old, &fresh, &other] {
            std::fs::write(f, b"").unwrap();
        }
        age_by(&old, std::time::Duration::from_secs(3600));
        age_by(&other, std::time::Duration::from_secs(3600));
        remove_stale_pipes(tmp.path(), STALE_PIPE_MAX_AGE);
        assert!(!old.exists(), "a stale log FIFO must be cleaned up");
        assert!(fresh.exists(), "a fresh one may belong to a starting mpv");
        assert!(other.exists(), "only our own names are swept");
    }

    fn age_by(path: &Path, age: std::time::Duration) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        let then = std::time::SystemTime::now().checked_sub(age).unwrap();
        file.set_modified(then).unwrap();
    }
}
