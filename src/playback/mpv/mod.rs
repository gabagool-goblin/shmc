//! Drives mpv over JSON IPC; mpv's playlist mirrors the queue, URLs only.

mod log;
mod protocol;

pub use protocol::{LoadItem, MediaKey, MpvCmd, MpvEvent};

use super::leveling::{self, Leveling};
use crate::config::MpvConfig;
use anyhow::{Context, Result};
use log::{
    abandon_log_pipe, mpv_log_pipe, spawn_log_reader, touched_longer_ago_than, STALE_SOCKET_MAX_AGE,
};
use protocol::{cmd_to_lines, command_name, parse_event, parse_reply, MEDIA_KEYS};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tracing::{debug, error, info, warn};

struct SocketCleanup(PathBuf);

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Clone)]
pub struct MpvHandle {
    pub tx: UnboundedSender<MpvCmd>,
    inner: std::sync::Arc<tokio::sync::Mutex<Child>>,
    sock: PathBuf,
    pub ignored_setting: Option<String>,
    pub script_unwritten: bool,
    pending: std::sync::Arc<Pending>,
    next_request: std::sync::Arc<AtomicU64>,
    quitting: std::sync::Arc<AtomicBool>,
    _socket: std::sync::Arc<SocketCleanup>,
}

impl MpvHandle {
    pub async fn shutdown(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        let mut child = self.inner.lock().await;
        let _ = child.start_kill();
        // A killed mpv cannot unlink its own socket.
        let _ = std::fs::remove_file(&self.sock);
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.sock
    }

    pub async fn get_property(&self, name: &str) -> Result<Value> {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let sent =
            self.tx.send(MpvCmd::GetProperty { name: name.to_string(), request_id: id }).is_ok();
        let reply = if !sent {
            Err(anyhow::anyhow!("mpv is not running"))
        } else {
            match tokio::time::timeout(GET_PROPERTY_TIMEOUT, rx).await {
                Ok(Ok(reply)) => reply,
                Ok(Err(_)) => Err(anyhow::anyhow!("mpv stopped answering")),
                Err(_) => Err(anyhow::anyhow!("mpv did not answer '{name}'")),
            }
        };
        if reply.is_err() {
            self.pending.lock().await.remove(&id);
        }
        reply
    }
}

/// mpv answers local properties at once; slower means a dead socket.
const GET_PROPERTY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub const LEVELING_READY: &str = "user-data/shmc/leveling";

/// The arguments, and the `extra_args` entry that was dropped.
fn build_args(
    cfg: &MpvConfig,
    sock: &Path,
    fifo: Option<&Path>,
    script: Option<&Path>,
) -> (Vec<String>, Option<String>) {
    let mut args: Vec<String> = vec![
        "--no-terminal".into(),
        // mpv.conf or scripts could write the token URL to disk (watch_later).
        "--no-config".into(),
        "--load-scripts=no".into(),
        "--no-video".into(),
        "--audio-display=no".into(),
        "--idle=yes".into(),
        "--gapless-audio=yes".into(),
        "--keep-open=no".into(),
        // yt-dlp's command line would carry the token.
        "--ytdl=no".into(),
        "--volume-max=100".into(),
        "--msg-level=all=warn".into(),
        format!("--input-ipc-server={}", sock.display()),
    ];
    if let Some(script) = script {
        args.push(format!("--script={}", script.display()));
    }
    let mut skip_value = false;
    let mut ignored: Option<String> = None;
    for arg in &cfg.extra_args {
        if skip_value {
            skip_value = false;
            continue;
        }
        // mpv takes its options with one dash too.
        let option = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')).unwrap_or_default();
        if option == "log-file" {
            warn!(
                "ignoring `mpv.extra_args` entry {arg:?} and the value after it: a custom \
                 mpv log file would receive the unredacted Plex token"
            );
            ignored = Some(arg.clone());
            skip_value = true;
            continue;
        }
        if option.starts_with("log-file=") {
            warn!(
                "ignoring `mpv.extra_args` entry {arg:?}: a custom mpv log file would \
                 receive the unredacted Plex token"
            );
            ignored = Some(arg.clone());
            continue;
        }
        // Everything after a bare `--` is a file to mpv, the log option below included.
        if arg != "--" {
            args.push(arg.clone());
        }
    }
    // The last one wins, over a file from `--include` too; empty means no log.
    let log = fifo.map(|f| f.display().to_string()).unwrap_or_default();
    args.push(format!("--log-file={log}"));
    (args, ignored)
}

pub async fn spawn(cfg: &MpvConfig) -> Result<(MpvHandle, UnboundedReceiver<MpvEvent>)> {
    let sock = socket_path_from(crate::cache::private_run_dir())?;
    let _ = std::fs::remove_file(&sock);

    // Must exist before mpv starts: `--log-file` blocks until a reader is there.
    let log_pipe = mpv_log_pipe();
    let fifo_path = log_pipe.as_ref().map(|pipe| pipe.fifo.clone());

    let wants_script = cfg.leveling() != Leveling::Off;
    let script = wants_script
        .then(|| match leveling::write_script() {
            Ok(path) => Some(path),
            Err(e) => {
                warn!("loudness leveling is off: cannot write its mpv script: {e}");
                None
            }
        })
        .flatten();
    let script_unwritten = wants_script && script.is_none();
    let (args, ignored_setting) = build_args(
        cfg,
        &sock,
        log_pipe.as_ref().map(|pipe| pipe.fifo.as_path()),
        script.as_deref(),
    );

    let mut command = Command::new(&cfg.path);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "macos")]
    command.env("MallocLargeCache", "0");
    let child = match command
        .spawn()
        .with_context(|| format!("cannot start mpv at {}; is it installed?", cfg.path))
    {
        Ok(child) => child,
        Err(e) => {
            if let Some(pipe) = log_pipe {
                let _ = std::fs::remove_file(&pipe.fifo);
            }
            return Err(e);
        }
    };
    info!(pid = child.id(), sock = %sock.display(), "mpv spawned");

    let log_done = log_pipe.map(spawn_log_reader);

    let volume = cfg.volume;
    let inner = std::sync::Arc::new(tokio::sync::Mutex::new(child));

    let stream = match connect_with_retry(&sock, std::time::Duration::from_secs(5), &inner).await {
        Ok(stream) => stream,
        Err(e) => {
            let _ = inner.lock().await.start_kill();
            let _ = std::fs::remove_file(&sock);
            if let (Some(fifo), Some(done)) = (&fifo_path, &log_done) {
                abandon_log_pipe(fifo, done).await;
            }
            return Err(e.context("connecting to mpv IPC socket"));
        }
    };

    // mpv creates the node with its own umask.
    let _ = crate::cache::set_private(&sock);

    let (tx, mut rx) = unbounded_channel::<MpvCmd>();
    let (etx, erx) = unbounded_channel::<MpvEvent>();
    let pending: std::sync::Arc<Pending> =
        std::sync::Arc::new(tokio::sync::Mutex::new(HashMap::new()));
    let next_request = std::sync::Arc::new(AtomicU64::new(1));
    let quitting = std::sync::Arc::new(AtomicBool::new(false));
    let reader_quitting = quitting.clone();
    let reader_pending = pending.clone();
    let writer_pending = pending.clone();

    tokio::spawn(async move {
        let (read_half, mut write_half) = stream.into_split();

        for (id, name) in [
            (1, "time-pos"),
            (2, "pause"),
            (3, "playlist-pos"),
            (5, "volume"),
            (6, "playlist-count"),
            (7, "loop-playlist"),
            (8, "loop-file"),
            (9, "shuffle"),
            (10, "audio-bitrate"),
            (11, LEVELING_READY),
        ] {
            let _ = write_half
                .write_all(
                    format!("{}\n", json!({"command": ["observe_property", id, name]})).as_bytes(),
                )
                .await;
        }
        let _ = write_half
            .write_all(
                format!("{}\n", json!({"command": ["set_property", "volume", volume]})).as_bytes(),
            )
            .await;
        // mpv's own binding for STOP quits mpv.
        let section: String = MEDIA_KEYS
            .iter()
            .map(|(key, word, _)| format!("{key} script-message shmc-media {word}\n"))
            .collect();
        for command in [
            json!(["define-section", "shmc-media", section, "force"]),
            json!(["enable-section", "shmc-media"]),
        ] {
            let _ = write_half
                .write_all(format!("{}\n", json!({ "command": command })).as_bytes())
                .await;
        }
        let _ = etx.send(MpvEvent::Ready);

        let reader = tokio::spawn(async move {
            read_events(read_half, &reader_pending, &etx, &reader_quitting).await;
            reader_pending.lock().await.clear();
        });

        let mut closed = false;
        while let Some(cmd) = rx.recv().await {
            for line in cmd_to_lines(cmd) {
                // Never log the payload: `loadfile` carries the token.
                debug!(cmd = %command_name(&line), len = line.len(), "mpv send");
                if write_half.write_all(line.as_bytes()).await.is_err()
                    || write_half.write_all(b"\n").await.is_err()
                {
                    closed = true;
                    break;
                }
            }
            if closed {
                warn!("mpv IPC socket closed");
                break;
            }
        }
        rx.close();
        if closed {
            // The reader reports the exit once it reaches the end of the socket.
            let _ = reader.await;
        } else {
            reader.abort();
        }
        writer_pending.lock().await.clear();
    });

    Ok((
        MpvHandle {
            tx,
            inner,
            quitting,
            _socket: std::sync::Arc::new(SocketCleanup(sock.clone())),
            sock,
            ignored_setting,
            script_unwritten,
            pending,
            next_request,
        },
        erx,
    ))
}

type Pending = tokio::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>;

async fn read_events<R: tokio::io::AsyncRead + Unpin>(
    read: R,
    pending: &Pending,
    etx: &UnboundedSender<MpvEvent>,
    quitting: &AtomicBool,
) {
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) if quitting.load(Ordering::Relaxed) => {
                info!("mpv quit");
                let _ = etx.send(MpvEvent::Shutdown);
                break;
            }
            Ok(0) => {
                warn!("mpv exited (IPC closed)");
                let _ = etx.send(MpvEvent::Shutdown);
                break;
            }
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\n', '\r']);
                if let Some((id, reply)) = parse_reply(line) {
                    if let Some(tx) = pending.lock().await.remove(&id) {
                        let _ = tx.send(reply);
                    }
                    continue;
                }
                if let Some(ev) = parse_event(line) {
                    let shutdown = matches!(ev, MpvEvent::Shutdown);
                    if etx.send(ev).is_err() || shutdown {
                        break;
                    }
                }
            }
            Err(e) => {
                error!("mpv IPC read error: {e}");
                let _ = etx.send(MpvEvent::Shutdown);
                break;
            }
        }
    }
}

/// In the 0700 run dir, never the temp dir: mpv's IPC can read the token URLs.
fn socket_path_from(run_dir: std::io::Result<PathBuf>) -> Result<PathBuf> {
    let dir = run_dir.map_err(|e| {
        anyhow::anyhow!("cannot create a private directory for the mpv socket: {e}")
    })?;
    remove_stale_sockets(&dir, STALE_SOCKET_MAX_AGE);
    static SPAWNED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SPAWNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let sock = dir.join(format!("shmc-mpv-{}-{n}.sock", std::process::id()));
    std::os::unix::net::SocketAddr::from_pathname(&sock)
        .with_context(|| format!("cannot use {} as mpv's socket", sock.display()))?;
    Ok(sock)
}

fn remove_stale_sockets(dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("shmc-mpv-") || !name.ends_with(".sock") {
            continue;
        }
        let path = entry.path();
        if !touched_longer_ago_than(&path, now, max_age) {
            continue;
        }
        if std::os::unix::net::UnixStream::connect(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

async fn connect_with_retry(
    sock: &PathBuf,
    timeout: std::time::Duration,
    child: &tokio::sync::Mutex<Child>,
) -> Result<UnixStream> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match UnixStream::connect(sock).await {
            Ok(s) => return Ok(s),
            Err(e) => {
                if let Ok(Some(status)) = child.lock().await.try_wait() {
                    anyhow::bail!(
                        "mpv exited before it was ready ({status}); see 'shmc log' and mpv.extra_args"
                    );
                }
                if std::time::Instant::now() > deadline {
                    return Err(anyhow::anyhow!("timeout waiting for {}: {e}", sock.display()));
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_lives_in_private_run_dir() {
        let run = crate::cache::private_run_dir().expect("create the run dir");
        let sock = socket_path_from(Ok(run.clone())).expect("a socket path");
        assert_eq!(
            sock.parent(),
            Some(run.as_path()),
            "the IPC socket must not land in the system temp dir"
        );
        let name = sock.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("shmc-mpv-") && name.ends_with(".sock"),
            "unexpected socket name {name}"
        );
    }

    #[test]
    fn no_private_dir_means_no_socket() {
        let err = socket_path_from(Err(std::io::Error::other("denied")))
            .expect_err("must not fall back to the system temp dir");
        assert!(
            format!("{err:#}").contains("cannot create a private directory for the mpv socket"),
            "{err:#}"
        );
    }

    #[test]
    fn a_path_too_long_for_a_socket_is_reported() {
        let dir = |n: usize| PathBuf::from(format!("/{}", "d".repeat(n)));
        assert!(socket_path_from(Ok(dir(75))).is_ok());
        let err = socket_path_from(Ok(dir(120))).unwrap_err();
        assert!(format!("{err:#}").contains("as mpv's socket"), "{err:#}");
    }

    #[test]
    fn socket_names_are_unique_per_spawn() {
        let tmp = tempfile::tempdir().unwrap();
        let path = || socket_path_from(Ok(tmp.path().to_path_buf())).unwrap();
        assert_ne!(path(), path());
    }

    #[test]
    fn only_stale_sockets_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dead = tmp.path().join("shmc-mpv-1-1.sock");
        std::fs::write(&dead, b"").unwrap();
        age_by(&dead, std::time::Duration::from_secs(3600));
        let live = tmp.path().join("shmc-mpv-2-2.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        let other = tmp.path().join("unrelated.sock");
        std::fs::write(&other, b"").unwrap();
        age_by(&other, std::time::Duration::from_secs(3600));

        remove_stale_sockets(tmp.path(), STALE_SOCKET_MAX_AGE);

        assert!(!dead.exists(), "a stale socket must be cleaned up");
        assert!(live.exists(), "a running mpv's socket must not be removed");
        assert!(other.exists(), "only shmc's own sockets may be touched");
    }

    #[test]
    fn fresh_unanswered_socket_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let starting = tmp.path().join("shmc-mpv-1-1.sock");
        std::fs::write(&starting, b"").unwrap();

        remove_stale_sockets(tmp.path(), STALE_SOCKET_MAX_AGE);

        assert!(starting.exists(), "a just-created socket may be an mpv that has not listened yet");
    }

    #[test]
    fn answering_socket_kept_at_any_age() {
        let tmp = tempfile::tempdir().unwrap();
        let live = tmp.path().join("shmc-mpv-1-1.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();

        remove_stale_sockets(tmp.path(), std::time::Duration::ZERO);

        assert!(live.exists(), "a live mpv must survive any sweep");
    }

    fn age_by(path: &Path, age: std::time::Duration) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        let then = std::time::SystemTime::now().checked_sub(age).unwrap();
        file.set_modified(then).unwrap();
    }

    #[test]
    fn ytdl_off_but_user_can_enable() {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--ytdl=yes".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (args, _) = build_args(&cfg, Path::new("/tmp/shmc.sock"), None, None);
        let ours = args.iter().position(|a| a == "--ytdl=no").expect("--ytdl=no");
        let theirs = args.iter().position(|a| a == "--ytdl=yes").expect("user arg");
        assert!(ours < theirs, "mpv takes the last occurrence: {args:?}");
    }

    #[test]
    fn leveling_script_is_passed_and_the_log_file_stays_last() {
        let cfg = MpvConfig { extra_args: vec!["--ao=null".into()], ..MpvConfig::default() };
        let script = Path::new("/tmp/run/leveling.lua");
        let (args, _) =
            build_args(&cfg, Path::new("/tmp/shmc.sock"), Some(Path::new("/tmp/p")), Some(script));
        assert!(args.contains(&"--load-scripts=no".to_string()));
        assert!(args.contains(&"--script=/tmp/run/leveling.lua".to_string()), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("--log-file=/tmp/p"));
    }

    #[test]
    fn user_mpv_config_and_scripts_not_loaded() {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--audio-device=null".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (args, _) = build_args(&cfg, Path::new("/tmp/shmc.sock"), None, None);
        let user = args.iter().position(|a| a == "--audio-device=null").expect("user arg");
        for flag in ["--no-config", "--load-scripts=no"] {
            let at = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("{flag}"));
            assert!(at < user, "{flag} comes before extra_args: {args:?}");
        }
    }

    #[tokio::test]
    async fn non_utf8_line_does_not_end_reader() {
        let input: &[u8] = b"{\"event\":\"property-change\",\"name\":\"pause\",\"data\":true}\n\
            \xff\xfe not json\n\
            {\"event\":\"end-file\",\"reason\":\"eof\"}\n";
        let pending = Pending::default();
        let (etx, mut erx) = unbounded_channel();
        read_events(input, &pending, &etx, &AtomicBool::new(false)).await;
        let mut got = Vec::new();
        while let Ok(ev) = erx.try_recv() {
            got.push(ev);
        }
        assert!(
            matches!(
                got.as_slice(),
                [MpvEvent::Property { .. }, MpvEvent::EndFile { .. }, MpvEvent::Shutdown,]
            ),
            "the bad line is skipped; only EOF ends the reader: {got:?}"
        );
    }

    #[test]
    fn user_log_file_is_dropped() {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--ao=pulse".into(), "--log-file=/tmp/leak.log".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let sock = Path::new("/tmp/shmc.sock");
        let fifo = Path::new("/tmp/shmc.pipe");

        let (args, ignored) = build_args(&cfg, sock, Some(fifo), None);
        assert_eq!(ignored.as_deref(), Some("--log-file=/tmp/leak.log"));
        assert!(args.iter().any(|a| a == "--ao=pulse"), "other args survive");
        assert!(
            !args.iter().any(|a| a.starts_with("--log-file=/tmp/leak.log")),
            "a user log file would receive the unredacted token: {args:?}"
        );
        assert_eq!(
            args.last().map(String::as_str),
            Some("--log-file=/tmp/shmc.pipe"),
            "ours must be last: mpv takes the last occurrence"
        );

        let (args, ignored) = build_args(&cfg, sock, None, None);
        assert!(ignored.is_some());
        assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("--log-file="));

        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--log-file".into(), "/tmp/leak.log".into(), "--ao=pulse".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (args, ignored) = build_args(&cfg, sock, Some(fifo), None);
        assert_eq!(ignored.as_deref(), Some("--log-file"));
        assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
        assert!(args.iter().any(|a| a == "--ao=pulse"), "{args:?}");

        for leak in [vec!["-log-file=/tmp/leak.log"], vec!["-log-file", "/tmp/leak.log"]] {
            let extra_args = leak.iter().chain(&["-ao=pulse"]).map(|a| a.to_string()).collect();
            let cfg = MpvConfig { extra_args, ..MpvConfig::default() };
            let (args, ignored) = build_args(&cfg, sock, None, None);
            assert_eq!(ignored.as_deref(), Some(leak[0]));
            assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
            assert!(args.iter().any(|a| a == "-ao=pulse"), "{args:?}");
        }
    }

    #[test]
    fn no_extra_arg_outranks_the_log_option() {
        let extra_args = vec!["--include=/tmp/my.conf".into(), "--".into()];
        let cfg = MpvConfig { extra_args, ..MpvConfig::default() };
        let sock = Path::new("/tmp/shmc.sock");
        for (fifo, last) in
            [(None, "--log-file="), (Some(Path::new("/tmp/p")), "--log-file=/tmp/p")]
        {
            let (args, _) = build_args(&cfg, sock, fifo, None);
            assert_eq!(args.last().map(String::as_str), Some(last));
            assert!(!args.iter().any(|a| a == "--"), "{args:?}");
        }
    }
}
