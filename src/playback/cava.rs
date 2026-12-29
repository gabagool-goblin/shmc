//! Runs `cava` in raw 8-bit mode and streams bar heights to the UI.

use crate::config::CavaConfig;
use anyhow::{Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Notify;
use tracing::{info, warn};

/// Bars per frame requested from cava; the UI downsamples them to fit.
pub const BARS: usize = 96;

pub struct CavaHandle {
    child: tokio::sync::Mutex<Child>,
    _files: StartFiles,
}

/// One start's config and stderr log, named `<pid>-<n>` and removed with it.
struct StartFiles {
    conf: PathBuf,
    err: PathBuf,
}

impl StartFiles {
    fn new(dir: &Path) -> Self {
        static STARTS: AtomicU32 = AtomicU32::new(0);
        let id = format!("{}-{}", std::process::id(), STARTS.fetch_add(1, Ordering::Relaxed));
        Self { conf: dir.join(format!("{id}.conf")), err: dir.join(format!("{id}.log")) }
    }
}

impl Drop for StartFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.conf);
        let _ = std::fs::remove_file(&self.err);
    }
}

fn remove_stale_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.split('-').next()).and_then(|p| p.parse().ok());
        if !pid.is_some_and(process_alive) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn process_alive(pid: i32) -> bool {
    // kill(0, 0) would signal this process group.
    if pid <= 0 {
        return false;
    }
    let sent = unsafe { libc::kill(pid, 0) } == 0;
    sent || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

impl CavaHandle {
    pub async fn shutdown(&self) {
        let mut child = self.child.lock().await;
        let _ = child.start_kill();
    }
}

pub enum CavaCmd {
    Play,
    /// Release the tap after `cava.pause_grace_secs`.
    Pause,
    Stop,
    /// Used from the next start; a running cava restarts when they differ.
    Configure(Box<CavaConfig>),
}

pub enum CavaEvent {
    Frame(Vec<u8>),
    Started,
    /// cava could not start or exited on its own; carries a UI hint.
    Stopped(String),
}

impl CavaEvent {
    /// Sent after a stop, or the last frame would stay up until the next start.
    fn blank() -> Self {
        Self::Frame(vec![0; BARS])
    }
}

#[derive(Clone)]
pub struct CavaControl {
    tx: UnboundedSender<CavaCmd>,
    quit: Arc<Notify>,
}

impl CavaControl {
    pub fn play(&self) {
        let _ = self.tx.send(CavaCmd::Play);
    }
    pub fn pause(&self) {
        let _ = self.tx.send(CavaCmd::Pause);
    }
    pub fn stop(&self) {
        let _ = self.tx.send(CavaCmd::Stop);
    }
    /// Returns once cava is gone, even one that was still starting.
    pub async fn shutdown(&self) {
        self.quit.notify_one();
        self.tx.closed().await;
    }
    pub fn configure(&self, cfg: CavaConfig) {
        let _ = self.tx.send(CavaCmd::Configure(Box::new(cfg)));
    }
}

pub fn controller(mut cfg: CavaConfig) -> (CavaControl, UnboundedReceiver<CavaEvent>) {
    let (cmd_tx, mut cmd_rx) = unbounded_channel::<CavaCmd>();
    let (ev_tx, ev_rx) = unbounded_channel::<CavaEvent>();

    let quit = Arc::new(Notify::new());
    let quitting = quit.clone();
    let work = async move {
        let mut child: Option<CavaHandle> = None;
        let mut frames: Option<UnboundedReceiver<Vec<u8>>> = None;
        let mut stop_at: Option<tokio::time::Instant> = None;
        let mut started_with: Option<InputMode> = None;
        // Still true after cava failed, so corrected settings start it again.
        let mut playing = false;
        let mut restart = false;

        loop {
            if frames.is_none() {
                let start = std::mem::take(&mut restart)
                    || match cmd_rx.recv().await {
                        Some(CavaCmd::Play) => {
                            playing = true;
                            true
                        }
                        Some(CavaCmd::Pause | CavaCmd::Stop) => {
                            playing = false;
                            false
                        }
                        Some(CavaCmd::Configure(new)) => {
                            let changed = *new != cfg;
                            cfg = *new;
                            playing && changed
                        }
                        None => break,
                    };
                if !start {
                    continue;
                }
                let started = {
                    let start_cfg = cfg.clone();
                    // Dropped by a command that ends the start, which kills its cava.
                    let mut starting =
                        std::pin::pin!(spawn_preferring(&start_cfg, started_with.as_ref()));
                    loop {
                        tokio::select! {
                            result = &mut starting => break Some(result),
                            cmd = cmd_rx.recv() => match cmd {
                                Some(CavaCmd::Play) => {
                                    playing = true;
                                    stop_at = None;
                                }
                                Some(CavaCmd::Pause | CavaCmd::Stop) => {
                                    playing = false;
                                    break None;
                                }
                                Some(CavaCmd::Configure(new)) if *new == cfg => {}
                                Some(CavaCmd::Configure(new)) => {
                                    cfg = *new;
                                    restart = true;
                                    break None;
                                }
                                None => return,
                            },
                        }
                    }
                };
                match started {
                    Some(Ok((c, rx, mode))) => {
                        started_with = Some(mode);
                        child = Some(c);
                        frames = Some(rx);
                        let _ = ev_tx.send(CavaEvent::Started);
                    }
                    Some(Err(e)) => {
                        stop_at = None;
                        let _ = ev_tx.send(CavaEvent::Stopped(one_line(&e)));
                    }
                    None if restart => {}
                    None => {
                        stop_at = None;
                        let _ = ev_tx.send(CavaEvent::blank());
                    }
                }
                continue;
            }

            let mut rx = frames.take().expect("checked above");
            let mut keep = true;
            let mut quit = false;
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    Some(CavaCmd::Play) => {
                        playing = true;
                        stop_at = None;
                    }
                    Some(CavaCmd::Pause) => {
                        playing = false;
                        let grace = std::time::Duration::from_secs(cfg.pause_grace_secs);
                        stop_at = Some(tokio::time::Instant::now() + grace);
                    }
                    Some(CavaCmd::Configure(new)) if *new == cfg => {}
                    Some(CavaCmd::Configure(new)) => {
                        cfg = *new;
                        keep = false;
                        restart = playing;
                        stop_at = None;
                        if let Some(c) = child.take() {
                            c.shutdown().await;
                        }
                        if !playing {
                            let _ = ev_tx.send(CavaEvent::blank());
                        }
                    }
                    Some(CavaCmd::Stop) => {
                        playing = false;
                        keep = false;
                        stop_at = None;
                        if let Some(c) = child.take() {
                            c.shutdown().await;
                        }
                        let _ = ev_tx.send(CavaEvent::blank());
                    }
                    None => {
                        keep = false;
                        quit = true;
                        stop_at = None;
                        if let Some(c) = child.take() {
                            c.shutdown().await;
                        }
                    }
                },
                frame = rx.recv() => match frame {
                    Some(f) => {
                        let _ = ev_tx.send(CavaEvent::Frame(f));
                    }
                    None => {
                        keep = false;
                        stop_at = None;
                        if let Some(c) = child.take() {
                            c.shutdown().await;
                        }
                        let _ = ev_tx.send(CavaEvent::Stopped("visualizer stopped".into()));
                    }
                },
                _ = sleep_until(stop_at), if stop_at.is_some() => {
                    keep = false;
                    stop_at = None;
                    if let Some(c) = child.take() {
                        c.shutdown().await;
                    }
                    let _ = ev_tx.send(CavaEvent::blank());
                }
            }
            if keep {
                frames = Some(rx);
            }
            if quit {
                break;
            }
        }
    };
    // Dropping the work kills its cava.
    tokio::spawn(async move {
        tokio::select! {
            () = work => {}
            () = quitting.notified() => {}
        }
    });

    (CavaControl { tx: cmd_tx, quit }, ev_rx)
}

async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

fn one_line(e: &anyhow::Error) -> String {
    let reason: String = e.to_string().split_whitespace().collect::<Vec<_>>().join(" ");
    reason.chars().take(150).collect()
}

const CONFIG_TEMPLATE: &str = "\
[general]
framerate = %FRAMERATE%
autosens = %AUTOSENS%
sensitivity = %SENSITIVITY%
bars = %BARS%
bar_width = 1
bar_spacing = 1
lower_cutoff_freq = %LOWER%
higher_cutoff_freq = %HIGHER%
sleep_timer = 5

[input]
method = %METHOD%
source = \"%SOURCE%\"

[output]
method = raw
orientation = bottom
channels = mono
raw_target = /dev/stdout
data_format = binary
bit_format = 8bit

[smoothing]
noise_reduction = %NOISE%
";

/// (method, source) pairs to try, best first, unless `cava.source` is set.
/// `auto` comes last: cava refuses it without a loopback device.
pub fn input_modes(cfg: &CavaConfig) -> Vec<(&'static str, String)> {
    let override_source = cfg.source.trim();
    if !override_source.is_empty() {
        return if cfg!(target_os = "macos") {
            vec![("coreaudio", override_source.to_string())]
        } else {
            vec![("pipewire", override_source.to_string()), ("pulse", override_source.to_string())]
        };
    }
    if cfg!(target_os = "macos") {
        vec![
            ("coreaudio", "tap".to_string()),
            ("coreaudio", "tap_mono".to_string()),
            ("coreaudio", "auto".to_string()),
        ]
    } else {
        vec![("pipewire", "auto".to_string()), ("pulse", "auto".to_string())]
    }
}

pub fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "brew install cava"
    } else {
        "sudo dnf install cava (or apt install cava)"
    }
}

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|c| c.is_file())
}

pub async fn spawn(cfg: &CavaConfig) -> Result<(CavaHandle, UnboundedReceiver<Vec<u8>>)> {
    spawn_preferring(cfg, None).await.map(|(handle, rx, _)| (handle, rx))
}

type InputMode = (&'static str, String);

/// `preferred` goes first while it is still one of the modes; the mode that started is returned.
async fn spawn_preferring(
    cfg: &CavaConfig,
    preferred: Option<&InputMode>,
) -> Result<(CavaHandle, UnboundedReceiver<Vec<u8>>, InputMode)> {
    if find_on_path(&cfg.path).is_none() {
        anyhow::bail!("cava not found at {}; install it ({})", cfg.path, install_hint());
    }

    let mut modes = input_modes(cfg);
    if let Some(at) = preferred.and_then(|p| modes.iter().position(|m| m == p)) {
        let mode = modes.remove(at);
        modes.insert(0, mode);
    }
    let mut problems = Vec::new();
    for (method, source) in modes {
        match spawn_with(cfg, method, &source).await {
            Ok((handle, rx)) => {
                info!(method, source, "cava started");
                return Ok((handle, rx, (method, source)));
            }
            Err(e) => {
                warn!("cava {method}/{source} failed: {e:#}");
                problems.push(format!("{e}"));
            }
        }
    }
    anyhow::bail!("cava could not start: {}", problems.join("; "))
}

/// `cava.source` goes inside quotes and must not inject keys into the config.
fn escape_toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // TOML forbids other raw control characters.
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn preset_noise_reduction(style: &str) -> i64 {
    match style {
        "smooth" => 90,
        "snappy" => 40,
        _ => 77,
    }
}

fn build_config(cfg: &CavaConfig, method: &str, source: &str) -> String {
    let s = cfg.settings();
    CONFIG_TEMPLATE
        .replace("%FRAMERATE%", &cfg.framerate().to_string())
        .replace("%AUTOSENS%", if s.autosens { "1" } else { "0" })
        .replace("%SENSITIVITY%", &s.sensitivity.to_string())
        .replace("%LOWER%", &s.lower_cutoff_hz.to_string())
        .replace("%HIGHER%", &s.higher_cutoff_hz.to_string())
        .replace("%NOISE%", &s.noise_reduction.to_string())
        .replace("%BARS%", &BARS.to_string())
        .replace("%METHOD%", method)
        // Last, so a placeholder inside the source stays literal.
        .replace("%SOURCE%", &escape_toml_string(source))
}

const START_CHECK: std::time::Duration = std::time::Duration::from_millis(400);
/// After [`START_CHECK`]; a cava still silent then counts as started.
const FIRST_FRAME_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

async fn spawn_with(
    cfg: &CavaConfig,
    method: &str,
    source: &str,
) -> Result<(CavaHandle, UnboundedReceiver<Vec<u8>>)> {
    let conf_dir =
        crate::cache::try_ensure_cache_dir().context("making the cache dir private")?.join("cava");
    crate::cache::ensure_private_dir(&conf_dir).context("making the cava config dir private")?;
    remove_stale_files(&conf_dir);
    let files = StartFiles::new(&conf_dir);
    crate::cache::open_private(&files.conf, false)
        .and_then(|mut f| f.write_all(build_config(cfg, method, source).as_bytes()))
        .context("writing cava config")?;

    let err_file =
        crate::cache::open_private(&files.err, false).context("creating cava stderr log")?;

    let mut child = Command::new(&cfg.path)
        .arg("-p")
        .arg(&files.conf)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::from(err_file))
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("running {}", cfg.path))?;

    let stdout = child.stdout.take().expect("piped stdout");

    let (tx, rx) = unbounded_channel::<Vec<u8>>();
    tokio::spawn(read_frames(stdout, tx));

    // A cava with a bad source exits without a frame, late on a busy system.
    tokio::time::sleep(START_CHECK).await;
    let deadline = tokio::time::Instant::now() + FIRST_FRAME_WAIT;
    while rx.is_empty() && !rx.is_closed() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    if rx.is_empty() && rx.is_closed() {
        // Its output closes just before it exits.
        let _ = tokio::time::timeout(START_CHECK, child.wait()).await;
    }
    if let Some(status) = child.try_wait().context("checking cava")? {
        let detail = stderr_excerpt(&files.err);
        let why = if detail.is_empty() {
            format!("cava exited immediately ({status})")
        } else {
            format!("cava exited immediately ({status}): {detail}")
        };
        anyhow::bail!("{why} [method={method} source={source}]");
    }

    Ok((CavaHandle { child: tokio::sync::Mutex::new(child), _files: files }, rx))
}

fn stderr_excerpt(path: &Path) -> String {
    std::fs::read_to_string(path)
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(6)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

async fn read_frames(mut stdout: tokio::process::ChildStdout, tx: UnboundedSender<Vec<u8>>) {
    let mut frame = vec![0u8; BARS];
    loop {
        match stdout.read_exact(&mut frame).await {
            Ok(_) => {
                if tx.send(frame.clone()).is_err() {
                    break;
                }
            }
            Err(_) => {
                tracing::info!("cava stream ended");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with_source(source: &str) -> CavaConfig {
        CavaConfig { source: source.into(), ..CavaConfig::default() }
    }

    #[test]
    fn quoted_cava_source_cannot_inject_toml() {
        let source = "Black\"Hole\n[input]\nmethod = tap";
        let escaped = escape_toml_string(source);
        assert!(!escaped.contains('\n'), "a raw newline would end the line");

        let line = format!("source = \"{escaped}\"");
        let table: toml::Table = toml::from_str(&line).expect("the generated value is valid TOML");
        assert_eq!(table["source"].as_str(), Some(source), "round-trip lost the value: {line}");

        let sections = |s: &str| s.lines().filter(|l| l.trim_start().starts_with('[')).count();
        let benign = build_config(&CavaConfig::default(), "coreaudio", "tap");
        let hostile = build_config(&CavaConfig::default(), "coreaudio", source);
        assert_eq!(
            sections(&hostile),
            sections(&benign),
            "the source injected a section:\n{hostile}"
        );
    }

    fn custom() -> CavaConfig {
        CavaConfig {
            style: "custom".into(),
            noise_reduction: 20,
            autosens: false,
            sensitivity: 150,
            lower_cutoff_hz: 80,
            higher_cutoff_hz: 8000,
            ..CavaConfig::default()
        }
    }

    fn has(conf: &str, line: &str) -> bool {
        conf.lines().any(|l| l == line)
    }

    #[test]
    fn default_config_unchanged() {
        let before = "\
[general]
framerate = 60
autosens = 1
sensitivity = 100
bars = 96
bar_width = 1
bar_spacing = 1
lower_cutoff_freq = 50
higher_cutoff_freq = 10000
sleep_timer = 5

[input]
method = coreaudio
source = \"tap\"

[output]
method = raw
orientation = bottom
channels = mono
raw_target = /dev/stdout
data_format = binary
bit_format = 8bit

[smoothing]
noise_reduction = 77
";
        assert_eq!(build_config(&CavaConfig::default(), "coreaudio", "tap"), before);
    }

    #[test]
    fn preset_sets_smoothing_ignores_raw_keys() {
        for (style, noise) in [("balanced", 77), ("smooth", 90), ("snappy", 40)] {
            let cfg = CavaConfig { style: style.into(), ..custom() };
            let conf = build_config(&cfg, "coreaudio", "tap");
            assert!(has(&conf, &format!("noise_reduction = {noise}")), "{style}\n{conf}");
            for line in [
                "autosens = 1",
                "sensitivity = 100",
                "lower_cutoff_freq = 50",
                "higher_cutoff_freq = 10000",
            ] {
                assert!(has(&conf, line), "{style}: {line}\n{conf}");
            }
        }
    }

    #[test]
    fn custom_style_uses_raw_keys() {
        let conf = build_config(&custom(), "coreaudio", "tap");
        for line in [
            "noise_reduction = 20",
            "autosens = 0",
            "sensitivity = 150",
            "lower_cutoff_freq = 80",
            "higher_cutoff_freq = 8000",
        ] {
            assert!(has(&conf, line), "{line}\n{conf}");
        }
    }

    #[test]
    fn out_of_range_raw_value_reported() {
        let bad = [
            CavaConfig { noise_reduction: 101, ..custom() },
            CavaConfig { noise_reduction: -1, ..custom() },
            CavaConfig { sensitivity: 0, ..custom() },
            CavaConfig { lower_cutoff_hz: 5, ..custom() },
            CavaConfig { higher_cutoff_hz: 99999, ..custom() },
            CavaConfig { lower_cutoff_hz: 1000, higher_cutoff_hz: 1000, ..custom() },
        ];
        for cfg in bad {
            assert_eq!(cfg.problems().len(), 1, "{cfg:?}");
            let s = cfg.settings();
            assert!(s.lower_cutoff_hz < s.higher_cutoff_hz);
            assert!((0..=100).contains(&s.noise_reduction));
            assert!((1..=300).contains(&s.sensitivity));
            let conf = build_config(&cfg, "coreaudio", "tap");
            assert!(!conf.contains("99999") && !conf.contains("-1\n"), "{conf}");
        }
        let preset = CavaConfig { style: "smooth".into(), noise_reduction: 500, ..custom() };
        assert!(preset.problems().is_empty());
        assert!(custom().problems().is_empty());
        let odd = CavaConfig { style: "wild".into(), ..CavaConfig::default() };
        assert_eq!(odd.problems().len(), 1);
        assert!(has(&build_config(&odd, "coreaudio", "tap"), "noise_reduction = 77"));
    }

    #[test]
    fn framerate_capped_at_the_ui_rate() {
        let fast = CavaConfig { framerate: 240, ..CavaConfig::default() };
        assert_eq!(fast.problems().len(), 1);
        assert!(has(&build_config(&fast, "coreaudio", "tap"), "framerate = 120"));
    }

    #[test]
    fn control_char_in_cava_source_stays_parseable() {
        let source = "Black\u{1}Hole";
        let escaped = escape_toml_string(source);
        assert!(!escaped.chars().any(|c| c.is_control()), "{escaped:?}");
        let line = format!("source = \"{escaped}\"");
        let table: toml::Table = toml::from_str(&line).expect("valid TOML");
        assert_eq!(table["source"].as_str(), Some(source));
    }

    #[test]
    fn input_modes_start_with_the_platform_default() {
        let modes = input_modes(&CavaConfig::default());
        assert!(!modes.is_empty());
        if cfg!(target_os = "macos") {
            assert_eq!(modes[0], ("coreaudio", "tap".to_string()));
        } else {
            assert_eq!(modes[0], ("pipewire", "auto".to_string()));
        }
    }

    #[test]
    fn explicit_source_overrides_every_mode() {
        let modes = input_modes(&cfg_with_source("BlackHole 2ch"));
        assert!(!modes.is_empty());
        assert!(modes.iter().all(|(_, s)| s == "BlackHole 2ch"));
    }

    /// A cava that prints `script`'s frames; `$2` is its config file.
    fn fake_cava(dir: &std::path::Path, script: &str) -> CavaConfig {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("cava");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("write fake cava");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake cava");
        CavaConfig {
            path: path.to_string_lossy().into_owned(),
            framerate: 30,
            source: "test".into(),
            ..CavaConfig::default()
        }
    }

    async fn next_frame(events: &mut UnboundedReceiver<CavaEvent>) -> Vec<u8> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(CavaEvent::Frame(frame))) => return frame,
                Ok(Some(CavaEvent::Started)) => {}
                Ok(Some(CavaEvent::Stopped(e))) => panic!("cava stopped: {e}"),
                Ok(None) | Err(_) => panic!("no frame"),
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn new_settings_restart_a_running_cava() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (a, b) = ("a".repeat(BARS), "b".repeat(BARS));
        let script = format!(
            "if grep -q 'framerate = 50' \"$2\"; then f='{b}'; else f='{a}'; fi\n\
             while true; do printf \"$f\"; sleep 0.01; done"
        );
        let cfg = fake_cava(dir.path(), &script);
        let (control, mut events) = controller(cfg.clone());
        control.play();
        assert_eq!(next_frame(&mut events).await, a.as_bytes());

        control.configure(CavaConfig { framerate: 50, ..cfg });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while next_frame(&mut events).await != b.as_bytes() {
            assert!(tokio::time::Instant::now() < deadline, "still the old settings");
        }
        control.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_ends_a_cava_that_is_still_starting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("pid");
        let script = format!("echo $$ > '{}'\nexec sleep 30", pid_file.display());
        let (control, _events) = controller(fake_cava(dir.path(), &script));
        control.play();
        let pid = loop {
            let text = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if let Ok(pid) = text.trim().parse() {
                break pid;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        control.shutdown().await;
        // The killed process stays until the runtime reaps it.
        for _ in 0..50 {
            if !process_alive(pid) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("cava is still running");
    }

    #[tokio::test]
    async fn new_settings_while_paused_wait_for_the_next_play() {
        let dir = tempfile::tempdir().expect("tempdir");
        let starts = dir.path().join("starts");
        let script = format!(
            "echo s >> '{}'\nwhile true; do printf '{}'; sleep 0.01; done",
            starts.display(),
            "x".repeat(BARS)
        );
        let count = || std::fs::read_to_string(&starts).unwrap_or_default().lines().count();
        let cfg = fake_cava(dir.path(), &script);
        let (control, mut events) = controller(cfg.clone());
        control.play();
        assert_eq!(next_frame(&mut events).await, [b'x'; BARS]);
        control.pause();
        control.configure(CavaConfig { framerate: 50, ..cfg });
        while next_frame(&mut events).await != [0; BARS] {}
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(count(), 1, "started while paused");
        control.play();
        assert_eq!(next_frame(&mut events).await, [b'x'; BARS]);
        assert_eq!(count(), 2);
        control.shutdown().await;
    }

    #[tokio::test]
    async fn stop_and_pause_end_a_cava_that_is_still_starting() {
        for halt in [CavaControl::stop, CavaControl::pause] {
            let dir = tempfile::tempdir().expect("tempdir");
            let pid_file = dir.path().join("pid");
            let script = format!("echo $$ >> '{}'\nexec sleep 30", pid_file.display());
            let (control, _events) = controller(fake_cava(dir.path(), &script));
            control.play();
            let pid = loop {
                let text = std::fs::read_to_string(&pid_file).unwrap_or_default();
                if let Ok(pid) = text.trim().parse() {
                    break pid;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            };
            halt(&control);
            let halted = tokio::time::Instant::now();
            while process_alive(pid) {
                assert!(halted.elapsed() < std::time::Duration::from_secs(1), "still running");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let started = std::fs::read_to_string(&pid_file).expect("pids").lines().count();
            assert_eq!(started, 1, "another source was tried");
            control.shutdown().await;
        }
    }

    #[tokio::test]
    async fn corrected_settings_start_a_cava_that_failed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let good = fake_cava(dir.path(), &script);
        let (control, mut events) =
            controller(CavaConfig { path: "/missing".into(), ..good.clone() });
        control.play();
        assert!(matches!(events.recv().await, Some(CavaEvent::Stopped(_))));

        control.configure(good.clone());
        assert_eq!(next_frame(&mut events).await, [b'x'; BARS]);
        control.stop();
        control.configure(CavaConfig { framerate: 50, ..good });
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(event, CavaEvent::Started), "started while stopped");
        }
        control.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_same_settings_leave_a_running_cava_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let starts = dir.path().join("starts");
        let (a, b) = ("a".repeat(BARS), "b".repeat(BARS));
        let script = format!(
            "echo >> '{}'\n\
             if grep -q 'framerate = 50' \"$2\"; then f='{b}'; else f='{a}'; fi\n\
             while true; do printf \"$f\"; sleep 0.01; done",
            starts.display()
        );
        let cfg = fake_cava(dir.path(), &script);
        let (control, mut events) = controller(cfg.clone());
        control.play();
        assert_eq!(next_frame(&mut events).await, a.as_bytes());

        control.configure(cfg.clone());
        control.configure(CavaConfig { framerate: 50, ..cfg });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while next_frame(&mut events).await != b.as_bytes() {
            assert!(tokio::time::Instant::now() < deadline, "still the old settings");
        }
        assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 2);
        control.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_restart_tries_the_method_that_worked_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tries = dir.path().join("tries");
        let (method, source) = input_modes(&CavaConfig::default()).remove(0);
        let refused = format!("method = {method} source = \"{source}\"");
        let script = format!(
            "mode=$(grep -E '^(method|source) = ' \"$2\" | head -2 | paste -sd ' ' -)\n\
             echo \"$mode\" >> '{}'\n\
             [ \"$mode\" = '{refused}' ] && exit 1\n\
             while true; do printf '{}'; sleep 0.01; done",
            tries.display(),
            "x".repeat(BARS)
        );
        let cfg = CavaConfig { source: String::new(), ..fake_cava(dir.path(), &script) };
        let (control, mut events) = controller(cfg);

        control.play();
        next_frame(&mut events).await;
        control.stop();
        control.play();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(CavaEvent::Started)) => break,
                Ok(Some(CavaEvent::Frame(_))) => {}
                _ => panic!("no restart"),
            }
        }
        next_frame(&mut events).await;
        control.shutdown().await;

        let tries = std::fs::read_to_string(&tries).expect("tries");
        let tries: Vec<&str> = tries.lines().collect();
        assert_eq!(tries.len(), 3, "{tries:?}");
        assert_eq!(tries[0], refused);
        assert_eq!(tries[1], tries[2]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_source_refused_slowly_is_followed_by_the_next() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (method, source) = input_modes(&CavaConfig::default()).remove(0);
        let script = format!(
            "mode=$(grep -E '^(method|source) = ' \"$2\" | head -2 | paste -sd ' ' -)\n\
             [ \"$mode\" = 'method = {method} source = \"{source}\"' ] && sleep 0.8 && exit 1\n\
             while true; do printf '{}'; sleep 0.01; done",
            "x".repeat(BARS)
        );
        let cfg = CavaConfig { source: String::new(), ..fake_cava(dir.path(), &script) };
        let (control, mut events) = controller(cfg);
        control.play();
        assert_eq!(next_frame(&mut events).await, "x".repeat(BARS).as_bytes());
        control.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn each_start_keeps_its_own_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let cfg = fake_cava(dir.path(), &script);
        let (first, _rx) = spawn(&cfg).await.expect("first start");
        let (second, _rx) =
            spawn(&CavaConfig { framerate: 50, ..cfg }).await.expect("second start");

        let read = |h: &CavaHandle| std::fs::read_to_string(&h._files.conf).expect("its config");
        assert!(read(&first).contains("framerate = 30"));
        assert!(read(&second).contains("framerate = 50"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_finished_start_removes_its_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let (handle, _rx) = spawn(&fake_cava(dir.path(), &script)).await.expect("start");
        let files = [handle._files.conf.clone(), handle._files.err.clone()];
        assert!(files.iter().all(|f| f.exists()));

        handle.shutdown().await;
        drop(handle);
        assert!(!files.iter().any(|f| f.exists()), "{files:?}");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_files_of_running_players_are_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ours = format!("{}-7.conf", std::process::id());
        for name in [ours.as_str(), "999999999-0.conf", "999999999-0.log", "config", "stderr.log"] {
            std::fs::write(dir.path().join(name), "").expect("write");
        }
        remove_stale_files(dir.path());
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, [ours]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_config_dir_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let conf_dir = crate::cache::try_ensure_cache_dir().expect("cache dir").join("cava");
        std::fs::create_dir_all(&conf_dir).expect("create");
        std::fs::set_permissions(&conf_dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let _started = spawn(&fake_cava(dir.path(), &script)).await.expect("start");
        let mode = std::fs::metadata(&conf_dir).expect("stat").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_cava_blanks_the_bars() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let cfg = CavaConfig { pause_grace_secs: 0, ..fake_cava(dir.path(), &script) };
        for stop in [CavaControl::stop, CavaControl::pause] {
            let (control, mut events) = controller(cfg.clone());
            control.play();
            next_frame(&mut events).await;
            stop(&control);

            let mut last = Vec::new();
            let quiet = std::time::Duration::from_millis(500);
            while let Ok(Some(event)) = tokio::time::timeout(quiet, events.recv()).await {
                if let CavaEvent::Frame(frame) = event {
                    last = frame;
                }
            }
            assert_eq!(last, [0; BARS]);
            control.shutdown().await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn controller_starts_and_stops_cava() {
        let dir = tempfile::tempdir().expect("tempdir");
        let script = format!("while true; do printf '{}'; sleep 0.01; done", "x".repeat(BARS));
        let cfg = fake_cava(dir.path(), &script);
        let (control, mut events) = controller(cfg);

        control.play();
        let mut started = false;
        let mut framed = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, events.recv()).await {
                Ok(Some(CavaEvent::Started)) => started = true,
                Ok(Some(CavaEvent::Frame(frame))) => {
                    assert_eq!(frame.len(), BARS);
                    framed = true;
                    break;
                }
                Ok(Some(CavaEvent::Stopped(e))) => panic!("cava stopped: {e}"),
                Ok(None) => break,
                Err(_) => break,
            }
        }
        assert!(started, "cava never reported Started");
        assert!(framed, "no frames arrived");

        control.stop();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        while events.try_recv().is_ok() {}
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(events.try_recv().is_err(), "frames continued after Stop");

        control.shutdown().await;
    }
}
