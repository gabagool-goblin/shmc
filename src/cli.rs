//! The command line. Unknown words are refused before any side effect.

use shmc::config;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const COMMANDS: &[&str] = &["config", "setup", "cache", "log", "update"];

/// `-h`, `-V` and `-v` are left out: every one-letter flag is a near miss for them.
const OPTIONS: &[&str] = &["--version", "--help", "--config", "--check", "--list"];

const CONFIG_OPTIONS: &[&str] = &["--check", "--list"];

const HINT: &str = "Try 'shmc --help' for the list of commands.";

/// `Err` is the message for stderr, already formatted.
pub fn validate(args: &[String]) -> Result<(), String> {
    let mut command: Option<&str> = None;
    let mut config_options: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();

        match arg {
            "--version" | "-V" | "-v" | "--help" | "-h" => {
                i += 1;
                continue;
            }
            "--config" => {
                let file = args.get(i + 1).map_or("", String::as_str);
                if file.is_empty() || OPTIONS.contains(&file) {
                    return Err(format!("shmc: '--config' needs a file name\n{HINT}"));
                }
                i += 2;
                continue;
            }
            _ => {}
        }

        if let Some(opt) = CONFIG_OPTIONS.iter().find(|o| **o == arg) {
            config_options.push(opt);
            i += 1;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--config=") {
            if value.is_empty() {
                return Err(format!("shmc: '--config' needs a file name\n{HINT}"));
            }
            i += 1;
            continue;
        }

        if let Some(cmd) = COMMANDS.iter().find(|c| **c == arg) {
            if let Some(prev) = command {
                return Err(format!("shmc: '{prev}' and '{cmd}' cannot be combined\n{HINT}"));
            }
            command = Some(cmd);
            i += 1;
            continue;
        }

        if let Some(cmd) = command {
            match cmd {
                "cache" => {
                    if arg == "clear" {
                        i += 1;
                        continue;
                    }
                    return Err(format!(
                        "shmc cache: unknown argument '{arg}'\nusage: shmc cache [clear]"
                    ));
                }
                "log" => {
                    if arg.parse::<usize>().is_ok() {
                        i += 1;
                        continue;
                    }
                    return Err(format!(
                        "shmc log: expected a number of lines, got '{arg}'\nusage: shmc log [N]"
                    ));
                }
                _ => {}
            }
            if is_option(arg) {
                return Err(unknown_option(arg));
            }
            return Err(format!("shmc {cmd}: unknown argument '{arg}'\n{HINT}"));
        }

        if is_option(arg) {
            return Err(unknown_option(arg));
        }
        return Err(format!("shmc: unknown command '{arg}'{}\n{HINT}", suggestion(arg, COMMANDS)));
    }

    if config_options.len() > 1 {
        return Err(format!(
            "shmc: '{}' and '{}' cannot be combined\n{HINT}",
            config_options[0], config_options[1]
        ));
    }
    let allowed = |opt: &str| match command {
        Some("config") => true,
        Some("update") => opt == "--check",
        _ => false,
    };
    if let Some(opt) = config_options.iter().find(|o| !allowed(o)) {
        let homes =
            if *opt == "--check" { "'shmc config' or 'shmc update'" } else { "'shmc config'" };
        return Err(format!("shmc: '{opt}' needs {homes}\n{HINT}"));
    }
    Ok(())
}

/// A bare `-` is a word.
fn is_option(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-')
}

fn unknown_option(arg: &str) -> String {
    format!("shmc: unknown option '{arg}'{}\n{HINT}", suggestion(arg, OPTIONS))
}

/// A near miss on a command or option: `confg` → `config`, `--chek` → `--check`.
fn suggestion(word: &str, candidates: &[&str]) -> String {
    let lower = word.to_lowercase();
    let mut best: Option<&str> = None;
    let mut best_distance = usize::MAX;
    for candidate in candidates {
        let distance = edit_distance(&lower, candidate);
        if distance <= 2 && distance < best_distance {
            best = Some(candidate);
            best_distance = distance;
        }
    }
    match best {
        Some(candidate) => format!("\n  did you mean '{candidate}'?"),
        None => String::new(),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigMode {
    Edit,
    Check,
    List,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BareCommand {
    Player,
    Setup,
}

pub fn bare_command(args: &[String]) -> BareCommand {
    if args.iter().any(|a| a == "setup") {
        BareCommand::Setup
    } else {
        BareCommand::Player
    }
}

/// `--config FILE` or `--config=FILE`; the last one wins.
pub fn config_arg(args: &[OsString]) -> Option<PathBuf> {
    let joined = |a: &OsString| a.as_bytes().strip_prefix(b"--config=").map(<[u8]>::to_vec);
    let i = args.iter().rposition(|a| a == "--config" || joined(a).is_some())?;
    let value = match joined(&args[i]) {
        Some(value) => OsString::from_vec(value),
        None => args.get(i + 1)?.clone(),
    };
    (!value.is_empty()).then(|| PathBuf::from(value))
}

/// `args` without `--config FILE`, so a config file named `setup` is not the command.
pub fn command_args(args: &[String]) -> Vec<String> {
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

pub fn config_mode(args: &[String]) -> Option<ConfigMode> {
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

pub fn help(config_path: Option<&Path>) -> String {
    format!(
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
         Config: {}\n",
        env!("CARGO_PKG_VERSION"),
        config_path.map_or_else(|| config::NO_HOME.into(), |p| p.display().to_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn documented_invocations_accepted() {
        for v in [
            &[][..],
            &["config"][..],
            &["config", "--check"][..],
            &["config", "--list"][..],
            &["setup"][..],
            &["update"][..],
            &["update", "--check"][..],
            &["cache"][..],
            &["cache", "clear"][..],
            &["log"][..],
            &["log", "30"][..],
            &["--version"][..],
            &["--help"][..],
            &["-h"][..],
            &["--config", "/tmp/shmc.toml", "config", "--check"][..],
        ] {
            assert!(validate(&args(v)).is_ok(), "{v:?} should be accepted");
        }
    }

    #[test]
    fn unknown_command_suggests_near_miss() {
        let err = validate(&args(&["confg"])).unwrap_err();
        assert!(err.contains("unknown command 'confg'"), "{err}");
        assert!(err.contains("did you mean 'config'"), "{err}");

        let err = validate(&args(&["Config"])).unwrap_err();
        assert!(err.contains("did you mean 'config'"), "{err}");

        let err = validate(&args(&["doctor"])).unwrap_err();
        assert!(err.contains("unknown command 'doctor'"), "{err}");

        let err = validate(&args(&["random"])).unwrap_err();
        assert!(err.contains("unknown command 'random'"), "{err}");
        assert!(!err.contains("did you mean"), "{err}");
    }

    #[test]
    fn unknown_options_are_refused() {
        let err = validate(&args(&["--nonsense"])).unwrap_err();
        assert!(err.contains("unknown option '--nonsense'"), "{err}");

        let err = validate(&args(&["--chek"])).unwrap_err();
        assert!(err.contains("did you mean '--check'"), "{err}");
    }

    #[test]
    fn config_options_need_config_command() {
        let err = validate(&args(&["--check"])).unwrap_err();
        assert!(err.contains("needs 'shmc config' or 'shmc update'"), "{err}");

        let err = validate(&args(&["config", "--check", "--list"])).unwrap_err();
        assert!(err.contains("cannot be combined"), "{err}");

        let err = validate(&args(&["update", "--list"])).unwrap_err();
        assert!(err.contains("needs 'shmc config'"), "{err}");
    }

    #[test]
    fn two_commands_cannot_be_combined() {
        let err = validate(&args(&["config", "log"])).unwrap_err();
        assert!(err.contains("cannot be combined"), "{err}");
    }

    #[test]
    fn config_path_is_not_a_command() {
        assert!(validate(&args(&["--config", "/tmp/log", "config"])).is_ok());
        assert!(validate(&args(&["--config=/tmp/log", "config"])).is_ok());
        let err = validate(&args(&["--config"])).unwrap_err();
        assert!(err.contains("needs a file name"), "{err}");
        let err = validate(&args(&["--config="])).unwrap_err();
        assert!(err.contains("needs a file name"), "{err}");
        for bad in
            [&["--config", ""][..], &["--config", "--list"], &["--config", "--check", "config"]]
        {
            assert!(validate(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn subcommands_reject_stray_arguments() {
        let err = validate(&args(&["cache", "clean"])).unwrap_err();
        assert!(err.contains("unknown argument 'clean'"), "{err}");

        let err = validate(&args(&["log", "abc"])).unwrap_err();
        assert!(err.contains("number of lines"), "{err}");

        // A negative count is a bad argument, not an unknown option.
        let err = validate(&args(&["log", "-5"])).unwrap_err();
        assert!(err.contains("number of lines"), "{err}");
        assert!(!err.contains("unknown option"), "{err}");
    }

    #[test]
    fn config_path_accepts_both_spellings_last_wins() {
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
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
        assert_eq!(bare_command(&args(&["setup"])), BareCommand::Setup);
        assert_eq!(bare_command(&args(&["setup", "--config", "x"])), BareCommand::Setup);
    }
}
