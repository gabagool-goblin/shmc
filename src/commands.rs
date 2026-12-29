//! The commands that print and exit: `config --check`, `cache` and `log`.

use anyhow::{bail, Context, Result};
use shmc::{cache, config, doctor, redact};
use std::path::Path;

pub fn check_config(rt: &tokio::runtime::Runtime, cfg: &config::Config, path: &Path) -> Result<()> {
    let report = rt.block_on(doctor::collect(cfg, path, true));
    to_stdout(|out| out.write_all(report.render("shmc config --check").as_bytes()))?;
    std::process::exit(i32::from(report.failures > 0));
}

const NO_LOG_DIR: &str = "no private directory for the logs";

pub fn cache_command(rest: &[String]) -> Result<()> {
    let Some(root) = config::cache_dir() else {
        bail!(config::NO_HOME);
    };
    let heading = format!("shmc cache\n  path: {}", root.display());

    if rest.iter().any(|a| a == "clear") {
        let freed = cache::clear_art().context("clearing the album art cache")?;
        let freed = cache::human_bytes(freed);
        return to_stdout(|out| writeln!(out, "{heading}\n  cleared album art, freed {freed}"));
    }

    let art = cache::dir_stats(&root.join("art"));
    let total = cache::dir_stats(&root);
    to_stdout(|out| {
        writeln!(out, "{heading}")?;
        writeln!(out, "  album art: {} files, {}", art.files, cache::human_bytes(art.bytes))?;
        writeln!(out, "  total:     {} files, {}", total.files, cache::human_bytes(total.bytes))?;
        if let Some(logs) = config::usable_log_dir() {
            let size = |name| std::fs::metadata(logs.join(name)).map_or(0, |m| m.len());
            let (log, mpv_log) = (size("shmc.log"), size("mpv.log"));
            writeln!(out, "  logs:      {}", logs.display())?;
            writeln!(
                out,
                "             {} (shmc.log {} + mpv.log {})",
                cache::human_bytes(log + mpv_log),
                cache::human_bytes(log),
                cache::human_bytes(mpv_log)
            )?;
        } else {
            writeln!(out, "  logs:      {NO_LOG_DIR}")?;
        }
        writeln!(out, "\n  'shmc cache clear' empties it")
    })
}

pub fn log_command(rest: &[String]) -> Result<()> {
    let lines: usize = rest.iter().filter_map(|a| a.parse().ok()).next().unwrap_or(60);
    let root = config::usable_log_dir().context(NO_LOG_DIR)?;
    to_stdout(|out| {
        for name in ["shmc.log", "mpv.log"] {
            let path = root.join(name);
            writeln!(out, "== {} ({}) ==", path.display(), name)?;
            match log_tail(&path, lines) {
                Ok(tail) => {
                    for line in &tail {
                        writeln!(out, "{line}")?;
                    }
                }
                Err(e) => writeln!(out, "  (cannot read: {e})")?,
            }
            writeln!(out)?;
        }
        Ok(())
    })
}

pub fn to_stdout(write: impl FnOnce(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    match write(&mut std::io::stdout().lock()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Into::into),
    }
}

/// mpv logs file names and tags as they are: not always UTF-8, and with any control codes.
fn log_tail(path: &Path, lines: usize) -> std::io::Result<Vec<String>> {
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let text = redact::redact_secrets(&text);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    Ok(all[start..].iter().map(|l| redact::escape_field(l)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shmc_log_handles_invalid_utf8_redacts_and_escapes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mpv.log");
        let mut bytes = b"opening \xff\xfe.flac\n".to_vec();
        bytes.extend_from_slice(b"GET http://plex/x?X-Plex-Token=SECRETTOKEN123\n");
        bytes.extend_from_slice(b"[display-tags]  Title: a\x1b[31mb\n");
        std::fs::write(&path, bytes).expect("write");

        let tail = log_tail(&path, 10).expect("an odd byte must not hide the log");
        assert_eq!(tail.len(), 3);
        let all = tail.join("\n");
        assert!(!all.contains("SECRETTOKEN123"), "{all}");
        assert!(all.contains("opening"), "{all}");
        assert!(!all.contains('\u{1b}'), "{all:?}");
    }
}
