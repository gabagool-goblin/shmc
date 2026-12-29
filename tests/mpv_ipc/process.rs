//! Starting and quitting mpv, its log and its socket.

use super::*;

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
    let left: Vec<_> = std::fs::read_dir(shmc::cache::try_ensure_cache_dir().expect("cache dir"))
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
