//! What mpv publishes to macOS's Now Playing.

use super::*;

/// 29 seconds, but its first frames are ten times as dense, so mpv expects far less.
fn mp3_with_a_wrong_length() -> Vec<u8> {
    let frame = |bitrate: u8, len: usize| {
        let mut frame = vec![0; len];
        frame[..4].copy_from_slice(&[0xFF, 0xFB, bitrate, 0]);
        frame
    };
    let mut mp3 = frame(0xE0, 1044).repeat(100);
    mp3.extend(frame(0x10, 104).repeat(1000));
    mp3
}

#[tokio::test]
async fn the_artist_and_album_come_from_plex() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("track.mp3");
    let tag =
        |id: &[u8], text: &[u8]| [id, &[0, 0, 0, text.len() as u8 + 1, 0, 0, 0], text].concat();
    let tags = [tag(b"TPE1", b"File Artist"), tag(b"TALB", b"File Album")].concat();
    let header = [b"ID3\x03\0\0\0\0\0", &[tags.len() as u8][..]].concat();
    std::fs::write(&file, [header, tags, mp3_with_a_wrong_length()].concat()).unwrap();

    let cfg = MpvConfig { extra_args: vec!["--ao=null".into()], ..MpvConfig::default() };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let url = file.display().to_string();
    let untagged = LoadItem { artist: String::new(), album: String::new(), ..item(url.clone()) };
    for (track, artist, album) in
        [(item(url), "Plex; Artist, é", "Plex Album"), (untagged, "File Artist", "File Album")]
    {
        handle.tx.send(MpvCmd::Play(vec![track])).unwrap();
        while !matches!(events.recv().await, Some(MpvEvent::FileLoaded)) {}
        let tag = |name| handle.get_property(name);
        assert_eq!(tag("metadata/by-key/artist").await.unwrap(), artist);
        assert_eq!(tag("metadata/by-key/album").await.unwrap(), album);
    }
    handle.shutdown().await;
}

#[tokio::test]
async fn a_track_longer_than_mpv_expects_plays_to_its_end() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (file, pcm) = (dir.path().join("track.mp3"), dir.path().join("out.pcm"));
    std::fs::write(&file, mp3_with_a_wrong_length()).unwrap();
    let cfg = MpvConfig {
        extra_args: vec!["--ao=pcm".into(), format!("--ao-pcm-file={}", pcm.display())],
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    handle.tx.send(MpvCmd::Play(vec![item(file.display().to_string())])).unwrap();
    while !matches!(events.recv().await, Some(MpvEvent::EndFile { .. })) {}
    handle.shutdown().await;

    let seconds = std::fs::metadata(&pcm).unwrap().len() / (44_100 * 4);
    assert!(seconds >= 28, "only {seconds} seconds were played");
}

#[tokio::test]
async fn a_track_plays_when_the_users_options_rule_out_an_edl() {
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let conf = dir.path().join("mpv.conf");
    std::fs::write(&conf, "demuxer=lavf\n").unwrap();
    let include = format!("--include={}", conf.display());
    for args in [&["--demuxer=+lavf"][..], &["--no-access-references"], &[include.as_str()]] {
        let mut extra_args = vec!["--ao=null".to_string()];
        extra_args.extend(args.iter().map(|a| a.to_string()));
        let cfg = MpvConfig { extra_args, ..MpvConfig::default() };
        let Ok((handle, mut events)) = mpv::spawn(&cfg).await else {
            panic!("mpv refused {args:?}")
        };
        handle.tx.send(MpvCmd::Play(vec![item(tone(&dir, 440, 1))])).unwrap();
        let reason = loop {
            if let Some(MpvEvent::EndFile { reason }) = events.recv().await {
                break reason;
            }
        };
        handle.shutdown().await;
        assert_eq!(reason, "eof", "{args:?}");
    }
}

#[tokio::test]
async fn the_stream_url_is_never_published() {
    use std::io::{BufRead, BufReader, Write};
    let _guard = MPV_TEST_LOCK.lock().await;
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let sock = dir.path().join("mpv.sock");
    let cfg = MpvConfig {
        extra_args: vec!["--ao=null".into(), format!("--input-ipc-server={}", sock.display())],
        ..MpvConfig::default()
    };
    let (handle, mut events) = mpv::spawn(&cfg).await.expect("spawn mpv");
    let mut client = second_client(&sock).await;
    // The properties that mpv's Now Playing code reads.
    for name in
        ["media-title", "chapter-metadata/title", "metadata/by-key/album", "metadata/by-key/artist"]
    {
        let observe = serde_json::json!({"command": ["observe_property", 1, name]});
        writeln!(client, "{observe}").unwrap();
    }

    let tracks: Vec<_> = [300, 400, 500].map(|hz| item(tone(&dir, hz, 1))).into();
    let no_artist = LoadItem { artist: String::new(), ..tracks[0].clone() };
    handle.tx.send(MpvCmd::Play([tracks, vec![no_artist]].concat())).unwrap();
    for _ in 0..4 {
        while !matches!(events.recv().await, Some(MpvEvent::EndFile { .. })) {}
    }
    handle.shutdown().await;

    let published: Vec<String> = BufReader::new(client)
        .lines()
        .map_while(Result::ok)
        .filter(|l| l.contains("data"))
        .collect();
    assert!(published.iter().any(|l| l.contains("Plex Album")), "{published:?}");
    let leaks: Vec<_> = published.iter().filter(|l| l.contains(".wav")).collect();
    assert!(leaks.is_empty(), "{leaks:?}");
}
