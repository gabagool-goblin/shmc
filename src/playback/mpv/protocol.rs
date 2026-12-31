//! mpv's JSON IPC: commands out, replies and events in.

use anyhow::Result;
use serde_json::{json, Value};
use std::path::PathBuf;

/// `title` becomes `media-title`; without it an untagged file shows the token URL.
#[derive(Debug, Clone)]
pub struct LoadItem {
    pub url: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Debug, Clone)]
pub enum MpvCmd {
    /// `loadfile replace`: `playlist-clear` would leave the playing entry behind.
    Play(Vec<LoadItem>),
    Append(Vec<LoadItem>),
    AddCover(PathBuf),
    Insert {
        index: usize,
        append_at: usize,
        items: Vec<LoadItem>,
    },
    PlayIndex(usize),
    Remove(usize),
    Clear,
    Stop,
    TogglePause,
    SetPause {
        paused: bool,
    },
    Next,
    Prev,
    SeekRel(f64),
    SeekAbs(f64),
    SetVolume(f64),
    SetLoop {
        property: &'static str,
        on: bool,
    },
    /// Move an entry so it ends at index `to`.
    Move {
        from: usize,
        to: usize,
    },
    SetGain {
        part: String,
        db: f64,
    },
    /// Forgets every gain; `off` stops the script from waiting for new ones.
    ResetGains {
        off: bool,
    },
    GetProperty {
        name: String,
        request_id: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    Toggle,
    Play,
    Pause,
    Stop,
    Next,
    Prev,
    Forward,
    Rewind,
    /// In ms.
    SeekBy(i64),
    /// In ms.
    SeekTo(u64),
}

/// mpv key name, message word, key.
pub(super) const MEDIA_KEYS: [(&str, &str, MediaKey); 10] = [
    ("PLAY", "toggle", MediaKey::Toggle),
    ("PAUSE", "toggle", MediaKey::Toggle),
    ("PLAYPAUSE", "toggle", MediaKey::Toggle),
    ("PLAYONLY", "play", MediaKey::Play),
    ("PAUSEONLY", "pause", MediaKey::Pause),
    ("STOP", "stop", MediaKey::Stop),
    ("NEXT", "next", MediaKey::Next),
    ("PREV", "prev", MediaKey::Prev),
    ("FORWARD", "forward", MediaKey::Forward),
    ("REWIND", "rewind", MediaKey::Rewind),
];

#[derive(Debug, Clone)]
pub enum MpvEvent {
    Property { name: String, value: Option<Value> },
    StartFile,
    EndFile { reason: String },
    Ready,
    MediaKey(MediaKey),
    FileLoaded,
    Shutdown,
}

pub(super) fn command_name(line: &str) -> String {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| {
            let command = v.get("command")?;
            let verb = command.get(0).or_else(|| command.get("name"))?;
            verb.as_str().map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".into())
}

/// mpv publishes the file's tags to macOS's Now Playing; an EDL's own tags replace them.
/// Without `no_clip`, a track ends at the length mpv first estimates; without `no_chapters`,
/// Now Playing gets the URL, token included, as a chapter title.
fn tagged(item: &LoadItem) -> String {
    let quoted = |s: &str| format!("%{}%{s}", s.len());
    let tags: String = [("artist", &item.artist), ("album", &item.album)]
        .iter()
        .filter(|(_, value)| !value.trim().is_empty())
        .map(|(name, value)| format!(",{name}={}", quoted(value)))
        .collect();
    if tags.is_empty() {
        return item.url.clone();
    }
    format!("edl://!no_clip;!no_chapters;!global_tags{tags};{}", quoted(&item.url))
}

/// Named arguments: mpv 0.38 put `index` before `options`.
fn loadfile_line(item: &LoadItem, flags: &str, tags: bool) -> String {
    let title = item.title.trim();
    let title = if title.is_empty() { "Untitled" } else { title };
    json!({"command": {
        "name": "loadfile",
        "url": if tags { tagged(item) } else { item.url.clone() },
        "flags": flags,
        "options": {"force-media-title": title},
    }})
    .to_string()
}

/// `tags` sends EDLs that carry the artist and album.
pub(super) fn cmd_to_lines(cmd: MpvCmd, tags: bool) -> Vec<String> {
    let v: Value = match cmd {
        MpvCmd::Play(items) => {
            return items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    loadfile_line(item, if i == 0 { "replace" } else { "append" }, tags)
                })
                .collect();
        }
        MpvCmd::Append(items) => {
            return items.iter().map(|item| loadfile_line(item, "append", tags)).collect();
        }
        MpvCmd::Insert { index, append_at, items } => {
            let mut lines: Vec<String> =
                items.iter().map(|item| loadfile_line(item, "append", tags)).collect();
            for (i, _) in items.iter().enumerate() {
                let from = append_at + i;
                let to = index + i;
                if from != to {
                    lines.push(json!({"command": ["playlist-move", from, to]}).to_string());
                }
            }
            return lines;
        }
        MpvCmd::AddCover(path) => {
            json!({"command": ["video-add", path.to_string_lossy(), "auto"]})
        }
        MpvCmd::PlayIndex(i) => json!({"command": ["playlist-play-index", i]}),
        MpvCmd::Remove(i) => json!({"command": ["playlist-remove", i]}),
        MpvCmd::Clear => json!({"command": ["playlist-clear"]}),
        MpvCmd::Stop => json!({"command": ["playlist-play-index", "none"]}),
        MpvCmd::TogglePause => json!({"command": ["cycle", "pause"]}),
        MpvCmd::SetPause { paused } => json!({"command": ["set_property", "pause", paused]}),
        MpvCmd::Next => json!({"command": ["playlist-next", "force"]}),
        MpvCmd::Prev => json!({"command": ["playlist-prev", "force"]}),
        MpvCmd::SeekRel(secs) => json!({"command": ["seek", secs, "relative+exact"]}),
        MpvCmd::SeekAbs(secs) => json!({"command": ["seek", secs, "absolute+exact"]}),
        MpvCmd::SetVolume(v) => json!({"command": ["set_property", "volume", v]}),
        MpvCmd::SetLoop { property, on } => json!({
            "command": ["set_property", property, if on { "inf" } else { "no" }]
        }),
        MpvCmd::Move { from, to } => {
            // mpv's target is an entry: moving forward lands one slot earlier.
            let target = if from < to { to + 1 } else { to };
            json!({"command": ["playlist-move", from, target]})
        }
        MpvCmd::SetGain { part, db } => {
            json!({"command": ["set_property", format!("user-data/shmc/gain/{part}"), db]})
        }
        MpvCmd::ResetGains { off } => {
            return vec![
                json!({"command": ["set_property", "user-data/shmc/gain", {}]}).to_string(),
                json!({"command": ["set_property", "user-data/shmc/off", off]}).to_string(),
            ];
        }
        MpvCmd::GetProperty { name, request_id } => {
            json!({"command": ["get_property", name], "request_id": request_id})
        }
    };
    vec![v.to_string()]
}

pub(super) fn parse_reply(line: &str) -> Option<(u64, Result<Value>)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let request_id = v.get("request_id")?.as_u64()?;
    match v.get("error").and_then(|e| e.as_str()) {
        Some("success") | None => {
            Some((request_id, Ok(v.get("data").cloned().unwrap_or(Value::Null))))
        }
        Some(other) => Some((request_id, Err(anyhow::anyhow!("mpv: {other}")))),
    }
}

pub(super) fn parse_event(line: &str) -> Option<MpvEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    match v.get("event")?.as_str()? {
        "property-change" => Some(MpvEvent::Property {
            name: v.get("name")?.as_str()?.to_string(),
            value: v.get("data").cloned(),
        }),
        "start-file" => Some(MpvEvent::StartFile),
        "end-file" => Some(MpvEvent::EndFile {
            reason: v.get("reason").and_then(|r| r.as_str()).unwrap_or("unknown").to_string(),
        }),
        "client-message" => {
            let args = v.get("args")?.as_array()?;
            if args.first()?.as_str()? != "shmc-media" {
                return None;
            }
            let word = args.get(1)?.as_str()?;
            MEDIA_KEYS.iter().find(|(_, w, _)| *w == word).map(|(_, _, k)| MpvEvent::MediaKey(*k))
        }
        "file-loaded" => Some(MpvEvent::FileLoaded),
        "shutdown" => Some(MpvEvent::Shutdown),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd_to_lines(cmd: MpvCmd) -> Vec<String> {
        super::cmd_to_lines(cmd, true)
    }

    #[test]
    fn set_pause_sets_property_not_cycle() {
        let paused = cmd_to_lines(MpvCmd::SetPause { paused: true });
        assert!(paused[0].contains("\"set_property\""));
        assert!(paused[0].contains("\"pause\""));
        assert!(paused[0].contains("true"));
        assert!(!paused[0].contains("cycle"), "a toggle depends on mpv's state");
        let resumed = cmd_to_lines(MpvCmd::SetPause { paused: false });
        assert!(resumed[0].contains("false"));
    }

    #[test]
    fn set_loop_sets_inf_and_no() {
        let on = cmd_to_lines(MpvCmd::SetLoop { property: "loop-playlist", on: true });
        assert!(on[0].contains("\"set_property\""));
        assert!(on[0].contains("loop-playlist"));
        assert!(on[0].contains("\"inf\""));

        let off = cmd_to_lines(MpvCmd::SetLoop { property: "loop-file", on: false });
        assert!(off[0].contains("\"no\""));
    }

    fn item(url: &str, title: &str) -> LoadItem {
        LoadItem {
            url: url.into(),
            title: title.into(),
            artist: String::new(),
            album: String::new(),
        }
    }

    fn loadfile_args(line: &str) -> Value {
        let v: Value = serde_json::from_str(line).expect("json");
        assert_eq!(v["command"]["name"], "loadfile", "{line}");
        v["command"].clone()
    }

    #[test]
    fn every_loadfile_carries_its_title() {
        let items = || vec![item("http://plex/1?X-Plex-Token=T", "One"), item("u2", "Two, b=c")];
        let cmds = [
            MpvCmd::Play(items()),
            MpvCmd::Append(items()),
            MpvCmd::Insert { index: 0, append_at: 5, items: items() },
        ];
        for cmd in cmds {
            let lines: Vec<String> =
                cmd_to_lines(cmd).into_iter().filter(|l| l.contains("loadfile")).collect();
            assert_eq!(lines.len(), 2);
            let a = loadfile_args(&lines[0]);
            assert_eq!(a["options"]["force-media-title"], "One");
            assert_eq!(a["url"], "http://plex/1?X-Plex-Token=T");
            let b = loadfile_args(&lines[1]);
            assert_eq!(b["options"]["force-media-title"], "Two, b=c");
            assert_eq!(b["url"], "u2");
            assert!(!a["options"].to_string().contains("X-Plex-Token"));
        }
    }

    #[test]
    fn a_blank_title_is_sent_as_untitled() {
        let lines = cmd_to_lines(MpvCmd::Append(vec![
            item("u1", ""),
            item("u2", "  \t "),
            item("u3", " X "),
        ]));
        let titles: Vec<String> = lines
            .iter()
            .map(|l| loadfile_args(l)["options"]["force-media-title"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(titles, ["Untitled", "Untitled", "X"]);
    }

    #[test]
    fn insert_appends_then_moves_into_place() {
        let lines = cmd_to_lines(MpvCmd::Insert {
            index: 1,
            append_at: 3,
            items: vec![item("a", "A"), item("b", "B")],
        });
        assert_eq!(lines.len(), 4, "two appends then two moves: {lines:?}");
        assert_eq!(command_name(&lines[0]), "loadfile");
        assert_eq!(command_name(&lines[1]), "loadfile");
        assert!(lines[2].contains("[\"playlist-move\",3,1]"), "{}", lines[2]);
        assert!(lines[3].contains("[\"playlist-move\",4,2]"), "{}", lines[3]);
    }

    #[test]
    fn play_replaces_the_whole_playlist() {
        let lines = cmd_to_lines(MpvCmd::Play(vec![item("a", "A"), item("b", "B")]));
        assert_eq!(lines.len(), 2, "replace then append: {lines:?}");
        let first = loadfile_args(&lines[0]);
        assert_eq!((first["url"].as_str(), first["flags"].as_str()), (Some("a"), Some("replace")));
        let second = loadfile_args(&lines[1]);
        assert_eq!((second["url"].as_str(), second["flags"].as_str()), (Some("b"), Some("append")));
        assert!(
            !lines.iter().any(|l| l.contains("playlist-clear")),
            "playlist-clear keeps the playing entry: {lines:?}"
        );

        let empty = cmd_to_lines(MpvCmd::Play(Vec::new()));
        assert!(empty.is_empty(), "an empty Play sends nothing");
    }

    #[test]
    fn logged_command_metadata_has_no_payload() {
        let lines = cmd_to_lines(MpvCmd::Play(vec![item(
            "http://plex/x?X-Plex-Token=SECRETTOKEN123",
            "T",
        )]));
        assert_eq!(command_name(&lines[0]), "loadfile");
        assert!(
            !command_name(&lines[0]).contains("SECRETTOKEN123"),
            "the debug log must not carry the URL"
        );
    }

    #[test]
    fn get_property_carries_a_request_id() {
        let lines =
            cmd_to_lines(MpvCmd::GetProperty { name: "playlist-pos".into(), request_id: 7 });
        assert_eq!(lines.len(), 1);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["command"][0], "get_property");
        assert_eq!(v["command"][1], "playlist-pos");
        assert_eq!(v["request_id"], 7);
        assert_eq!(command_name(&lines[0]), "get_property");
    }

    #[test]
    fn reply_matched_by_request_id() {
        let (id, reply) =
            parse_reply(r#"{"request_id":7,"error":"success","data":3}"#).expect("a reply");
        assert_eq!(id, 7);
        assert_eq!(reply.expect("data"), json!(3));

        let (id, reply) =
            parse_reply(r#"{"request_id":8,"error":"property unavailable"}"#).expect("a reply");
        assert_eq!(id, 8);
        assert!(reply.is_err());

        assert!(parse_reply(r#"{"error":"success"}"#).is_none());
        assert!(
            parse_reply(r#"{"event":"property-change","name":"playlist-pos","data":3}"#).is_none()
        );
    }

    #[test]
    fn move_uses_final_index_semantics() {
        let forward = cmd_to_lines(MpvCmd::Move { from: 0, to: 2 });
        assert!(
            forward[0].contains("[\"playlist-move\",0,3]"),
            "moving forward must target to + 1: {}",
            forward[0]
        );

        let backward = cmd_to_lines(MpvCmd::Move { from: 3, to: 1 });
        assert!(
            backward[0].contains("[\"playlist-move\",3,1]"),
            "moving backward keeps the target index: {}",
            backward[0]
        );
    }
}
