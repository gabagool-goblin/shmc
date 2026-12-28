//! Drives mpv over JSON IPC; mpv's playlist mirrors the queue, URLs only.

use super::leveling::{self, Leveling};
use crate::config::MpvConfig;
use crate::redact::redact_secrets;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tracing::{debug, error, info, warn};

/// `title` becomes `media-title`; without it an untagged file shows the token URL.
#[derive(Debug, Clone)]
pub struct LoadItem {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub enum MpvCmd {
    /// `loadfile replace`: `playlist-clear` would leave the playing entry behind.
    Play(Vec<LoadItem>),
    Append(Vec<LoadItem>),
    AddCover(PathBuf),
    /// Append, then move into place: mpv 0.36 has no `playlist-insert`.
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
const MEDIA_KEYS: [(&str, &str, MediaKey); 10] = [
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

/// mpv logs `loadfile` URLs with the token, so its log goes through a redacting FIFO.
struct MpvLogPipe {
    fifo: PathBuf,
    log: PathBuf,
    reader: std::fs::File,
}

fn mpv_log_pipe() -> Option<MpvLogPipe> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let dir = match crate::cache::try_ensure_cache_dir() {
        Ok(dir) => dir,
        Err(e) => {
            warn!(error = %e, "the cache dir is not private; mpv will not keep a log");
            return None;
        }
    };

    let log = crate::config::usable_log_dir()?.join("mpv.log");
    crate::cache::open_private(&log, false).ok()?;

    remove_stale_pipes(&dir, STALE_SOCKET_MAX_AGE);

    let fifo = dir.join(format!("mpv-{}-{}.pipe", std::process::id(), nonce()));
    let _ = std::fs::remove_file(&fifo);

    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is a valid NUL-terminated path.
    if unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } != 0 {
        warn!(
            path = %fifo.display(),
            error = %std::io::Error::last_os_error(),
            "cannot create the mpv log FIFO; mpv will not keep a log"
        );
        return None;
    }

    let reader =
        match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&fifo) {
            Ok(f) => f,
            Err(e) => {
                warn!(path = %fifo.display(), error = %e, "cannot open the mpv log FIFO");
                let _ = std::fs::remove_file(&fifo);
                return None;
            }
        };

    Some(MpvLogPipe { fifo, log, reader })
}

/// The returned flag says the reader is done.
fn spawn_log_reader(pipe: MpvLogPipe) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    struct DoneOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for DoneOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    let log = pipe.log.clone();
    std::thread::spawn(move || {
        let _done = DoneOnDrop(flag);
        let mut out = match crate::cache::open_private(&log, true) {
            Ok(f) => f,
            Err(e) => {
                warn!(path = %log.display(), error = %e, "cannot write the mpv log");
                let _ = std::fs::remove_file(&pipe.fifo);
                return;
            }
        };
        // `pipe.reader` stays open until this returns, so mpv's own open never blocks.
        let reader = match std::fs::File::open(&pipe.fifo) {
            Ok(f) => f,
            Err(e) => {
                warn!(path = %pipe.fifo.display(), error = %e, "cannot read the mpv log FIFO");
                let _ = std::fs::remove_file(&pipe.fifo);
                return;
            }
        };
        drop(pipe.reader);
        // Unlink now so a killed shmc leaves no FIFO behind.
        let _ = std::fs::remove_file(&pipe.fifo);
        copy_redacted(std::io::BufReader::new(reader), &mut out);
        let _ = out.flush();
    });
    done
}

/// mpv can log non-UTF-8 names, and a full pipe would block it.
fn copy_redacted(mut reader: impl BufRead, out: &mut impl Write) {
    let mut buf = Vec::new();
    let mut failed = false;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) if failed => {}
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                if let Err(e) = out.write_all(redact_secrets(&text).as_bytes()) {
                    warn!(error = %e, "cannot write the mpv log; discarding the rest");
                    failed = true;
                }
            }
            Err(e) => {
                warn!(error = %e, "reading the mpv log FIFO");
                break;
            }
        }
    }
}

/// A write-open frees a reader stuck in `open`.
async fn abandon_log_pipe(fifo: &Path, done: &std::sync::atomic::AtomicBool) {
    use std::os::unix::fs::OpenOptionsExt;
    for _ in 0..50 {
        if done.load(Ordering::SeqCst) {
            break;
        }
        let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo);
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let _ = std::fs::remove_file(fifo);
}

/// The clock can be coarse, so a counter fills the low bits.
fn nonce() -> u128 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = u128::from(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    (now << 8) | (seq & 0xFF)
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

/// mpv creates the socket node a moment before `listen()`; a second shmc
/// sweeping inside that window must not unlink it.
const STALE_SOCKET_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60);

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

fn remove_stale_pipes(dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("mpv-")
            && name.ends_with(".pipe")
            && touched_longer_ago_than(&entry.path(), now, max_age)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn touched_longer_ago_than(
    path: &Path,
    now: std::time::SystemTime,
    max_age: std::time::Duration,
) -> bool {
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else {
        return false;
    };
    match now.duration_since(modified) {
        Ok(age) => age > max_age,
        Err(_) => false,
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

fn command_name(line: &str) -> String {
    serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| {
            let command = v.get("command")?;
            let verb = command.get(0).or_else(|| command.get("name"))?;
            verb.as_str().map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Named arguments: mpv 0.38 put `index` before `options`.
fn loadfile_line(item: &LoadItem, flags: &str) -> String {
    let title = item.title.trim();
    let title = if title.is_empty() { "Untitled" } else { title };
    json!({"command": {
        "name": "loadfile",
        "url": item.url,
        "flags": flags,
        "options": {"force-media-title": title},
    }})
    .to_string()
}

fn cmd_to_lines(cmd: MpvCmd) -> Vec<String> {
    let v: Value = match cmd {
        MpvCmd::Play(items) => {
            return items
                .iter()
                .enumerate()
                .map(|(i, item)| loadfile_line(item, if i == 0 { "replace" } else { "append" }))
                .collect();
        }
        MpvCmd::Append(items) => {
            return items.iter().map(|item| loadfile_line(item, "append")).collect();
        }
        MpvCmd::Insert { index, append_at, items } => {
            let mut lines: Vec<String> =
                items.iter().map(|item| loadfile_line(item, "append")).collect();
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

fn parse_reply(line: &str) -> Option<(u64, Result<Value>)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let request_id = v.get("request_id")?.as_u64()?;
    match v.get("error").and_then(|e| e.as_str()) {
        Some("success") | None => {
            Some((request_id, Ok(v.get("data").cloned().unwrap_or(Value::Null))))
        }
        Some(other) => Some((request_id, Err(anyhow::anyhow!("mpv: {other}")))),
    }
}

fn parse_event(line: &str) -> Option<MpvEvent> {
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

    #[test]
    fn log_reader_keeps_draining_after_write_error() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk full"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let feed: Vec<u8> = (0..1000).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        let mut source = std::io::Cursor::new(feed.clone());
        copy_redacted(std::io::BufReader::with_capacity(64, &mut source), &mut Full);
        assert_eq!(source.position(), feed.len() as u64, "the pipe must be read to EOF");
    }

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
        LoadItem { url: url.into(), title: title.into() }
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
    fn only_old_log_pipes_are_swept() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("mpv-1-2.pipe");
        let fresh = tmp.path().join("mpv-3-4.pipe");
        let other = tmp.path().join("album.pipe");
        for f in [&old, &fresh, &other] {
            std::fs::write(f, b"").unwrap();
        }
        age_by(&old, std::time::Duration::from_secs(3600));
        age_by(&other, std::time::Duration::from_secs(3600));
        remove_stale_pipes(tmp.path(), STALE_SOCKET_MAX_AGE);
        assert!(!old.exists(), "a stale log FIFO must be cleaned up");
        assert!(fresh.exists(), "a fresh one may belong to a starting mpv");
        assert!(other.exists(), "only our own names are swept");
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
