//! The questions asked once the server answers: the music library and the opt-in settings.

use anyhow::Result;
use std::io::{BufRead, Write};
use std::time::Duration;

use super::keys::{get_by_key, set_by_key};
use super::prompt::{ask, ask_yes_no};
use crate::config::Config;
use crate::plex::models::Section;
use crate::plex::PlexClient;

const LIBRARY_WAIT: Duration = Duration::from_secs(5);

const OPT_INS: [(&str, &str); 3] = [
    ("plex.report_playback", "Send plays to Plex (play counts, last played)?"),
    (
        "plex.allow_writes",
        "Let shmc write to your server: ratings, radio, and creating and editing playlists?",
    ),
    ("ui.check_for_updates", "Check for updates automatically at start?"),
];

pub(super) async fn music_libraries(server: &str, token: &str) -> Option<Vec<Section>> {
    let client = PlexClient::new(server, token);
    tokio::time::timeout(LIBRARY_WAIT, client.music_sections()).await.ok()?.ok()
}

/// `None` when the server did not list its libraries.
pub(super) fn choose_library(
    cfg: &mut Config,
    server: &str,
    libraries: Option<&[Section]>,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    match libraries {
        Some([]) => writeln!(out, "  ! this server has no music library")?,
        Some(libraries) => return ask_library(cfg, libraries, input, out),
        None => {}
    }
    // The saved id only means something on the server it came from.
    if !cfg.plex.music_section.is_empty() && !same_server(&cfg.plex.server, server) {
        cfg.plex.music_section.clear();
        writeln!(out, "  ! the saved music library was on another server; using the first one")?;
    }
    Ok(())
}

pub(crate) fn same_server(a: &str, b: &str) -> bool {
    let parts = |s: &str| {
        let url = url::Url::parse(s.trim()).ok()?;
        Some((url.origin(), url.path().trim_end_matches('/').to_string()))
    };
    a == b || parts(a).is_some_and(|a| Some(a) == parts(b))
}

/// An empty `plex.music_section` already means the first library, so Enter keeps it empty.
fn ask_library(
    cfg: &mut Config,
    libraries: &[Section],
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    if libraries.len() < 2 {
        if !libraries.iter().any(|l| l.key == cfg.plex.music_section) {
            cfg.plex.music_section.clear();
        }
        return Ok(());
    }
    writeln!(out)?;
    for (i, library) in libraries.iter().enumerate() {
        writeln!(out, "  {}) {}", i + 1, library.title)?;
    }
    let current = libraries.iter().position(|l| l.key == cfg.plex.music_section).unwrap_or(0);
    let n = libraries.len();
    let pick = loop {
        match ask(input, out, "Music library", Some(&(current + 1).to_string()))?.parse::<usize>() {
            Ok(i) if (1..=n).contains(&i) => break i - 1,
            _ => writeln!(out, "  a number from 1 to {n}")?,
        }
    };
    if !(pick == 0 && cfg.plex.music_section.is_empty()) {
        cfg.plex.music_section = libraries[pick].key.clone();
    }
    Ok(())
}

pub(super) fn ask_opt_ins(
    cfg: &mut Config,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    writeln!(out)?;
    for (key, question) in OPT_INS {
        let on = get_by_key(cfg, key).and_then(|v| v.as_bool()).unwrap_or(false);
        let answer = ask_yes_no(input, out, question, on)?;
        set_by_key(cfg, key, toml::Value::Boolean(answer))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn library(key: &str, title: &str) -> Section {
        Section { key: key.into(), title: title.into() }
    }

    fn two_libraries() -> Vec<Section> {
        vec![library("3", "Music"), library("7", "Audiobooks")]
    }

    fn answer_library(cfg: &mut Config, libraries: &[Section], typed: &str) {
        ask_library(cfg, libraries, &mut Cursor::new(typed), &mut Vec::new()).unwrap();
    }

    fn answer_opt_ins(cfg: &mut Config, typed: &str) {
        ask_opt_ins(cfg, &mut Cursor::new(typed), &mut Vec::new()).unwrap();
    }

    #[test]
    fn yes_turns_an_opt_in_on_and_enter_leaves_it_off() {
        let mut cfg = Config::default();
        answer_opt_ins(&mut cfg, "y\n\ny\n");
        assert!(cfg.plex.report_playback);
        assert!(!cfg.plex.allow_writes);
        assert!(cfg.ui.check_for_updates);
    }

    #[test]
    fn a_re_run_keeps_an_earlier_yes() {
        let mut cfg = Config::default();
        cfg.plex.allow_writes = true;
        answer_opt_ins(&mut cfg, "\n\n");
        assert!(cfg.plex.allow_writes);
        assert!(!cfg.plex.report_playback);
    }

    #[test]
    fn picking_a_library_writes_its_id() {
        let mut cfg = Config::default();
        answer_library(&mut cfg, &two_libraries(), "2\n");
        assert_eq!(cfg.plex.music_section, "7");
    }

    #[test]
    fn enter_keeps_the_current_library() {
        let mut cfg = Config::default();
        answer_library(&mut cfg, &two_libraries(), "\n");
        assert_eq!(cfg.plex.music_section, "");

        cfg.plex.music_section = "7".into();
        answer_library(&mut cfg, &two_libraries(), "\n");
        assert_eq!(cfg.plex.music_section, "7");
    }

    #[test]
    fn another_server_without_a_list_drops_the_saved_library() {
        let same = ["http://a:32400", "http://A:32400/", " http://a:32400"];
        let answers = same.map(|s| (s, "7")).into_iter().chain([("http://b:32400", "")]);
        for (server, kept) in answers {
            for libraries in [None, Some(&[][..])] {
                let mut cfg = Config::default();
                cfg.plex.server = "http://a:32400".into();
                cfg.plex.music_section = "7".into();
                let (mut input, mut out) = (Cursor::new(""), Vec::new());
                choose_library(&mut cfg, server, libraries, &mut input, &mut out).unwrap();
                assert_eq!(cfg.plex.music_section, kept, "{server}");
                let said = String::from_utf8(out).unwrap().contains("another server");
                assert_eq!(said, kept.is_empty(), "{server}");
            }
        }
    }

    #[test]
    fn one_library_asks_nothing() {
        let mut cfg = Config::default();
        let mut out = Vec::new();
        ask_library(&mut cfg, &[library("3", "Music")], &mut Cursor::new(""), &mut out).unwrap();
        assert!(out.is_empty());
        assert_eq!(cfg.plex.music_section, "");
    }

    #[test]
    fn one_library_replaces_an_id_from_another_server() {
        let mut cfg = Config::default();
        for (saved, kept) in [("9", ""), ("3", "3")] {
            cfg.plex.music_section = saved.into();
            answer_library(&mut cfg, &[library("3", "Music")], "");
            assert_eq!(cfg.plex.music_section, kept);
        }
    }
}
