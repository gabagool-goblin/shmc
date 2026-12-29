use anyhow::{bail, Context, Result};
use shmc::config::watch::Stamp;
use shmc::lifecycle::{self, Outcome, UiEnd};
use shmc::{cache, config, doctor, playback, plex, redact, setup, ui};
use std::path::PathBuf;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tracing_subscriber::EnvFilter;
use ui::app::{spawn_plex_worker, PlexHandle, Tab};
use ui::{App, Msg};

mod cli;

#[derive(Debug, PartialEq, Eq)]
enum ConfigMode {
    Edit,
    Check,
    List,
}

#[derive(Debug, PartialEq, Eq)]
enum BareCommand {
    Player,
    Setup,
}

fn bare_command(args: &[String]) -> BareCommand {
    if args.iter().any(|a| a == "setup") {
        BareCommand::Setup
    } else {
        BareCommand::Player
    }
}

/// `--config FILE` or `--config=FILE`; the last one wins.
fn config_arg(args: &[String]) -> Option<PathBuf> {
    let i = args.iter().rposition(|a| a == "--config" || a.starts_with("--config="))?;
    let arg = &args[i];
    if let Some(value) = arg.strip_prefix("--config=") {
        return (!value.is_empty()).then(|| PathBuf::from(value));
    }
    args.get(i + 1).map(PathBuf::from)
}

/// `args` without `--config FILE`, so a config file named `setup` is not the command.
fn command_args(args: &[String]) -> Vec<String> {
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--config" {
            it.next();
        } else if !arg.starts_with("--config=") {
            rest.push(arg.clone());
        }
    }
    rest
}

fn config_mode(args: &[String]) -> Option<ConfigMode> {
    if !args.iter().any(|a| a == "config") {
        return None;
    }
    Some(if args.iter().any(|a| a == "--check") {
        ConfigMode::Check
    } else if args.iter().any(|a| a == "--list") {
        ConfigMode::List
    } else {
        ConfigMode::Edit
    })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("shmc: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let explicit = config_arg(&args);
    let config_path = explicit.or_else(config::config_path);

    if args.iter().any(|a| matches!(a.as_str(), "--version" | "-V" | "-v")) {
        println!("shmc {} ({})", env!("CARGO_PKG_VERSION"), env!("SHMC_GIT_SHA"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help(config_path.as_deref());
        return Ok(());
    }

    if let Err(msg) = cli::validate(&args) {
        eprintln!("{msg}");
        std::process::exit(2);
    }
    let args = command_args(&args);

    if args.iter().any(|a| a == "update") {
        return shmc::update::run(args.iter().any(|a| a == "--check"));
    }
    if let Some(pos) = args.iter().position(|a| a == "cache") {
        return cache_command(&args[pos + 1..]);
    }
    if let Some(pos) = args.iter().position(|a| a == "log") {
        return log_command(&args[pos + 1..]);
    }

    let Some(config_path) = config_path else {
        bail!(config::NO_HOME);
    };
    if config::cache_dir().is_none() {
        bail!(config::NO_HOME);
    }

    init_logging();
    let rt = tokio::runtime::Runtime::new().context("tokio runtime")?;
    let mut signals = {
        let _enter = rt.enter();
        lifecycle::install_signal_handlers().context("installing signal handlers")?
    };

    if let Some(mode) = config_mode(&args) {
        let mut cfg = read_config_or_default(&config_path)?;
        cfg.set_themes_dir(&config_path);
        match mode {
            ConfigMode::Check => {
                return check_config(&rt, &cfg, &config_path);
            }
            ConfigMode::List => {
                return to_stdout(|out| out.write_all(cfg.settings_list().as_bytes()));
            }
            ConfigMode::Edit => {
                if !setup::can_prompt() {
                    return check_config(&rt, &cfg, &config_path);
                }
                let (appearance, problems) = ui::theme::appearance_from_config(&cfg.theme);
                ui::theme::set_appearance(appearance, cfg.ui.ascii_icons());
                for problem in problems {
                    eprintln!("note: {problem}");
                }
                ui::term::install_panic_hook();
                let mut terminal = ui::term::setup()?;
                let mut screen = ui::config_screen::Screen::new(config_path.clone(), cfg);
                let result = screen.run(&mut terminal);
                ui::term::restore(&mut terminal)?;
                result?;
                return Ok(());
            }
        }
    }

    let (mut cfg, config_stamp) = load_or_setup(&rt, &config_path, &args)?;
    cfg.set_themes_dir(&config_path);
    let (appearance, problems) = ui::theme::appearance_from_config(&cfg.theme);
    ui::theme::set_appearance(appearance, cfg.ui.ascii_icons());
    for problem in problems {
        eprintln!("note: {problem}");
    }
    for problem in ui::keymap::Keymap::from_table(&cfg.keys).1 {
        eprintln!("note: {problem}; using the default keys");
    }

    if bare_command(&args) == BareCommand::Setup {
        println!();
        println!("configuration saved; run 'shmc' to start, or 'shmc config --check' to check it");
        return Ok(());
    }

    // Dropping an unfinished start kills a spawned mpv.
    lifecycle::begin_orderly();
    let mut client_id_failed = false;
    let client_id = if cfg.plex.report_playback || cfg.plex.allow_writes {
        let dir = config_path.parent().unwrap_or_else(|| std::path::Path::new("."));
        match plex::client_id::load_or_create(dir) {
            Ok(id) => Some(id),
            Err(e) => {
                if cfg.plex.report_playback {
                    tracing::warn!("playback reports are off: cannot store the client id: {e}");
                    client_id_failed = true;
                } else {
                    tracing::warn!("radio is off: cannot store the client id: {e}");
                }
                None
            }
        }
    } else {
        None
    };
    let started = rt.block_on(async {
        tokio::select! {
            started = start(cfg, client_id) => Some(started),
            _ = signals.wait_for(|sig| sig.is_some()) => None,
        }
    });
    let Some(started) = started else {
        let n = (*signals.borrow()).unwrap_or(0);
        std::process::exit(Outcome::Signal(n).exit_code());
    };
    let mut started = started?;
    if client_id_failed {
        let _ = started
            .msg_tx
            .send(Msg::Error("playback reports are off: cannot store the client id".into()));
    }

    {
        let tx = started.msg_tx.clone();
        let mut signals = signals.clone();
        rt.spawn(async move {
            if signals.wait_for(|sig| sig.is_some()).await.is_ok() {
                let _ = tx.send(Msg::Quit);
            }
        });
    }

    if let Some(arg) = &started.mpv.ignored_setting {
        eprintln!(
            "note: ignoring mpv.extra_args entry {arg:?}: a custom mpv log file would \
             receive the unredacted Plex token"
        );
    }

    let result = (|| {
        ui::term::install_panic_hook();
        let mut terminal = ui::term::setup()?;
        let result = ui_loop(&mut terminal, &mut started, &config_path, config_stamp);
        ui::term::restore(&mut terminal)?;
        result
    })();

    rt.block_on(started.mpv.shutdown());
    if let Some(reporter) = started.reporter.take() {
        rt.block_on(reporter.finish(std::time::Duration::from_secs(2)));
    }
    if let Some(cava) = started.cava.take() {
        cava.shutdown();
    }
    // Let the controller reap cava before the runtime drops.
    rt.block_on(async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    });

    let outcome = Outcome::of(result?, *signals.borrow());
    if let Some(message) = outcome.message() {
        eprintln!("{message}");
    }
    if outcome != Outcome::Clean {
        std::process::exit(outcome.exit_code());
    }
    Ok(())
}

fn check_config(
    rt: &tokio::runtime::Runtime,
    cfg: &config::Config,
    path: &std::path::Path,
) -> Result<()> {
    let report = rt.block_on(doctor::collect(cfg, path, true));
    to_stdout(|out| out.write_all(report.render("shmc config --check").as_bytes()))?;
    std::process::exit(i32::from(report.failures > 0));
}

fn read_config_or_default(path: &PathBuf) -> Result<config::Config> {
    if path.exists() {
        config::Config::read(path)
    } else {
        Ok(config::Config::default())
    }
}

fn load_or_setup(
    rt: &tokio::runtime::Runtime,
    config_path: &PathBuf,
    args: &[String],
) -> Result<(config::Config, Option<Stamp>)> {
    let wants_setup = bare_command(args) == BareCommand::Setup;
    let stamp = config::watch::stamp(config_path);

    let existing =
        if config_path.exists() { Some(config::Config::read(config_path)?) } else { None };
    let incomplete = existing.as_ref().is_none_or(|c| c.needs_setup());

    if wants_setup || incomplete {
        if !setup::can_prompt() {
            if wants_setup {
                bail!("'shmc setup' needs an interactive terminal");
            }
            bail!("{}", setup::hint(config_path));
        }
        let cfg = rt.block_on(setup::interactive(config_path, existing))?;
        return Ok((cfg, config::watch::stamp(config_path)));
    }

    Ok((existing.expect("config exists"), stamp))
}

fn print_help(config_path: Option<&std::path::Path>) {
    println!(
        "shmc {} — terminal music player for Plex\n\
         \n\
         USAGE:\n\
         \x20 shmc                 start the player\n\
         \x20 shmc config          edit settings and run checks\n\
         \x20 shmc config --check  check config, server, mpv, cava and terminal\n\
         \x20 shmc config --list   print every setting and its default\n\
         \x20 shmc setup           (re)write the config interactively\n\
         \x20 shmc update          replace this binary with the latest release\n\
         \x20 shmc update --check  say whether a newer release exists\n\
         \x20 shmc cache           show the cache size and log location\n\
         \x20 shmc cache clear     delete cached album art\n\
         \x20 shmc log [N]         print the last N lines of the logs, 60 by default\n\
         \x20 shmc --version       print version\n\
         \x20 shmc --config FILE   use a different config file\n\
         \n\
         Config: {}",
        env!("CARGO_PKG_VERSION"),
        config_path.map_or_else(|| config::NO_HOME.into(), |p| p.display().to_string())
    );
}

const NO_LOG_DIR: &str = "no private directory for the logs";

fn cache_command(rest: &[String]) -> Result<()> {
    let Some(root) = config::cache_dir() else {
        bail!(config::NO_HOME);
    };
    println!("shmc cache");
    println!("  path: {}", root.display());

    if rest.iter().any(|a| a == "clear") {
        let freed = cache::clear_art().context("clearing the album art cache")?;
        println!("  cleared album art, freed {}", cache::human_bytes(freed));
        return Ok(());
    }

    let art = cache::dir_stats(&root.join("art"));
    let total = cache::dir_stats(&root);
    println!("  album art: {} files, {}", art.files, cache::human_bytes(art.bytes));
    println!("  total:     {} files, {}", total.files, cache::human_bytes(total.bytes));
    if let Some(logs) = config::usable_log_dir() {
        let size = |name| std::fs::metadata(logs.join(name)).map_or(0, |m| m.len());
        let (log, mpv_log) = (size("shmc.log"), size("mpv.log"));
        println!("  logs:      {}", logs.display());
        println!(
            "             {} (shmc.log {} + mpv.log {})",
            cache::human_bytes(log + mpv_log),
            cache::human_bytes(log),
            cache::human_bytes(mpv_log)
        );
    } else {
        println!("  logs:      {NO_LOG_DIR}");
    }
    println!();
    println!("  'shmc cache clear' empties it");
    Ok(())
}

fn log_command(rest: &[String]) -> Result<()> {
    let lines: usize = rest.iter().filter_map(|a| a.parse().ok()).next().unwrap_or(60);
    let root = config::usable_log_dir().context(NO_LOG_DIR)?;
    to_stdout(|out| {
        for name in ["shmc.log", "mpv.log"] {
            let path = root.join(name);
            writeln!(out, "== {} ({}) ==", path.display(), name)?;
            match log_tail(&path, lines) {
                Ok(tail) => {
                    for line in &tail {
                        writeln!(out, "{line}")?;
                    }
                }
                Err(e) => writeln!(out, "  (cannot read: {e})")?,
            }
            writeln!(out)?;
        }
        Ok(())
    })
}

fn to_stdout(write: impl FnOnce(&mut dyn std::io::Write) -> std::io::Result<()>) -> Result<()> {
    match write(&mut std::io::stdout().lock()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(Into::into),
    }
}

/// mpv logs file names and tags as they are: not always UTF-8, and with any control codes.
fn log_tail(path: &std::path::Path, lines: usize) -> std::io::Result<Vec<String>> {
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let text = redact::redact_secrets(&text);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    Ok(all[start..].iter().map(|l| redact::escape_field(l)).collect())
}

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

struct RedactedLog<W>(W);

impl<W: std::io::Write> std::io::Write for RedactedLog<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let text = redact::redact_secrets(&text);
        let (body, tail) = match text.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (text.as_str(), ""),
        };
        // one write, so lines from other threads cannot land inside it
        let line = redact::escape_field(body) + tail;
        std::io::Write::write_all(&mut self.0, line.as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut self.0)
    }
}

fn init_logging() {
    let Some(log_path) = config::usable_log_dir().map(|dir| dir.join("shmc.log")) else {
        return;
    };
    if std::fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES {
        let rotated = log_path.with_extension("log.1");
        let _ = std::fs::rename(&log_path, &rotated);
        let _ = cache::set_private(&rotated);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(concat!(env!("CARGO_CRATE_NAME"), "=info"))),
        )
        .with_writer(move || {
            let file = cache::open_private(&log_path, true)
                .unwrap_or_else(|_| std::fs::File::create("/dev/null").expect("/dev/null"));
            RedactedLog(file)
        })
        .with_ansi(false)
        .init();
}

struct Started {
    cfg: config::Config,
    msg_rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
    msg_tx: UnboundedSender<Msg>,
    plex: PlexHandle,
    mpv: playback::MpvHandle,
    cava: Option<playback::cava::CavaControl>,
    reporter: Option<plex::report::Reporter>,
    mpris: Option<UnboundedSender<playback::mpris::MprisCmd>>,
    picker: Option<ratatui_image::picker::Picker>,
    art_enabled: bool,
    has_client_id: bool,
}

async fn start(cfg: config::Config, client_id: Option<String>) -> Result<Started> {
    let has_client_id = client_id.is_some();
    let client = plex::PlexClient::new(&cfg.plex.server, &cfg.plex.token);

    let section = if !cfg.plex.music_section.is_empty() {
        cfg.plex.music_section.clone()
    } else {
        let sections = client
            .music_sections()
            .await
            .context("cannot reach Plex; check plex.server and plex.token in the config, or run 'shmc config --check'")?;
        match sections.first() {
            Some(s) => {
                tracing::info!(
                    section = %redact::escape_field(&s.title),
                    key = %s.key,
                    "using music library"
                );
                s.key.clone()
            }
            None => bail!(
                "no music library on {}; add one in Plex first",
                redact::shown_server(&cfg.plex.server)
            ),
        }
    };

    let mut picker = ui::image_picker();
    let mut art_enabled = cfg.album_art.backend != "none";
    if let Some(p) = picker.as_mut() {
        use ratatui_image::picker::ProtocolType;
        match cfg.album_art.backend.as_str() {
            "kitty" => p.set_protocol_type(ProtocolType::Kitty),
            "iterm2" => p.set_protocol_type(ProtocolType::Iterm2),
            "sixel" => p.set_protocol_type(ProtocolType::Sixel),
            "halfblocks" => p.set_protocol_type(ProtocolType::Halfblocks),
            _ => {}
        }
        tracing::info!(
            protocol = ?p.protocol_type(),
            cell = ?p.font_size(),
            "terminal image protocol"
        );
    } else if art_enabled {
        tracing::warn!("terminal reports no image protocol; album art disabled");
        art_enabled = false;
    }

    let (mpv, mut mpv_events) = playback::mpv::spawn(&cfg.mpv).await.context("starting mpv")?;

    let (msg_tx, msg_rx) = unbounded_channel::<Msg>();

    {
        let fwd_tx = msg_tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = mpv_events.recv().await {
                if fwd_tx.send(Msg::Mpv(ev)).is_err() {
                    break;
                }
            }
        });
    }

    let reporter = client_id.clone().filter(|_| cfg.plex.report_playback).map(|id| {
        let tx = msg_tx.clone();
        plex::report::Reporter::spawn(client.clone(), id, move |note| {
            let _ = tx.send(Msg::Error(note));
        })
    });

    let mpris = {
        let tx = msg_tx.clone();
        playback::mpris::spawn(move |key| {
            let _ = tx.send(Msg::MediaKey(key));
        })
    };

    let plex_tx = spawn_plex_worker(
        client,
        section,
        msg_tx.clone(),
        cfg.album_art.cache_mb,
        cfg.album_art.max_size_px,
        client_id,
    );
    let _ = plex_tx.send(ui::app::PlexCmd::LoadArtists);
    if cfg.ui.release_types {
        let _ = plex_tx.send(ui::app::PlexCmd::LoadReleaseTypes);
    }

    if cfg.ui.check_for_updates {
        let tx = msg_tx.clone();
        tokio::spawn(async move {
            if let Some(msg) = shmc::update::launch_notice().await {
                let _ = tx.send(Msg::UpdateAvailable(msg));
            }
        });
    }

    let cava = if cfg.cava.enabled && cfg.ui.visualizer_pct > 0 {
        let (control, mut events) = playback::cava::controller(cfg.cava.clone());
        // The pane would read "off" until playback starts.
        let _ = msg_tx.send(Msg::CavaReady);
        let fwd_tx = msg_tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                let msg = match ev {
                    playback::cava::CavaEvent::Frame(frame) => Msg::Cava(frame),
                    playback::cava::CavaEvent::Started => Msg::CavaReady,
                    playback::cava::CavaEvent::Stopped(hint) => Msg::CavaDead(hint),
                };
                if fwd_tx.send(msg).is_err() {
                    break;
                }
            }
        });
        Some(control)
    } else {
        None
    };

    spawn_keyboard_thread(msg_tx.clone());

    Ok(Started {
        cfg,
        msg_rx,
        msg_tx,
        plex: PlexHandle { tx: plex_tx },
        mpv,
        cava,
        reporter,
        mpris,
        picker,
        art_enabled,
        has_client_id,
    })
}

fn ui_msg(ev: crossterm::event::Event) -> Option<Msg> {
    use crossterm::event::Event;

    match ev {
        Event::Key(key) => Some(Msg::Key(Event::Key(key))),
        Event::Paste(text) => Some(Msg::Paste(text)),
        Event::Resize(..) => Some(Msg::Resize),
        _ => None,
    }
}

fn spawn_keyboard_thread(tx: UnboundedSender<Msg>) {
    struct QuitIfPanicking(UnboundedSender<Msg>);
    impl Drop for QuitIfPanicking {
        fn drop(&mut self) {
            if std::thread::panicking() {
                let _ = self.0.send(Msg::Quit);
            }
        }
    }

    std::thread::Builder::new()
        .name(ui::term::KEYBOARD_THREAD.into())
        .spawn(move || {
            let guard = QuitIfPanicking(tx.clone());
            loop {
                let ev = match crossterm::event::read() {
                    Ok(ev) => ev,
                    Err(e) => {
                        tracing::error!("reading the keyboard failed: {e}");
                        let _ = tx.send(Msg::Quit);
                        break;
                    }
                };
                let Some(msg) = ui_msg(ev) else { continue };
                if tx.send(msg).is_err() {
                    break;
                }
            }
            drop(guard);
        })
        .expect("spawning the keyboard thread");
}

const DEFAULT_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

fn frame_interval(cava_enabled: bool, visualizer_pct: u16, framerate: u32) -> std::time::Duration {
    if !cava_enabled || visualizer_pct == 0 {
        return DEFAULT_FRAME_INTERVAL;
    }
    let fps = u64::from(framerate.max(1));
    std::time::Duration::from_micros(1_000_000 / fps)
}

/// Counted from the last deadline, so a late or slow draw does not lower the frame rate.
fn next_draw(
    due: std::time::Instant,
    started: std::time::Instant,
    budget: std::time::Duration,
) -> std::time::Instant {
    (due + budget).max(started + budget / 2)
}

const POS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// While paused only a seek moves the clock, and no later update would repaint it.
fn clock_due(paused: bool, since_draw: std::time::Duration) -> bool {
    paused || since_draw >= POS_INTERVAL
}

const SLOW_DRAW: std::time::Duration = std::time::Duration::from_millis(150);

fn slow_draw(
    elapsed: std::time::Duration,
    last_logged: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    elapsed > SLOW_DRAW
        && last_logged.is_none_or(|t| now.duration_since(t) >= std::time::Duration::from_secs(1))
}

/// Keeps a fast producer from starving painting.
const MAX_COALESCE: usize = 1024;

#[derive(Default)]
struct Redraw {
    /// any message other than a cava frame or a clock update
    state: bool,
    cava: bool,
    pos: bool,
    shutdown: bool,
}

fn note_msg(msg: &Msg, redraw: &mut Redraw) {
    match msg {
        Msg::Cava(_) => redraw.cava = true,
        Msg::Mpv(playback::MpvEvent::Property { name, .. }) if name == "time-pos" => {
            redraw.pos = true;
        }
        _ => redraw.state = true,
    }
}

fn apply_msg(msg: Msg, app: &mut App, redraw: &mut Redraw) {
    note_msg(&msg, redraw);
    redraw.shutdown |= matches!(&msg, Msg::Mpv(playback::MpvEvent::Shutdown));
    app.handle_msg(msg);
    redraw.shutdown |= app.should_quit;
}

fn wants_redraw(redraw: &Redraw, viz_on: bool, pos_due: bool) -> bool {
    redraw.state || (redraw.cava && viz_on) || (redraw.pos && pos_due)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CavaWanted {
    Play,
    Pause,
    Stop,
}

fn cava_wanted(app: &App) -> CavaWanted {
    if app.stopped {
        CavaWanted::Stop
    } else if app.paused || app.tab != Tab::Queue || app.ui.visualizer_pct == 0 {
        CavaWanted::Pause
    } else {
        CavaWanted::Play
    }
}

/// Runs on the bare main thread (no tokio context), so `blocking_recv` is legal.
fn ui_loop(
    terminal: &mut ui::term::Term,
    started: &mut Started,
    config_path: &std::path::Path,
    config_stamp: Option<Stamp>,
) -> Result<UiEnd> {
    let cfg = &started.cfg;
    let mut app = App::new(
        cfg.plex.server.trim_end_matches('/').to_string(),
        cfg.plex.token.clone(),
        PlexHandle { tx: started.plex.tx.clone() },
        started.mpv.clone(),
        cfg.mpv.volume,
        started.picker.take(),
        started.art_enabled,
        cfg.album_art.max_size_px,
        started.msg_tx.clone(),
        ui::app::ui_settings::player_ui(cfg),
        &cfg.keys,
    );
    app.allow_writes = cfg.plex.allow_writes;
    app.request_playlists();
    app.set_leveling(cfg.mpv.leveling(), cfg.mpv.preamp_db());
    app.reporter = started.reporter.as_ref().map(|r| r.sender());
    app.mpris.tx = started.mpris.clone();
    let mut queue_file = app.restore_saved_queue(cfg.ui.restore_queue);
    let startup =
        ui::app::reload::Startup { cava: started.cava.is_some(), client_id: started.has_client_id };
    ui::app::reload::watch(
        config_path.to_path_buf(),
        config_stamp,
        cfg.clone(),
        startup,
        started.msg_tx.clone(),
    );

    let cava = started.cava.clone();
    let mut cava_state = cava_wanted(&app);
    let mut frame_budget =
        frame_interval(cfg.cava.enabled, cfg.ui.visualizer_pct, cfg.cava.framerate());
    let mut last_draw = std::time::Instant::now();
    let mut draw_due = last_draw;
    let mut last_slow_log: Option<std::time::Instant> = None;

    while let Some(msg) = started.msg_rx.blocking_recv() {
        let mut redraw = Redraw::default();
        apply_msg(msg, &mut app, &mut redraw);
        for _ in 0..MAX_COALESCE {
            match started.msg_rx.try_recv() {
                Ok(msg) => apply_msg(msg, &mut app, &mut redraw),
                Err(_) => break,
            }
        }
        if redraw.shutdown {
            break;
        }
        if let Some(path) = &queue_file {
            app.autosave_queue(path, std::time::Instant::now());
        }
        if let Some(new) = app.reloaded.take() {
            queue_file = app.queue_file_after(new.ui.restore_queue, queue_file);
            frame_budget =
                frame_interval(new.cava.enabled, app.ui.visualizer_pct, new.cava.framerate());
            if let Some(c) = &cava {
                c.configure(new.cava);
            }
        }

        let want = cava_wanted(&app);
        if want != cava_state {
            cava_state = want;
            if let Some(c) = &cava {
                match want {
                    CavaWanted::Play => c.play(),
                    CavaWanted::Pause => c.pause(),
                    CavaWanted::Stop => c.stop(),
                }
            }
        }
        app.sync_now_playing();

        let viz_on = app.tab == Tab::Queue && app.ui.visualizer_pct > 0;
        let pos_due = clock_due(app.paused, last_draw.elapsed());
        if !wants_redraw(&redraw, viz_on, pos_due) {
            continue;
        }

        let wait = draw_due.saturating_duration_since(std::time::Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
            for _ in 0..MAX_COALESCE {
                match started.msg_rx.try_recv() {
                    Ok(msg) => apply_msg(msg, &mut app, &mut redraw),
                    Err(_) => break,
                }
            }
            if redraw.shutdown {
                break;
            }
            app.sync_now_playing();
        }

        app.art.emitted = false;
        let drawn = std::time::Instant::now();
        draw_due = next_draw(draw_due, drawn, frame_budget);
        terminal.draw(|f| ui::views::draw(f, &mut app))?;
        last_draw = std::time::Instant::now();
        let took = last_draw.duration_since(drawn);
        if slow_draw(took, last_slow_log, last_draw) {
            last_slow_log = Some(last_draw);
            let px = match (app.art.prepared_rect, app.picker.as_ref()) {
                (Some(r), Some(p)) => {
                    let (cw, ch) = ui::picker_cell(p);
                    format!(
                        "{}x{}",
                        u32::from(r.width) * u32::from(cw),
                        u32::from(r.height) * u32::from(ch)
                    )
                }
                _ => "none".to_string(),
            };
            tracing::info!(
                "slow draw: {} ms, tab {:?}, cover sent {}, cover area {} px",
                took.as_millis(),
                app.tab,
                app.art.emitted,
                px
            );
        }
    }
    app.finish_reporting();
    let all_sent =
        app.finish_playlist_edits(&mut started.msg_rx, std::time::Duration::from_secs(2));
    if let Some(path) = &queue_file {
        app.save_queue(path);
    }
    Ok(match UiEnd::from_state(app.should_quit, app.mpv_exited) {
        UiEnd::Quit if !all_sent => UiEnd::ChangesLeft,
        end => end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_draws_are_logged_once_a_second() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let slow = Duration::from_millis(151);
        assert!(!slow_draw(Duration::from_millis(150), None, t0));
        assert!(slow_draw(slow, None, t0));
        assert!(!slow_draw(slow, Some(t0), t0 + Duration::from_millis(900)));
        assert!(slow_draw(slow, Some(t0), t0 + Duration::from_secs(1)));
    }

    #[test]
    fn log_writer_redacts_tokens() {
        use std::io::Write;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("shmc.log");
        let mut log = RedactedLog(std::fs::File::create(&path).expect("create log"));
        writeln!(log, "GET http://plex/x?X-Plex-Token=SECRETTOKEN123").expect("write");
        writeln!(log, "plain line").expect("write");
        log.flush().expect("flush");

        let text = std::fs::read_to_string(&path).expect("read back");
        assert!(!text.contains("SECRETTOKEN123"), "{text}");
        assert!(text.contains("X-Plex-Token=<redacted>"), "{text}");
        assert!(text.contains("plain line"), "{text}");
        assert_eq!(text.lines().count(), 2, "one event per line: {text}");
    }

    #[test]
    fn log_event_is_one_write() {
        use std::io::Write;

        struct Writes(Vec<Vec<u8>>);
        impl Write for Writes {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.push(buf.to_vec());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut log = RedactedLog(Writes(Vec::new()));
        log.write_all(b"WARN transport error, retrying attempt=2\n").expect("write");
        assert_eq!(
            log.0 .0,
            vec![b"WARN transport error, retrying attempt=2\n".to_vec()],
            "line and newline must reach the file together"
        );
    }

    #[test]
    fn shmc_log_handles_invalid_utf8_redacts_and_escapes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mpv.log");
        let mut bytes = b"opening \xff\xfe.flac\n".to_vec();
        bytes.extend_from_slice(b"GET http://plex/x?X-Plex-Token=SECRETTOKEN123\n");
        bytes.extend_from_slice(b"[display-tags]  Title: a\x1b[31mb\n");
        std::fs::write(&path, bytes).expect("write");

        let tail = log_tail(&path, 10).expect("an odd byte must not hide the log");
        assert_eq!(tail.len(), 3);
        let all = tail.join("\n");
        assert!(!all.contains("SECRETTOKEN123"), "{all}");
        assert!(all.contains("opening"), "{all}");
        assert!(!all.contains('\u{1b}'), "{all:?}");
    }

    #[test]
    fn newline_in_log_message_cannot_forge_line() {
        use std::io::Write;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("shmc.log");
        let mut log = RedactedLog(std::fs::File::create(&path).expect("create log"));
        writeln!(log, "track=Night\nMix level=warn forged").expect("write");
        log.flush().expect("flush");

        let text = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("Night\\nMix"), "{text}");
        assert!(text.ends_with('\n'), "the event's own newline stays: {text:?}");
    }

    #[test]
    fn only_resize_events_reach_ui() {
        use crossterm::event::{Event, KeyCode, KeyEvent, MouseEvent, MouseEventKind};

        assert!(matches!(ui_msg(Event::Resize(80, 24)), Some(Msg::Resize)));
        let mouse = MouseEvent {
            kind: MouseEventKind::Moved,
            column: 1,
            row: 1,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        assert!(ui_msg(Event::Mouse(mouse)).is_none());
        assert!(ui_msg(Event::FocusGained).is_none());
        assert!(matches!(
            ui_msg(Event::Key(KeyEvent::from(KeyCode::Char('j')))),
            Some(Msg::Key(_))
        ));
        assert!(matches!(ui_msg(Event::Paste("x".into())), Some(Msg::Paste(_))));
    }

    #[test]
    fn resize_wants_redraw() {
        let mut redraw = Redraw::default();
        note_msg(&Msg::Resize, &mut redraw);
        assert!(wants_redraw(&redraw, false, false));
    }

    #[test]
    fn cava_frames_repaint_only_when_visualizer_visible() {
        let cava = Redraw { cava: true, ..Redraw::default() };
        assert!(wants_redraw(&cava, true, false));
        assert!(!wants_redraw(&cava, false, false));
    }

    #[test]
    fn clock_updates_are_throttled() {
        let pos = Redraw { pos: true, ..Redraw::default() };
        assert!(wants_redraw(&pos, false, true));
        assert!(!wants_redraw(&pos, false, false));
    }

    #[test]
    fn seek_while_paused_repaints_the_clock() {
        let just_drawn = std::time::Duration::from_millis(5);
        assert!(clock_due(true, just_drawn));
        assert!(!clock_due(false, just_drawn));
        assert!(clock_due(false, POS_INTERVAL));
    }

    #[test]
    fn late_draws_keep_the_frame_rate() {
        use std::time::{Duration, Instant};
        let budget = Duration::from_millis(16);
        let t0 = Instant::now();
        let mut due = t0;
        for _ in 0..600 {
            due = next_draw(due, due + Duration::from_millis(3), budget);
        }
        assert_eq!(due - t0, budget * 600);

        let idle = t0 + Duration::from_secs(60);
        assert_eq!(next_draw(t0, idle, budget), idle + budget / 2, "no burst after a pause");
    }

    #[test]
    fn state_changes_always_repaint() {
        let state = Redraw { state: true, ..Redraw::default() };
        assert!(wants_redraw(&state, false, false));
        assert!(wants_redraw(&state, true, true));
    }

    #[test]
    fn config_path_accepts_both_spellings_last_wins() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(config_arg(&args(&[])), None);
        assert_eq!(
            config_arg(&args(&["--config", "a.toml", "config"])),
            Some(PathBuf::from("a.toml"))
        );
        assert_eq!(
            config_arg(&args(&["--config=a.toml", "config"])),
            Some(PathBuf::from("a.toml"))
        );
        assert_eq!(
            config_arg(&args(&["--config", "a.toml", "--config", "b.toml", "config"])),
            Some(PathBuf::from("b.toml"))
        );
        assert_eq!(config_arg(&args(&["--config", "config"])), Some(PathBuf::from("config")));
        assert_eq!(config_arg(&args(&["--config="])), None);
        assert_eq!(config_arg(&args(&["--config"])), None);
    }

    #[test]
    fn config_file_named_like_command_ok() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for name in ["setup", "config", "cache", "log"] {
            let rest = command_args(&args(&["--config", name]));
            assert_eq!(bare_command(&rest), BareCommand::Player, "{name}");
            assert_eq!(config_mode(&rest), None, "{name}");
            assert!(!rest.iter().any(|a| a == "cache" || a == "log"), "{name}");
        }
        assert_eq!(
            command_args(&args(&["config", "--config=x.toml", "--check", "--config", "log"])),
            args(&["config", "--check"])
        );
    }

    #[test]
    fn config_mode_distinguishes_edit_check_and_list() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(config_mode(&args(&["config"])), Some(ConfigMode::Edit));
        assert_eq!(config_mode(&args(&["config", "--check"])), Some(ConfigMode::Check));
        assert_eq!(
            config_mode(&args(&["--config", "x", "config", "--check"])),
            Some(ConfigMode::Check)
        );
        assert_eq!(config_mode(&args(&["config", "--list"])), Some(ConfigMode::List));
        assert_eq!(
            config_mode(&args(&["--config", "x", "config", "--list"])),
            Some(ConfigMode::List)
        );
        assert_eq!(config_mode(&args(&["--check"])), None);
    }

    #[test]
    fn bare_command_detects_setup() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(bare_command(&args(&["setup"])), BareCommand::Setup);
        assert_eq!(bare_command(&args(&["setup", "--config", "x"])), BareCommand::Setup);
    }

    #[test]
    fn frame_budget_follows_the_visualizer_framerate() {
        assert_eq!(frame_interval(true, 50, 60), std::time::Duration::from_micros(16_666));
        assert_eq!(frame_interval(true, 50, 30), std::time::Duration::from_micros(33_333));
        assert_eq!(frame_interval(false, 50, 60), DEFAULT_FRAME_INTERVAL);
        assert_eq!(frame_interval(true, 0, 60), DEFAULT_FRAME_INTERVAL);
    }
}
