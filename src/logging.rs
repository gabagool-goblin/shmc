//! `shmc.log`: private, redacted and rotated at startup.

use shmc::{cache, config, redact};
use tracing_subscriber::EnvFilter;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

struct RedactedLog<W>(W);

impl<W: std::io::Write> std::io::Write for RedactedLog<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let text = redact::redact_secrets(&text);
        let (body, tail) = match text.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (text.as_str(), ""),
        };
        // one write, so lines from other threads cannot land inside it
        let line = redact::escape_field(body) + tail;
        std::io::Write::write_all(&mut self.0, line.as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.0)
    }
}

pub fn init() {
    let Some(log_path) = config::usable_log_dir().map(|dir| dir.join("shmc.log")) else {
        return;
    };
    if std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES {
        let rotated = log_path.with_extension("log.1");
        let _ = std::fs::rename(&log_path, &rotated);
        let _ = cache::set_private(&rotated);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(concat!(env!("CARGO_CRATE_NAME"), "=info"))),
        )
        .with_writer(move || {
            let file = cache::open_private(&log_path, true)
                .unwrap_or_else(|_| std::fs::File::create("/dev/null").expect("/dev/null"));
            RedactedLog(file)
        })
        .with_ansi(false)
        // Its report of a failed write goes to stderr, over the player.
        .log_internal_errors(false)
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_writer_redacts_tokens() {
        use std::io::Write;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("shmc.log");
        let mut log = RedactedLog(std::fs::File::create(&path).expect("create log"));
        writeln!(log, "GET http://plex/x?X-Plex-Token=SECRETTOKEN123").expect("write");
        writeln!(log, "plain line").expect("write");
        log.flush().expect("flush");

        let text = std::fs::read_to_string(&path).expect("read back");
        assert!(!text.contains("SECRETTOKEN123"), "{text}");
        assert!(text.contains("X-Plex-Token=<redacted>"), "{text}");
        assert!(text.contains("plain line"), "{text}");
        assert_eq!(text.lines().count(), 2, "one event per line: {text}");
    }

    #[test]
    fn log_event_is_one_write() {
        use std::io::Write;

        struct Writes(Vec<Vec<u8>>);
        impl Write for Writes {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.push(buf.to_vec());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut log = RedactedLog(Writes(Vec::new()));
        log.write_all(b"WARN transport error, retrying attempt=2\n").expect("write");
        assert_eq!(
            log.0 .0,
            vec![b"WARN transport error, retrying attempt=2\n".to_vec()],
            "line and newline must reach the file together"
        );
    }

    #[test]
    fn newline_in_log_message_cannot_forge_line() {
        use std::io::Write;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("shmc.log");
        let mut log = RedactedLog(std::fs::File::create(&path).expect("create log"));
        writeln!(log, "track=Night\nMix level=warn forged").expect("write");
        log.flush().expect("flush");

        let text = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("Night\\nMix"), "{text}");
        assert!(text.ends_with('\n'), "the event's own newline stays: {text:?}");
    }
}
