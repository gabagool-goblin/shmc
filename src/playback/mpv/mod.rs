//! Drives mpv over JSON IPC; mpv's playlist mirrors the queue, URLs only.

mod log;
mod protocol;

pub use protocol::{LoadItem, MediaKey, MpvCmd, MpvEvent};

use super::leveling::{self, Leveling};
use crate::config::MpvConfig;
use anyhow::{Context, Result};
use log::{abandon_log_pipe, mpv_log_pipe, spawn_log_reader};
use protocol::{cmd_to_lines, command_name, parse_event, parse_reply, MEDIA_KEYS};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tracing::{debug, error, info, warn};

#[derive(Clone)]
pub struct MpvHandle {
    pub tx: UnboundedSender<MpvCmd>,
    kill: UnboundedSender<oneshot::Sender<()>>,
    pub ignored_setting: Option<String>,
    pub script_unwritten: bool,
    pending: std::sync::Arc<Pending>,
    next_request: std::sync::Arc<AtomicU64>,
    quitting: std::sync::Arc<AtomicBool>,
}

impl MpvHandle {
    pub async fn shutdown(&self) {
        self.quitting.store(true, Ordering::Relaxed);
        let (killed, done) = oneshot::channel();
        if self.kill.send(killed).is_ok() {
            let _ = done.await;
        }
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
    ipc: RawFd,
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
        format!("--input-ipc-client=fd://{ipc}"),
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
    // mpv quits when shmc's end closes, and the system closes it even when shmc is killed.
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().context("cannot connect to mpv")?;
    let ipc = theirs.as_raw_fd();
    ours.set_nonblocking(true)?;
    let (read_half, mut write_half) = UnixStream::from_std(ours)?.into_split();
    let mut reader = BufReader::new(read_half);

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
    let (args, ignored_setting) =
        build_args(cfg, ipc, log_pipe.as_ref().map(|pipe| pipe.fifo.as_path()), script.as_deref());

    let mut command = Command::new(&cfg.path);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "macos")]
    command.env("MallocLargeCache", "0");
    // Not on stdin: a program that mpv starts reads the same stdin, and would take commands.
    // SAFETY: fcntl is allowed between fork and exec, and `theirs` is open until after the spawn.
    unsafe {
        command.pre_exec(move || match libc::fcntl(ipc, libc::F_SETFD, 0) {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let mut child = match command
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
    // An open copy here would hide an mpv that exits.
    drop(theirs);
    info!(pid = child.id(), "mpv spawned");

    let log_done = log_pipe.map(spawn_log_reader);

    let opens_edl = match wait_until_ready(&mut reader, &mut write_half, &mut child).await {
        Ok(opens_edl) => opens_edl,
        Err(e) => {
            let _ = child.start_kill();
            if let (Some(fifo), Some(done)) = (&fifo_path, &log_done) {
                abandon_log_pipe(fifo, done).await;
            }
            return Err(e);
        }
    };
    let tags = cfg!(target_os = "macos") && opens_edl;

    let volume = cfg.volume;
    let (kill, kill_requests) = unbounded_channel();
    let (exited_tx, exited) = oneshot::channel();
    tokio::spawn(async move {
        run_until_exit(child, kill_requests).await;
        let _ = exited_tx.send(());
    });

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
            let events = read_events(reader, &reader_pending, &etx, &reader_quitting);
            tokio::pin!(events);
            tokio::select! {
                () = &mut events => {}
                // A program that mpv started can hold the socket open after mpv is gone.
                _ = exited => {
                    if tokio::time::timeout(LAST_EVENTS_TIMEOUT, events).await.is_err() {
                        let _ = etx.send(MpvEvent::Shutdown);
                    }
                }
            }
            reader_pending.lock().await.clear();
        });

        let mut closed = false;
        while let Some(cmd) = rx.recv().await {
            for line in cmd_to_lines(cmd, tags) {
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
        MpvHandle { tx, kill, quitting, ignored_setting, script_unwritten, pending, next_request },
        erx,
    ))
}

type Pending = tokio::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>;

async fn read_events(
    mut reader: impl AsyncBufRead + Unpin,
    pending: &Pending,
    etx: &UnboundedSender<MpvEvent>,
    quitting: &AtomicBool,
) {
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

/// What mpv wrote before it exited is already in the socket.
const LAST_EVENTS_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(200);

/// Kills mpv on a request, or once every handle is gone.
async fn run_until_exit(
    mut child: Child,
    mut kill_requests: UnboundedReceiver<oneshot::Sender<()>>,
) {
    tokio::select! {
        status = child.wait() => info!(?status, "mpv ended"),
        killed = kill_requests.recv() => {
            let _ = child.start_kill();
            if let Some(killed) = killed {
                let _ = killed.send(());
            }
            let _ = child.wait().await;
        }
    }
}

const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Until mpv answers: a bad option ends it before that. Returns whether it can open an EDL.
async fn wait_until_ready(
    reader: &mut (impl AsyncBufRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    child: &mut Child,
) -> Result<bool> {
    let answered = async {
        let mut opens_edl = true;
        for (option, default) in [("demuxer", json!("")), ("access-references", json!(true))] {
            let name = format!("options/{option}");
            let request = json!({"command": ["get_property", name], "request_id": 0});
            writer.write_all(format!("{request}\n").as_bytes()).await?;
            let mut line = Vec::new();
            let value = loop {
                line.clear();
                if reader.read_until(b'\n', &mut line).await? == 0 {
                    return Ok(None);
                }
                if let Some((_, value)) = parse_reply(&String::from_utf8_lossy(&line)) {
                    break value;
                }
            };
            opens_edl &= value.is_ok_and(|value| value == default);
        }
        std::io::Result::Ok(Some(opens_edl))
    };
    match tokio::time::timeout(START_TIMEOUT, answered).await {
        Ok(Ok(Some(opens_edl))) => Ok(opens_edl),
        Ok(_) => {
            let status = match tokio::time::timeout(START_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) => status.to_string(),
                _ => "no exit status".into(),
            };
            anyhow::bail!(
                "mpv exited before it was ready ({status}); see 'shmc log', mpv.path and \
                 mpv.extra_args"
            )
        }
        Err(_) => {
            anyhow::bail!("mpv did not answer; see 'shmc log', mpv.path and mpv.extra_args")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ytdl_off_but_user_can_enable() {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--ytdl=yes".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (args, _) = build_args(&cfg, 3, None, None);
        let ours = args.iter().position(|a| a == "--ytdl=no").expect("--ytdl=no");
        let theirs = args.iter().position(|a| a == "--ytdl=yes").expect("user arg");
        assert!(ours < theirs, "mpv takes the last occurrence: {args:?}");
    }

    #[test]
    fn leveling_script_is_passed_and_the_log_file_stays_last() {
        let cfg = MpvConfig { extra_args: vec!["--ao=null".into()], ..MpvConfig::default() };
        let script = Path::new("/tmp/run/leveling.lua");
        let (args, _) = build_args(&cfg, 3, Some(Path::new("/tmp/p")), Some(script));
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
        let (args, _) = build_args(&cfg, 3, None, None);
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
        let fifo = Path::new("/tmp/shmc.pipe");

        let (args, ignored) = build_args(&cfg, 3, Some(fifo), None);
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

        let (args, ignored) = build_args(&cfg, 3, None, None);
        assert!(ignored.is_some());
        assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("--log-file="));

        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--log-file".into(), "/tmp/leak.log".into(), "--ao=pulse".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (args, ignored) = build_args(&cfg, 3, Some(fifo), None);
        assert_eq!(ignored.as_deref(), Some("--log-file"));
        assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
        assert!(args.iter().any(|a| a == "--ao=pulse"), "{args:?}");

        for leak in [vec!["-log-file=/tmp/leak.log"], vec!["-log-file", "/tmp/leak.log"]] {
            let extra_args = leak.iter().chain(&["-ao=pulse"]).map(|a| a.to_string()).collect();
            let cfg = MpvConfig { extra_args, ..MpvConfig::default() };
            let (args, ignored) = build_args(&cfg, 3, None, None);
            assert_eq!(ignored.as_deref(), Some(leak[0]));
            assert!(!args.iter().any(|a| a.contains("leak")), "{args:?}");
            assert!(args.iter().any(|a| a == "-ao=pulse"), "{args:?}");
        }
    }

    #[test]
    fn no_extra_arg_outranks_the_log_option() {
        let extra_args = vec!["--include=/tmp/my.conf".into(), "--".into()];
        let cfg = MpvConfig { extra_args, ..MpvConfig::default() };
        for (fifo, last) in
            [(None, "--log-file="), (Some(Path::new("/tmp/p")), "--log-file=/tmp/p")]
        {
            let (args, _) = build_args(&cfg, 3, fifo, None);
            assert_eq!(args.last().map(String::as_str), Some(last));
            assert!(!args.iter().any(|a| a == "--"), "{args:?}");
        }
    }
}
