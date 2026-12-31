//! Drives a real mpv through the IPC layer, on generated files and `--ao=null`: no network or
//! audio device.

use shmc::config::MpvConfig;
use shmc::playback::{mpv, LoadItem, MpvCmd, MpvEvent};

mod leveling;
#[cfg(target_os = "macos")]
mod now_playing;
mod process;

static MPV_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct Seen(std::collections::VecDeque<String>);

impl Seen {
    fn push(&mut self, ev: &MpvEvent) {
        if self.0.len() == 12 {
            self.0.pop_front();
        }
        self.0.push_back(format!("{ev:?}"));
    }

    fn tail(&self) -> String {
        if self.0.is_empty() {
            "no events arrived".to_string()
        } else {
            format!("last events: {:?}", self.0)
        }
    }
}

async fn settle(events: &mut tokio::sync::mpsc::UnboundedReceiver<MpvEvent>, pos: &mut i64) {
    let until = tokio::time::Instant::now() + tokio::time::Duration::from_millis(400);
    loop {
        match tokio::time::timeout_at(until, events.recv()).await {
            Ok(Some(MpvEvent::Property { name, value })) if name == "playlist-pos" => {
                *pos = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
            }
            Ok(Some(_)) => {}
            _ => return,
        }
    }
}

fn write_tone(path: &std::path::Path, hz: u32, seconds: u32) -> String {
    const RATE: u32 = 8000;
    let samples: Vec<u8> = (0..RATE * seconds)
        .flat_map(|i| {
            let phase = std::f32::consts::TAU * (hz * i % RATE) as f32 / RATE as f32;
            ((phase.sin() * 3000.0) as i16).to_le_bytes()
        })
        .collect();
    let size = samples.len() as u32;
    let mut wav = [b"RIFF", &(36 + size).to_le_bytes()[..], b"WAVEfmt "].concat();
    for v in [16, 1 | (1 << 16), RATE, RATE * 2, 2 | (16 << 16)] {
        wav.extend(v.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(samples);
    std::fs::write(path, wav).unwrap();
    path.display().to_string()
}

fn tone(dir: &tempfile::TempDir, hz: u32, seconds: u32) -> String {
    write_tone(&dir.path().join(format!("{hz}-{seconds}.wav")), hz, seconds)
}

fn item(url: String) -> LoadItem {
    LoadItem {
        url,
        title: "Test track".into(),
        artist: "Plex; Artist, é".into(),
        album: "Plex Album".into(),
    }
}

async fn wait_for_property(
    handle: &mpv::MpvHandle,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<MpvEvent>,
    seen: &mut Seen,
    name: &str,
    want: i64,
    allow_stop: bool,
    deadline: tokio::time::Duration,
) -> i64 {
    let until = tokio::time::Instant::now() + deadline;
    loop {
        while let Ok(ev) = events.try_recv() {
            seen.push(&ev);
            match ev {
                MpvEvent::EndFile { reason } if allow_stop && reason == "stop" => {}
                MpvEvent::EndFile { reason } => panic!(
                    "playback ended while waiting for {name}={want}: {reason}; {}",
                    seen.tail()
                ),
                MpvEvent::Shutdown => panic!("mpv shut down"),
                _ => {}
            }
        }

        let value = handle
            .get_property(name)
            .await
            .unwrap_or_else(|e| panic!("get_property {name}: {e}; {}", seen.tail()));
        let value = value.as_i64().unwrap_or(-1);
        if value == want {
            return value;
        }
        if tokio::time::Instant::now() > until {
            panic!("timed out waiting for {name}={want}: mpv reports {value}; {}", seen.tail());
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn mpv_plays_queue_and_reports_state() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");

    match events.recv().await {
        Some(MpvEvent::Ready) => {}
        other => panic!("expected Ready, got {other:?}"),
    }

    let dir = tempfile::tempdir().unwrap();
    let url = tone(&dir, 440, 1);
    handle.tx.send(MpvCmd::Play(vec![item(url)])).expect("send play");

    let mut started = false;
    let mut saw_playlist_pos = false;
    let mut saw_time = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);

    loop {
        let ev = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ev)) => ev,
            Ok(None) => panic!("event channel closed"),
            Err(_) => panic!("timed out waiting for mpv events"),
        };
        match ev {
            MpvEvent::Property { name, value } => match name.as_str() {
                "playlist-pos" => {
                    if value.as_ref().and_then(|v| v.as_i64()) == Some(0) {
                        saw_playlist_pos = true;
                    }
                }
                "time-pos" => {
                    if value.as_ref().and_then(|v| v.as_f64()).is_some() {
                        saw_time = true;
                    }
                }
                "pause" => {
                    assert_eq!(value.as_ref().and_then(|v| v.as_bool()), Some(false));
                }
                "volume" => {
                    assert_eq!(value.as_ref().and_then(|v| v.as_f64()), Some(50.0));
                }
                _ => {}
            },
            MpvEvent::StartFile => started = true,
            MpvEvent::EndFile { reason } => {
                assert!(started, "consume needs the start before the end");
                assert_eq!(reason, "eof", "track should end at eof, not {reason}");
                break;
            }
            MpvEvent::Shutdown => panic!("mpv shut down early"),
            MpvEvent::Ready | MpvEvent::MediaKey(_) | MpvEvent::FileLoaded => {}
        }
    }

    assert!(saw_playlist_pos, "never observed playlist-pos 0");
    assert!(saw_time, "never observed time-pos");

    handle.shutdown().await;
}

#[tokio::test]
async fn mpv_gapless_advances_through_queue() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    let mk = || tone(&dir, 440, 1);
    handle.tx.send(MpvCmd::Play(vec![item(mk()), item(mk())])).expect("send play");

    let mut positions = std::collections::HashSet::new();
    let mut ends = 0;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out");
        };
        if let MpvEvent::Property { name, value } = &ev {
            if name == "playlist-pos" {
                if let Some(p) = value.as_ref().and_then(|v| v.as_i64()) {
                    positions.insert(p);
                }
            }
        }
        if let MpvEvent::EndFile { reason } = ev {
            assert_eq!(reason, "eof");
            ends += 1;
            if ends == 2 {
                break;
            }
        }
    }
    assert!(positions.contains(&0), "never played entry 0: {positions:?}");
    assert!(positions.contains(&1), "never advanced to entry 1: {positions:?}");
    handle.shutdown().await;
}

#[tokio::test]
async fn mpv_stop_keeps_the_queue_playable() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");

    match events.recv().await {
        Some(MpvEvent::Ready) => {}
        other => panic!("expected Ready, got {other:?}"),
    }

    let dir = tempfile::tempdir().unwrap();
    let url = tone(&dir, 440, 60);
    handle.tx.send(MpvCmd::Play(vec![item(url.clone()), item(url)])).expect("send play");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for playback");
        };
        match ev {
            MpvEvent::Property { name, value } if name == "time-pos" => {
                if value.as_ref().and_then(|v| v.as_f64()).unwrap_or(0.0) > 0.2 {
                    break;
                }
            }
            MpvEvent::EndFile { reason } => panic!("ended before it could play: {reason}"),
            _ => {}
        }
    }

    handle.tx.send(MpvCmd::Stop).expect("send stop");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for the stop");
        };
        match ev {
            MpvEvent::EndFile { reason } => {
                assert_eq!(reason, "stop", "Stop must halt playback, got {reason:?}");
                break;
            }
            MpvEvent::Shutdown => panic!("mpv shut down"),
            _ => {}
        }
    }

    handle.tx.send(MpvCmd::PlayIndex(1)).expect("send play index");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for entry 1");
        };
        match ev {
            MpvEvent::Property { name, value } if name == "playlist-pos" => {
                if value.as_ref().and_then(|v| v.as_i64()) == Some(1) {
                    break;
                }
            }
            MpvEvent::EndFile { reason } => panic!("the queue did not survive the stop: {reason}"),
            MpvEvent::Shutdown => panic!("mpv shut down"),
            _ => {}
        }
    }

    handle.tx.send(MpvCmd::Stop).expect("send stop");
    handle.tx.send(MpvCmd::Clear).expect("send clear");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for the playlist to empty");
        };
        match ev {
            MpvEvent::Property { name, value } if name == "playlist-count" => {
                if value.as_ref().and_then(|v| v.as_i64()) == Some(0) {
                    break;
                }
            }
            MpvEvent::EndFile { reason } => {
                assert_eq!(reason, "stop", "Stop must halt playback, got {reason:?}");
            }
            MpvEvent::Shutdown => panic!("mpv shut down"),
            _ => {}
        }
    }
    handle.shutdown().await;
}

#[tokio::test]
async fn insert_and_move_keep_playing_entry() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    let mk = |hz: u32| tone(&dir, hz, 60);
    handle
        .tx
        .send(MpvCmd::Play(vec![item(mk(300)), item(mk(400)), item(mk(500))]))
        .expect("send play");

    let mut seen = Seen::default();
    let deadline = std::time::Duration::from_secs(25);
    wait_for_property(&handle, &mut events, &mut seen, "playlist-count", 3, false, deadline).await;
    wait_for_property(&handle, &mut events, &mut seen, "playlist-pos", 0, false, deadline).await;

    handle
        .tx
        .send(MpvCmd::Insert { index: 1, append_at: 3, items: vec![item(mk(600))] })
        .expect("send insert");
    wait_for_property(&handle, &mut events, &mut seen, "playlist-count", 4, false, deadline).await;
    let mut pos = 0i64;
    settle(&mut events, &mut pos).await;

    handle.tx.send(MpvCmd::PlayIndex(3)).expect("play index");
    let mut pos =
        wait_for_property(&handle, &mut events, &mut seen, "playlist-pos", 3, true, deadline).await;
    settle(&mut events, &mut pos).await;

    handle.tx.send(MpvCmd::Move { from: 3, to: 0 }).expect("send move");
    let mut pos =
        wait_for_property(&handle, &mut events, &mut seen, "playlist-pos", 0, false, deadline)
            .await;
    settle(&mut events, &mut pos).await;

    handle.tx.send(MpvCmd::Move { from: 0, to: 3 }).expect("send forward move");
    wait_for_property(&handle, &mut events, &mut seen, "playlist-pos", 3, false, deadline).await;

    handle.shutdown().await;
}

#[tokio::test]
async fn mpv_answers_get_property_requests() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    let url = tone(&dir, 440, 60);
    handle.tx.send(MpvCmd::Play(vec![item(url)])).expect("send play");

    let mut seen = Seen::default();
    let deadline = std::time::Duration::from_secs(30);
    wait_for_property(&handle, &mut events, &mut seen, "playlist-pos", 0, false, deadline).await;

    let count = handle.get_property("playlist-count").await.expect("get_property playlist-count");
    assert_eq!(count.as_i64(), Some(1), "one track is playing: {count}");

    let (a, b) =
        tokio::join!(handle.get_property("playlist-count"), handle.get_property("playlist-pos"));
    assert_eq!(a.expect("count").as_i64(), Some(1));
    assert_eq!(b.expect("pos").as_i64(), Some(0));

    assert!(
        handle.get_property("shmc-no-such-property").await.is_err(),
        "an unknown property must come back as an error"
    );

    handle.shutdown().await;
}

/// mpv opens `--input-ipc-server` a moment after it starts to answer shmc.
async fn second_client(sock: &std::path::Path) -> std::os::unix::net::UnixStream {
    loop {
        match std::os::unix::net::UnixStream::connect(sock) {
            Ok(client) => return client,
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
        }
    }
}

#[tokio::test]
async fn media_keys_come_back_as_events() {
    use std::io::Write;
    let _guard = MPV_TEST_LOCK.lock().await;

    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let sock = dir.path().join("mpv.sock");
    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into(), format!("--input-ipc-server={}", sock.display())],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    // The key bindings are sent before this request.
    handle.get_property("pause").await.expect("get_property pause");

    let mut other = second_client(&sock).await;
    use mpv::MediaKey::*;
    for (name, want) in [
        ("PREV", Prev),
        ("NEXT", Next),
        ("STOP", Stop),
        ("PLAYPAUSE", Toggle),
        ("PLAYONLY", Play),
        ("PAUSEONLY", Pause),
        ("FORWARD", Forward),
        ("REWIND", Rewind),
    ] {
        writeln!(other, "{}", serde_json::json!({"command": ["keypress", name]}))
            .expect("send keypress");
        let got = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                match events.recv().await {
                    Some(MpvEvent::MediaKey(key)) => return Some(key),
                    Some(_) => {}
                    None => return None,
                }
            }
        })
        .await;
        assert_eq!(got, Ok(Some(want)), "{name}");
    }
    assert!(handle.get_property("pause").await.is_ok(), "STOP must not quit mpv");

    handle.shutdown().await;
}

#[tokio::test]
async fn mpv_replaces_the_playing_queue() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    let mk = |hz: u32| tone(&dir, hz, 60);
    handle.tx.send(MpvCmd::Play(vec![item(mk(300)), item(mk(400))])).expect("send old queue");

    let mut count = -1i64;
    let mut pos = -1i64;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for the old queue: count={count} pos={pos}");
        };
        match ev {
            MpvEvent::Property { name, value } if name == "playlist-count" => {
                count = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
            }
            MpvEvent::Property { name, value } if name == "playlist-pos" => {
                pos = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
            }
            MpvEvent::EndFile { reason } => panic!("old queue ended early: {reason}"),
            MpvEvent::Shutdown => panic!("mpv shut down"),
            _ => {}
        }
        if count == 2 && pos == 0 {
            break;
        }
    }

    let new_urls: Vec<String> = (0..5).map(|i| mk(500 + i)).collect();
    handle.tx.send(MpvCmd::Play(new_urls.into_iter().map(item).collect())).expect("send new queue");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Ok(Some(ev)) = tokio::time::timeout_at(deadline, events.recv()).await else {
            panic!("timed out waiting for the new queue: count={count} pos={pos}");
        };
        match ev {
            MpvEvent::Property { name, value } if name == "playlist-count" => {
                count = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
            }
            MpvEvent::Property { name, value } if name == "playlist-pos" => {
                pos = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
            }
            MpvEvent::EndFile { reason } => {
                assert_ne!(reason, "error", "new queue failed to play");
            }
            MpvEvent::Shutdown => panic!("mpv shut down"),
            _ => {}
        }
        if count == 5 && pos == 0 {
            break;
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    while let Ok(ev) = events.try_recv() {
        if let MpvEvent::Property { name, value } = ev {
            match name.as_str() {
                "playlist-count" => count = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1),
                "playlist-pos" => pos = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1),
                _ => {}
            }
        }
    }
    assert_eq!(count, 5, "old track survived the queue replacement");
    assert_eq!(pos, 0, "the new first track must be playing");

    handle.shutdown().await;
}

#[tokio::test]
async fn long_queue_start_does_not_deadlock() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    const N: usize = 300;
    let urls: Vec<String> = (0..N).map(|i| tone(&dir, 200 + i as u32, 1)).collect();
    handle.tx.send(MpvCmd::Play(urls.into_iter().map(item).collect())).expect("send play");

    let mut last_pos = -1i64;
    let mut last_count = -1i64;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let ev = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(ev)) => ev,
            Ok(None) => panic!("event channel closed"),
            Err(_) => panic!(
                "timed out: mpv IPC stalled (playlist-pos={last_pos}, playlist-count={last_count})"
            ),
        };
        match ev {
            MpvEvent::Property { name, value } => match name.as_str() {
                "playlist-pos" => last_pos = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1),
                "playlist-count" => {
                    last_count = value.as_ref().and_then(|v| v.as_i64()).unwrap_or(-1);
                }
                _ => {}
            },
            MpvEvent::Shutdown => panic!("mpv shut down early"),
            _ => {}
        }
        if last_count == N as i64 && last_pos == 0 {
            break;
        }
    }
    handle.shutdown().await;
}

#[tokio::test]
async fn media_title_is_the_queue_entry_title() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    match events.recv().await {
        Some(MpvEvent::Ready) => {}
        other => panic!("expected Ready, got {other:?}"),
    }

    let title = "Queue title, with a comma";
    let dir = tempfile::tempdir().unwrap();
    let url = tone(&dir, 440, 60);
    handle
        .tx
        .send(MpvCmd::Play(vec![LoadItem { title: title.into(), ..item(url) }]))
        .expect("send play");

    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut last = String::new();
    loop {
        if let Ok(v) = handle.get_property("media-title").await {
            last = v.as_str().unwrap_or_default().to_string();
            if last == title {
                break;
            }
        }
        assert!(tokio::time::Instant::now() < until, "media-title stayed {last:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn cover_attaches_to_the_playing_file() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into(), "--no-video".into(), "--audio-display=no".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await;

    let dir = tempfile::tempdir().unwrap();
    let url = tone(&dir, 440, 60);
    handle.tx.send(MpvCmd::Play(vec![item(url)])).expect("send play");
    let mut seen = Seen::default();
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let ev = tokio::time::timeout_at(until, events.recv())
            .await
            .unwrap_or_else(|_| panic!("no FileLoaded; {}", seen.tail()))
            .expect("mpv events closed");
        seen.push(&ev);
        match ev {
            MpvEvent::FileLoaded => break,
            MpvEvent::EndFile { reason } => panic!("playback ended: {reason}; {}", seen.tail()),
            _ => {}
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let cover = dir.path().join("cover.img");
    image::DynamicImage::new_rgb8(8, 8)
        .write_to(
            &mut std::io::BufWriter::new(std::fs::File::create(&cover).unwrap()),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    handle.tx.send(MpvCmd::AddCover(cover)).expect("send cover");

    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut attached = false;
    let mut tracks = serde_json::Value::Null;
    while !attached && tokio::time::Instant::now() < until {
        tracks = handle.get_property("track-list").await.expect("track-list");
        attached = tracks.as_array().is_some_and(|list| {
            list.iter()
                .any(|t| t["type"] == "video" && t["external"] == serde_json::Value::Bool(true))
        });
        if !attached {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
    while let Ok(ev) = events.try_recv() {
        seen.push(&ev);
    }
    assert!(attached, "no external video track after AddCover: {tracks}; {}", seen.tail());

    let paused = handle.get_property("pause").await.expect("pause");
    assert_eq!(paused.as_bool(), Some(false), "the cover paused playback");
    let first = handle.get_property("time-pos").await.expect("time-pos").as_f64().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let later = handle.get_property("time-pos").await.expect("time-pos").as_f64().unwrap();
    assert!(later > first, "time-pos did not advance: {first} -> {later}");

    handle.shutdown().await;
}
