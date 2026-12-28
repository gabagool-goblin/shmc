//! Drives a real mpv through the IPC layer, on a generated tone (`av://lavfi`)
//! and `--ao=null`: no network or audio device.

use shmc::config::MpvConfig;
use shmc::playback::{mpv, LoadItem, MpvCmd, MpvEvent};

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

fn item(url: String) -> LoadItem {
    LoadItem { url, title: "Test track".into() }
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

    let url = "av://lavfi:sine=frequency=440:duration=1".to_string();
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
    let _ = events.recv().await; // Ready

    let mk = || "av://lavfi:sine=frequency=440:duration=1".to_string();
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

    let url = "av://lavfi:sine=frequency=440:duration=60".to_string();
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
    let _ = events.recv().await; // Ready

    let mk = |hz: u32| format!("av://lavfi:sine=frequency={hz}:duration=60");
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
    let _ = events.recv().await; // Ready

    let url = "av://lavfi:sine=frequency=440:duration=60".to_string();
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

#[tokio::test]
async fn media_keys_come_back_as_events() {
    use std::io::Write;
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    // The section commands precede this request on shmc's socket.
    handle.get_property("pause").await.expect("get_property pause");

    let mut other = std::os::unix::net::UnixStream::connect(handle.socket_path())
        .expect("connect a second client");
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
    let _ = events.recv().await; // Ready

    let mk = |hz: u32| format!("av://lavfi:sine=frequency={hz}:duration=60");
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
async fn mpv_log_reaches_disk_redacted() {
    let _guard = MPV_TEST_LOCK.lock().await;

    // Unique per run, so a stale line cannot hide a leak.
    let token = format!("SECRETTOKEN{}", std::process::id());
    let log_path = shmc::config::log_dir().expect("log dir").join("mpv.log");

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await; // Ready

    // Port 9 is closed, so mpv fails to open this and logs the failure.
    let url = format!("http://127.0.0.1:9/x?X-Plex-Token={token}");
    handle.tx.send(MpvCmd::Play(vec![item(url)])).expect("send play");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Ok(text) = std::fs::read_to_string(&log_path) {
            if text.contains("X-Plex-Token=<redacted>") {
                assert!(
                    !text.contains(&token),
                    "the token reached {}:\n{text}",
                    log_path.display()
                );
                break;
            }
        }
        if tokio::time::Instant::now() > deadline {
            panic!("mpv.log never received a redacted stream URL");
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let text = std::fs::read_to_string(&log_path).expect("mpv.log exists");
    assert!(!text.contains(&token), "the token reached {}:\n{text}", log_path.display());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&log_path).expect("mpv.log metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "mpv.log must be private to the user");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn failed_mpv_start_leaves_no_log_pipe() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "/usr/bin/false".into(),
        extra_args: vec![],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let started = std::time::Instant::now();
    let result = mpv::spawn(&cfg).await;
    let took = started.elapsed();
    assert!(result.is_err(), "mpv exited at once, so the start must fail");
    assert!(took < std::time::Duration::from_secs(3), "took {took:?}");

    let ours = format!("mpv-{}-", std::process::id());
    let left: Vec<_> = std::fs::read_dir(shmc::cache::ensure_cache_dir().expect("cache dir"))
        .expect("cache dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(&ours) && n.ends_with(".pipe"))
        .collect();
    assert!(left.is_empty(), "log FIFO left behind: {left:?}");
}

#[tokio::test]
async fn mpv_socket_private_and_removed_on_exit() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await; // Ready

    let sock = handle.socket_path().to_path_buf();
    let run = shmc::cache::private_run_dir().expect("create the run dir");
    assert_eq!(sock.parent(), Some(run.as_path()), "the IPC socket escaped the run dir");
    assert!(sock.exists(), "mpv did not create {}", sock.display());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode =
            std::fs::metadata(&run).expect("run dir metadata").permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "the socket directory must be private");
        let sock_mode =
            std::fs::metadata(&sock).expect("socket metadata").permissions().mode() & 0o777;
        assert_eq!(sock_mode, 0o600, "the socket itself must be 0600");
    }

    handle.shutdown().await;
    assert!(!sock.exists(), "shutdown must remove the socket at {}", sock.display());
}

#[tokio::test]
async fn dropping_the_mpv_handle_removes_its_socket() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await; // Ready
    let sock = handle.socket_path().to_path_buf();
    assert!(sock.exists());
    drop(handle);
    drop(events);
    assert!(!sock.exists(), "socket left behind at {}", sock.display());
}

#[tokio::test]
async fn get_property_fails_after_mpv_exit() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let _ = events.recv().await; // Ready
    handle.shutdown().await;
    while let Some(ev) = events.recv().await {
        if matches!(ev, MpvEvent::Shutdown) {
            break;
        }
    }

    let started = std::time::Instant::now();
    assert!(handle.get_property("volume").await.is_err());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "waited {:?} for a dead mpv",
        started.elapsed()
    );
}

#[tokio::test]
async fn exit_during_a_queue_load_is_reported() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    for round in 0..3 {
        let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
        let _ = events.recv().await; // Ready
        let items = (0..20_000).map(|i| item(format!("/nonexistent/{i}"))).collect();
        handle.tx.send(MpvCmd::Append(items)).expect("send append");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        handle.shutdown().await;

        let reported = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some(ev) = events.recv().await {
                if matches!(ev, MpvEvent::Shutdown) {
                    return true;
                }
            }
            false
        });
        assert!(reported.await.expect("events end"), "round {round}: the exit was lost");
    }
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
    let _ = events.recv().await; // Ready

    const N: usize = 300;
    let urls: Vec<String> =
        (0..N).map(|i| format!("av://lavfi:sine=frequency={}:duration=1", 200 + i)).collect();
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
async fn mpv_ignores_the_users_config_and_scripts() {
    let _guard = MPV_TEST_LOCK.lock().await;

    let home = std::env::temp_dir().join(format!("shmc-mpv-home-{}", std::process::id()));
    std::fs::create_dir_all(home.join("scripts")).expect("create mpv home");
    std::fs::write(home.join("mpv.conf"), "mute=yes\n").expect("write mpv.conf");
    std::fs::write(
        home.join("scripts").join("speed.lua"),
        "mp.set_property_native('speed', 1.5)\n",
    )
    .expect("write script");

    // Every test that spawns mpv holds the lock, so nothing else reads the environment.
    std::env::set_var("MPV_HOME", &home);
    let cfg = MpvConfig {
        path: "mpv".into(),
        extra_args: vec!["--ao=null".into()],
        volume: 50.0,
        ..MpvConfig::default()
    };
    let spawned = mpv::spawn(&cfg).await;
    std::env::remove_var("MPV_HOME");
    let (handle, mut events) = spawned.expect("spawn mpv");
    let _ = events.recv().await; // Ready

    let mute = handle.get_property("mute").await.expect("get mute");
    let speed = handle.get_property("speed").await.expect("get speed");
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&home);

    assert_eq!(mute.as_bool(), Some(false), "mpv.conf was applied: mute={mute}");
    assert_eq!(speed.as_f64(), Some(1.0), "a script ran: speed={speed}");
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
    let url = "av://lavfi:sine=frequency=440:duration=60".to_string();
    handle.tx.send(MpvCmd::Play(vec![LoadItem { url, title: title.into() }])).expect("send play");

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
    let _ = events.recv().await; // Ready

    let url = "av://lavfi:sine=frequency=440:duration=60".to_string();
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

fn part_file(dir: &std::path::Path, part: &str) -> String {
    let dir = dir.join("library/parts").join(part).join("1");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("file.wav");
    let rate = 8000u32;
    let samples: Vec<i16> = (0..rate).map(|i| ((i as f32 * 0.3).sin() * 3000.0) as i16).collect();
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    for v in [16u32, 1 | (1 << 16), rate, rate * 2, 2 | (16 << 16)] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(&path, wav).unwrap();
    path.display().to_string()
}

async fn spawn_leveling() -> (mpv::MpvHandle, tokio::sync::mpsc::UnboundedReceiver<MpvEvent>) {
    let cfg = MpvConfig {
        extra_args: vec!["--ao=null".into()],
        loudness_leveling: "track".into(),
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let mut seen = Seen::default();
    let ready = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Some(ev) = events.recv().await {
            seen.push(&ev);
            if let MpvEvent::Property { name, value: Some(v) } = &ev {
                if name == mpv::LEVELING_READY && v == true {
                    return;
                }
            }
        }
    })
    .await;
    assert!(ready.is_ok(), "the leveling script never reported in; {}", seen.tail());
    (handle, events)
}

async fn gain_once_loaded(
    handle: &mpv::MpvHandle,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<MpvEvent>,
) -> f64 {
    let mut seen = Seen::default();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Some(ev) = events.recv().await {
            seen.push(&ev);
            if matches!(ev, MpvEvent::FileLoaded) {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no FileLoaded; {}", seen.tail()));
    handle.get_property("volume-gain").await.expect("volume-gain").as_f64().expect("a number")
}

#[tokio::test]
async fn leveling_script_applies_the_published_gain() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = spawn_leveling().await;

    handle.tx.send(MpvCmd::SetGain { part: "11".into(), db: -6.5 }).unwrap();
    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "11"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, -6.5);

    handle.shutdown().await;
}

#[tokio::test]
async fn leveling_script_waits_for_a_gain_still_on_its_way() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = spawn_leveling().await;

    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "22"))])).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    handle.tx.send(MpvCmd::SetGain { part: "22".into(), db: -3.0 }).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, -3.0);

    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "33"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, 0.0, "no gain: plays as it is");

    handle.shutdown().await;
}

#[tokio::test]
async fn leveling_script_applies_a_gain_that_arrives_after_it_stopped_waiting() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = spawn_leveling().await;

    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "44"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, 0.0);
    handle.tx.send(MpvCmd::SetGain { part: "44".into(), db: -4.0 }).unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let late = handle.get_property("volume-gain").await.expect("volume-gain").as_f64();
    assert_eq!(late, Some(-4.0), "the late gain reached the playing file");

    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "55"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, 0.0, "the next file is not affected");

    handle.shutdown().await;
}

#[tokio::test]
async fn leveling_script_keeps_the_next_files_gain_after_a_late_one() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = spawn_leveling().await;

    handle.tx.send(MpvCmd::SetGain { part: "77".into(), db: -2.0 }).unwrap();
    let files = vec![item(part_file(dir.path(), "66")), item(part_file(dir.path(), "77"))];
    handle.tx.send(MpvCmd::Play(files)).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, 0.0);
    handle.tx.send(MpvCmd::SetGain { part: "66".into(), db: -4.0 }).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, -2.0);

    handle.shutdown().await;
}

#[tokio::test]
async fn leveling_turned_off_forgets_gains_and_does_not_wait() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut events) = spawn_leveling().await;

    handle.tx.send(MpvCmd::SetGain { part: "11".into(), db: -6.5 }).unwrap();
    handle.tx.send(MpvCmd::ResetGains { off: true }).unwrap();
    let sent = std::time::Instant::now();
    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "11"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, 0.0);
    assert!(sent.elapsed() < std::time::Duration::from_millis(900), "{:?}", sent.elapsed());

    handle.tx.send(MpvCmd::ResetGains { off: false }).unwrap();
    handle.tx.send(MpvCmd::SetGain { part: "11".into(), db: -2.0 }).unwrap();
    handle.tx.send(MpvCmd::Play(vec![item(part_file(dir.path(), "11"))])).unwrap();
    assert_eq!(gain_once_loaded(&handle, &mut events).await, -2.0);

    handle.shutdown().await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn mpv_starts_with_the_large_block_cache_off() {
    use std::os::unix::fs::PermissionsExt;
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let fake = dir.path().join("mpv");
    let script = format!("#!/bin/sh\nprintf %s \"$MallocLargeCache\" > '{}'\n", seen.display());
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();

    let cfg = MpvConfig { path: fake.display().to_string(), ..Default::default() };
    assert!(mpv::spawn(&cfg).await.is_err(), "the stand-in exits without a socket");
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), "0");
}
