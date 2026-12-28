use super::*;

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
