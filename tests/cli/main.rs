use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod player;

#[test]
fn log_into_closed_pipe_exits_quietly() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("state");
    let logs = if cfg!(target_os = "macos") {
        home.path().join("Library/Logs/shmc")
    } else {
        state.join("shmc")
    };
    std::fs::create_dir_all(&logs).unwrap();
    // Far more than a pipe buffer holds, so a write fails once the reader is gone.
    std::fs::write(logs.join("shmc.log"), "a log line\n".repeat(100_000)).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_shmc"))
        .args(["log", "100000"])
        .env("HOME", home.path())
        .env("XDG_STATE_HOME", &state)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stderr.is_empty(), "{:?}: {stderr}", out.status);
}

#[test]
fn runtime_error_has_the_usage_error_prefix() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config.toml");
    std::fs::write(&config, "[plex]\nserver = 3\n").unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_shmc"))
        .arg("--config")
        .arg(&config)
        .args(["config", "--list"])
        .env("HOME", home.path())
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("shmc: "), "{stderr}");
}

#[test]
fn version_flags_print_the_version() {
    for flag in ["--version", "-V", "-v"] {
        let out = Command::new(env!("CARGO_BIN_EXE_shmc")).arg(flag).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{flag}: {:?}", out.status);
        assert!(
            stdout.starts_with(concat!("shmc ", env!("CARGO_PKG_VERSION"))),
            "{flag}: {stdout}"
        );
    }
}

#[test]
fn update_refuses_a_build_the_release_workflow_did_not_make() {
    let out = Command::new(env!("CARGO_BIN_EXE_shmc")).arg("update").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("release workflow"), "{stderr}");
}

fn shmc(home: &Path, config: &str) -> Command {
    let path = home.join("config.toml");
    std::fs::write(&path, config).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shmc"));
    cmd.arg("--config").arg(path);
    cmd.env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("TERM", "xterm-256color");
    // A terminal another test is just opening would stay open for as long as this program runs.
    // SAFETY: fcntl is allowed between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            for fd in 3..256 {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            Ok(())
        });
    }
    cmd
}

const NOTHING_TO_START: &str = "[plex]\nserver = \"http://127.0.0.1:1\"\ntoken = \"faketoken\"\n\
     [cava]\nenabled = false\n[mpv]\npath = \"false\"\n";

fn terminal() -> (std::fs::File, OwnedFd) {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: both pointers are valid for the call, and the null ones are allowed.
    let made = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(made, 0);
    // SAFETY: openpty returned two open descriptors that nothing else owns.
    unsafe { (std::fs::File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn is_raw(tty: &OwnedFd) -> bool {
    // SAFETY: `mode` is only read after tcgetattr filled it.
    unsafe {
        let mut mode = std::mem::zeroed::<libc::termios>();
        assert_eq!(libc::tcgetattr(tty.as_raw_fd(), &mut mode), 0);
        mode.c_lflag & libc::ICANON == 0
    }
}

#[test]
fn check_into_a_closed_pipe_exits_quietly() {
    let home = tempfile::tempdir().unwrap();
    let mut child = shmc(home.path(), NOTHING_TO_START)
        .args(["config", "--check"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    assert_eq!(out.status.code(), Some(1), "the server cannot be reached");
}

#[test]
fn check_into_a_file_has_no_terminal_codes() {
    let home = tempfile::tempdir().unwrap();
    let (_typed, tty) = terminal();
    let out = shmc(home.path(), NOTHING_TO_START)
        .args(["config", "--check"])
        .stdin(tty)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&out.stdout);
    assert!(report.contains("plex server") && !report.contains('\u{1b}'), "{report:?}");
}

#[test]
fn check_names_the_protocol_of_a_terminal_that_reports_no_cell_size() {
    use std::io::{Read, Write};
    let home = tempfile::tempdir().unwrap();
    let (mut typed, tty) = terminal();
    let size = libc::winsize { ws_row: 30, ws_col: 100, ws_xpixel: 1000, ws_ypixel: 600 };
    // SAFETY: the descriptor is open and `size` outlives the call.
    assert_eq!(unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCSWINSZ, &size) }, 0);
    let mut check = shmc(home.path(), NOTHING_TO_START);
    // The window size is read from /dev/tty, which has to be this terminal.
    // SAFETY: both calls are allowed between fork and exec.
    unsafe {
        check.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = check
        .args(["config", "--check"])
        .env("TERM_PROGRAM", "iTerm.app")
        .env_remove("WEZTERM_EXECUTABLE")
        .env_remove("KONSOLE_VERSION")
        .stdin(tty.try_clone().unwrap())
        .stdout(tty)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let mut report = String::new();
    let mut buf = [0; 4096];
    let mut answered = false;
    while !report.contains("image protocol:") || !report.ends_with('\n') {
        let n = typed.read(&mut buf).unwrap_or(0);
        assert!(n > 0, "no image protocol: {report:?}");
        report.push_str(&String::from_utf8_lossy(&buf[..n]));
        if !answered && report.contains("\u{1b}[5n") {
            typed.write_all(b"\x1b[0n").unwrap();
            answered = true;
        }
    }
    drop(typed);
    child.wait().unwrap();
    assert!(report.contains("image protocol: Iterm2"), "{report:?}");
}

#[test]
fn check_fails_an_mpv_that_exits_with_an_error() {
    let home = tempfile::tempdir().unwrap();
    let out = shmc(home.path(), NOTHING_TO_START).args(["config", "--check"]).output().unwrap();
    let report = String::from_utf8_lossy(&out.stdout);
    let line = report.lines().find(|l| l.contains("mpv") && l.contains("at false"));
    assert!(line.is_some_and(|l| l.contains('✘')), "{report}");
}

#[test]
fn check_warns_when_other_users_can_read_the_config() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    for (mode, warned) in [(0o644, true), (0o600, false)] {
        let config = home.path().join("config.toml");
        std::fs::write(&config, NOTHING_TO_START).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(mode)).unwrap();
        let out = shmc(home.path(), NOTHING_TO_START)
            .args(["--config", config.to_str().unwrap(), "config", "--check"])
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&out.stdout);
        assert!(report.contains("plex server"), "{report}");
        assert_eq!(report.contains("could read the Plex token"), warned, "{mode:o}: {report}");
    }
}

#[test]
fn cache_works_without_a_directory_for_the_logs() {
    let home = tempfile::tempdir().unwrap();
    for parent in ["Library/Logs", "Library/Caches", "state", "cache"] {
        std::fs::create_dir_all(home.path().join(parent)).unwrap();
        std::fs::write(home.path().join(parent).join("shmc"), "").unwrap();
    }
    let out = shmc(home.path(), "").arg("cache").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("album art"), "{out:?}");
    assert!(stdout.contains(&*home.path().to_string_lossy()), "no path: {stdout}");
}

#[test]
fn a_signal_at_the_token_prompt_restores_the_terminal() {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let (mut typed, tty) = terminal();
    let mut child = shmc(home.path(), "")
        .arg("setup")
        .stdin(tty.try_clone().unwrap())
        .stdout(tty.try_clone().unwrap())
        .stderr(tty.try_clone().unwrap())
        .spawn()
        .unwrap();
    typed.write_all(b"2\nhttp://127.0.0.1:1\n").unwrap();

    let started = Instant::now();
    while !is_raw(&tty) {
        assert!(started.elapsed() < Duration::from_secs(10), "no token prompt");
        std::thread::sleep(Duration::from_millis(20));
    }
    // SAFETY: the child is still ours to signal: it has not been waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    assert_eq!(child.wait().unwrap().code(), Some(128 + libc::SIGTERM));
    assert!(!is_raw(&tty), "the shell would come back without echo");
}

#[test]
fn output_into_a_closed_pipe_is_not_an_error() {
    let home = tempfile::tempdir().unwrap();
    for arg in ["--help", "--version", "cache"] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = shmc(home.path(), "").arg(arg).stdout(writer).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{arg}: {out:?}");
    }
}

#[test]
fn a_file_name_that_is_not_text_is_accepted() {
    use std::os::unix::ffi::OsStrExt;
    let home = tempfile::tempdir().unwrap();
    for args in [&[&b"--config"[..], b"\xff.toml"][..], &[b"--config=\xff.toml"]] {
        let out = shmc(home.path(), "")
            .args(args.iter().map(|a| std::ffi::OsStr::from_bytes(a)))
            .args(["config", "--list"])
            .output()
            .unwrap();
        assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
    }
}

#[test]
fn a_config_that_cannot_be_reached_is_not_a_missing_one() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: always succeeds.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let locked = home.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut cmd = shmc(home.path(), "");
    cmd.arg("--config").arg(locked.join("config.toml")).args(["config", "--list"]);
    let out = cmd.output().unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}
