#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use mpris_server::zbus::export::futures_core::Stream;
use mpris_server::zbus::names::BusName;
use mpris_server::zbus::proxy::{Builder, CacheProperties};
use mpris_server::zbus::{fdo, Connection, ObjectPath, OwnedVariant, Proxy};
use shmc::playback::mpris::{self, MprisCmd, PlayState, Status, TrackInfo};
use shmc::playback::MediaKey;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::MutexGuard;

const NAME: &str = "org.mpris.MediaPlayer2.shmc";
const WAIT: Duration = Duration::from_secs(5);

/// Each test sets the bus address for the whole process, so they run one at a time.
static BUS_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A private bus, so a test never shows a player on the desktop's own.
struct Bus(Child);

impl Bus {
    fn start() -> Self {
        let dir = std::env::temp_dir();
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:tmpdir={}", dir.display()))
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut address)
            .expect("bus address");
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", address.trim());
        Bus(child)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Harness {
    tx: UnboundedSender<MprisCmd>,
    keys: UnboundedReceiver<MediaKey>,
    player: Proxy<'static>,
    conn: Connection,
    _bus: Bus,
    _lock: MutexGuard<'static, ()>,
}

async fn harness() -> Harness {
    let lock = BUS_LOCK.lock().await;
    let bus = Bus::start();
    let (key_tx, keys) = unbounded_channel();
    let tx = mpris::spawn(move |key| {
        let _ = key_tx.send(key);
    })
    .expect("a sender on Linux");
    let conn = Connection::session().await.expect("connect");
    wait_for_name(&conn, NAME).await;
    let player = Builder::new(&conn)
        .destination(NAME)
        .path("/org/mpris/MediaPlayer2")
        .interface("org.mpris.MediaPlayer2.Player")
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .expect("player proxy");
    Harness { tx, keys, player, conn, _bus: bus, _lock: lock }
}

async fn wait_for_name(conn: &Connection, name: &str) {
    let dbus = fdo::DBusProxy::new(conn).await.expect("bus proxy");
    let name: BusName = name.try_into().expect("bus name");
    tokio::time::timeout(WAIT, async {
        while !dbus.name_has_owner(name.clone()).await.unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the player takes its bus name");
}

fn track(key: &str, length_ms: Option<u64>) -> TrackInfo {
    TrackInfo {
        rating_key: key.into(),
        title: "Song".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        length_ms,
    }
}

fn playing() -> Status {
    Status { state: PlayState::Playing, can_next: true, can_prev: true, volume: 50.0 }
}

async fn key(h: &mut Harness) -> MediaKey {
    tokio::time::timeout(WAIT, h.keys.recv()).await.expect("a key in time").expect("a key")
}

async fn metadata(h: &Harness) -> HashMap<String, OwnedVariant> {
    h.player.get_property("Metadata").await.expect("Metadata")
}

/// Commands apply on the player's own task, so a read waits for them to land.
async fn metadata_when(
    h: &Harness,
    done: impl Fn(&HashMap<String, OwnedVariant>) -> bool,
) -> HashMap<String, OwnedVariant> {
    tokio::time::timeout(WAIT, async {
        loop {
            let m = metadata(h).await;
            if done(&m) {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("metadata in time")
}

fn length(m: &HashMap<String, OwnedVariant>) -> Option<i64> {
    m.get("mpris:length").and_then(|v| i64::try_from(v).ok())
}

fn string(m: &HashMap<String, OwnedVariant>, key: &str) -> String {
    String::try_from(m[key].try_clone().unwrap()).unwrap()
}

#[tokio::test]
async fn desktop_calls_arrive_as_media_keys() {
    let mut h = harness().await;
    for (method, want) in [
        ("PlayPause", MediaKey::Toggle),
        ("Play", MediaKey::Play),
        ("Pause", MediaKey::Pause),
        ("Stop", MediaKey::Stop),
        ("Next", MediaKey::Next),
        ("Previous", MediaKey::Prev),
    ] {
        h.player.call_method(method, &()).await.expect(method);
        assert_eq!(key(&mut h).await, want, "{method}");
    }
}

#[tokio::test]
async fn seek_and_set_position_carry_their_distance() {
    let mut h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("42", Some(200_000))))).unwrap();
    metadata_when(&h, |m| m.contains_key("mpris:trackid")).await;

    h.player.call_method("Seek", &(-5_000_000i64)).await.unwrap();
    assert_eq!(key(&mut h).await, MediaKey::SeekBy(-5_000));
    let id = ObjectPath::try_from("/org/shmc/track/42").unwrap();
    h.player.call_method("SetPosition", &(id, 30_000_000i64)).await.unwrap();
    assert_eq!(key(&mut h).await, MediaKey::SeekTo(30_000));
}

#[tokio::test]
async fn a_stale_or_out_of_range_set_position_is_ignored() {
    let mut h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("42", Some(200_000))))).unwrap();
    metadata_when(&h, |m| m.contains_key("mpris:trackid")).await;

    let other = ObjectPath::try_from("/org/shmc/track/7").unwrap();
    h.player.call_method("SetPosition", &(other, 30_000_000i64)).await.unwrap();
    let same = ObjectPath::try_from("/org/shmc/track/42").unwrap();
    h.player.call_method("SetPosition", &(same, 300_000_000i64)).await.unwrap();

    h.tx.send(MprisCmd::Track(Some(track("not-a-path", Some(100_000))))).unwrap();
    metadata_when(&h, |m| length(m) == Some(100_000_000)).await;
    let none = ObjectPath::try_from("/org/mpris/MediaPlayer2/TrackList/NoTrack").unwrap();
    h.player.call_method("SetPosition", &(none, 30_000_000i64)).await.unwrap();

    h.player.call_method("Next", &()).await.unwrap();
    assert_eq!(key(&mut h).await, MediaKey::Next);
}

#[tokio::test]
async fn metadata_shows_the_track_and_its_cover_file() {
    let h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("42", Some(200_000))))).unwrap();
    h.tx.send(MprisCmd::Cover(Some(PathBuf::from("/cache/shmc/art/a b")))).unwrap();
    let m = metadata_when(&h, |m| m.contains_key("mpris:artUrl")).await;

    assert_eq!(string(&m, "xesam:title"), "Song");
    assert_eq!(
        <Vec<String>>::try_from(m["xesam:artist"].try_clone().unwrap()).unwrap(),
        ["Artist"]
    );
    assert_eq!(string(&m, "xesam:album"), "Album");
    assert_eq!(i64::try_from(&m["mpris:length"]).unwrap(), 200_000_000);
    assert_eq!(string(&m, "mpris:artUrl"), "file:///cache/shmc/art/a%20b");
    assert!(!m.contains_key("xesam:url"), "the stream URL carries the token");
}

#[tokio::test]
async fn a_new_track_drops_the_old_cover() {
    let h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("1", Some(200_000))))).unwrap();
    h.tx.send(MprisCmd::Cover(Some(PathBuf::from("/cache/shmc/art/a")))).unwrap();
    metadata_when(&h, |m| m.contains_key("mpris:artUrl")).await;
    h.tx.send(MprisCmd::Track(Some(track("2", Some(100_000))))).unwrap();

    let m = metadata_when(&h, |m| length(m) == Some(100_000_000)).await;
    assert!(!m.contains_key("mpris:artUrl"));
}

#[tokio::test]
async fn the_position_waits_for_mpvs_first_report() {
    let h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("42", Some(200_000))))).unwrap();
    h.tx.send(MprisCmd::Status(playing())).unwrap();
    metadata_when(&h, |m| m.contains_key("mpris:trackid")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let position: i64 = h.player.get_property("Position").await.unwrap();
    assert_eq!(position, 0);
}

#[tokio::test]
async fn a_position_jump_emits_seeked() {
    let h = harness().await;
    let mut seeked = h.player.receive_signal("Seeked").await.unwrap();
    h.tx.send(MprisCmd::Track(Some(track("42", Some(200_000))))).unwrap();
    h.tx.send(MprisCmd::Status(playing())).unwrap();
    h.tx.send(MprisCmd::Position(1.0)).unwrap();
    h.tx.send(MprisCmd::Position(61.0)).unwrap();

    let msg = tokio::time::timeout(WAIT, next(&mut seeked))
        .await
        .expect("Seeked in time")
        .expect("a signal");
    let position: i64 = msg.body().deserialize().unwrap();
    assert_eq!(position, 61_000_000);
}

#[tokio::test]
async fn stopping_clears_the_metadata() {
    let h = harness().await;
    h.tx.send(MprisCmd::Track(Some(track("42", None)))).unwrap();
    h.tx.send(MprisCmd::Status(playing())).unwrap();
    metadata_when(&h, |m| m.contains_key("mpris:trackid")).await;
    h.tx.send(MprisCmd::Track(None)).unwrap();
    h.tx.send(MprisCmd::Status(Status { state: PlayState::Stopped, ..playing() })).unwrap();

    metadata_when(&h, HashMap::is_empty).await;
    let status: String = h.player.get_property("PlaybackStatus").await.unwrap();
    assert_eq!(status, "Stopped");
}

#[tokio::test]
async fn a_second_player_takes_an_instance_name() {
    let h = harness().await;
    let dbus = fdo::DBusProxy::new(&h.conn).await.unwrap();
    let owner = || async { dbus.get_name_owner(NAME.try_into().unwrap()).await.unwrap() };
    let first = owner().await;

    let _second = mpris::spawn(|_| {});
    wait_for_name(&h.conn, &format!("{NAME}.instance{}", std::process::id())).await;
    assert_eq!(owner().await, first, "the first player keeps its name");
}

async fn next<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}
