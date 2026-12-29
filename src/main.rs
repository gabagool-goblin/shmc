use anyhow::{bail, Context, Result};
use cli::{BareCommand, ConfigMode};
use shmc::config::watch::Stamp;
use shmc::lifecycle::{self, Outcome};
use shmc::ui::{self, Msg};
use shmc::{config, playback, plex, setup};
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc::UnboundedSender, watch};

mod cli;
mod commands;
mod logging;
mod start;
mod ui_loop;

fn main() {
    if let Err(e) = run() {
        to_stderr(&format!("shmc: {e:#}"));
        std::process::exit(1);
    }
}

/// `eprintln!` panics once the terminal is gone.
fn to_stderr(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn run() -> Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let explicit = cli::config_arg(&args);
    let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let config_path = explicit.or_else(config::config_path);

    if args.iter().any(|a| matches!(a.as_str(), "--version" | "-V" | "-v")) {
        return commands::to_stdout(|out| {
            writeln!(out, "shmc {} ({})", env!("CARGO_PKG_VERSION"), env!("SHMC_GIT_SHA"))
        });
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let help = cli::help(config_path.as_deref());
        return commands::to_stdout(|out| out.write_all(help.as_bytes()));
    }

    if let Err(msg) = cli::validate(&args) {
        eprintln!("{msg}");
        std::process::exit(2);
    }
    let args = cli::command_args(&args);

    if args.iter().any(|a| a == "update") {
        return shmc::update::run(args.iter().any(|a| a == "--check"));
    }
    if let Some(pos) = args.iter().position(|a| a == "cache") {
        return commands::cache_command(&args[pos + 1..]);
    }
    if let Some(pos) = args.iter().position(|a| a == "log") {
        return commands::log_command(&args[pos + 1..]);
    }

    let Some(config_path) = config_path else {
        bail!(config::NO_HOME);
    };
    if config::cache_dir().is_none() {
        bail!(config::NO_HOME);
    }

    logging::init();
    let rt = tokio::runtime::Runtime::new().context("tokio runtime")?;
    let mut signals = {
        let _enter = rt.enter();
        lifecycle::install_signal_handlers().context("installing signal handlers")?
    };

    if let Some(mode) = cli::config_mode(&args) {
        let mut cfg = read_config(&config_path)?.unwrap_or_default();
        cfg.set_themes_dir(&config_path);
        match mode {
            ConfigMode::Check => {
                return commands::check_config(&rt, &cfg, &config_path);
            }
            ConfigMode::List => {
                return commands::to_stdout(|out| out.write_all(cfg.settings_list().as_bytes()));
            }
            ConfigMode::Edit => {
                if !setup::can_prompt() {
                    return commands::check_config(&rt, &cfg, &config_path);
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
                let restored = ui::term::restore(terminal);
                return result.and(restored);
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

    if cli::bare_command(&args) == BareCommand::Setup {
        println!();
        println!("configuration saved; run 'shmc' to start, or 'shmc config --check' to check it");
        return Ok(());
    }

    if !std::io::stdout().is_terminal() {
        bail!("the player needs a terminal to draw in; its output goes somewhere else");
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
            started = start::start(cfg, client_id) => Some(started),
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

    rt.spawn(quit_on_signal(
        signals.clone(),
        started.msg_tx.clone(),
        started.mpv.clone(),
        started.cava.clone(),
    ));

    if let Some(arg) = &started.mpv.ignored_setting {
        eprintln!(
            "note: ignoring mpv.extra_args entry {arg:?}: a custom mpv log file would \
             receive the unredacted Plex token"
        );
    }

    let result = (|| {
        ui::term::install_panic_hook();
        let mut terminal = ui::term::setup()?;
        let result =
            ui_loop::run(&mut terminal, &mut started, rt.handle(), &config_path, config_stamp);
        let restored = ui::term::restore(terminal);
        result.and_then(|end| restored.map(|()| end))
    })();

    rt.block_on(started.mpv.shutdown());
    if let Some(cava) = started.cava.take() {
        rt.block_on(cava.shutdown());
    }
    if let Some(reporter) = started.reporter.take() {
        rt.block_on(reporter.finish(Duration::from_secs(2)));
    }
    // Dropping the runtime would wait for a stuck name lookup.
    rt.shutdown_timeout(Duration::from_millis(500));

    let outcome = match (result, *signals.borrow()) {
        (Err(_), Some(n)) => Outcome::Signal(n),
        (result, signal) => Outcome::of(result?, signal),
    };
    if let Some(message) = outcome.message() {
        to_stderr(message);
    }
    if outcome != Outcome::Clean {
        std::process::exit(outcome.exit_code());
    }
    Ok(())
}

/// Ends the run from here if the UI loop does not: it can be stuck on a terminal that takes no
/// output.
async fn quit_on_signal(
    mut signals: watch::Receiver<Option<i32>>,
    ui: UnboundedSender<Msg>,
    mpv: playback::MpvHandle,
    cava: Option<playback::cava::CavaControl>,
) {
    let Ok(signal) = signals.wait_for(|sig| sig.is_some()).await.map(|sig| *sig) else { return };
    let _ = ui.send(Msg::Quit);
    tokio::time::sleep(FORCE_QUIT_AFTER).await;
    mpv.shutdown().await;
    if let Some(cava) = cava {
        cava.shutdown().await;
    }
    // Can block like the UI loop does.
    let restored = tokio::task::spawn_blocking(ui::term::restore_if_active);
    let _ = tokio::time::timeout(Duration::from_millis(200), restored).await;
    std::process::exit(Outcome::Signal(signal.unwrap_or(0)).exit_code());
}

/// Longer than an ordinary quit, which can wait 2 s for a change and 2 s for the last report.
const FORCE_QUIT_AFTER: Duration = Duration::from_secs(6);

/// `None` when there is no file; one that cannot be looked at is an error.
fn read_config(path: &PathBuf) -> Result<Option<config::Config>> {
    let exists = path.try_exists().with_context(|| format!("cannot read {}", path.display()))?;
    exists.then(|| config::Config::read(path)).transpose()
}

fn load_or_setup(
    rt: &tokio::runtime::Runtime,
    config_path: &PathBuf,
    args: &[String],
) -> Result<(config::Config, Option<Stamp>)> {
    let wants_setup = cli::bare_command(args) == BareCommand::Setup;
    let stamp = config::watch::stamp(config_path);

    let existing = read_config(config_path)?;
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
