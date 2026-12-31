//! The player in a terminal of its own, with real mpv and a stand-in Plex.

use super::{shmc, terminal};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn wav() -> Vec<u8> {
    let data = vec![128u8; 80_000];
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    for half in [1u16, 1] {
        out.extend(half.to_le_bytes());
    }
    out.extend(8000u32.to_le_bytes());
    out.extend(8000u32.to_le_bytes());
    for half in [1u16, 8] {
        out.extend(half.to_le_bytes());
    }
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

fn plex() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let xml = "<MediaContainer size=\"1\" totalSize=\"1\"><Track ratingKey=\"1\" type=\"track\" \
               key=\"/library/metadata/1\" title=\"One\" parentTitle=\"Album\" \
               grandparentTitle=\"Artist\" duration=\"10000\"><Media id=\"1\" container=\"wav\">\
               <Part id=\"1\" key=\"/library/parts/1/file.wav\"/></Media></Track></MediaContainer>";
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let audio = head.starts_with(b"GET /library/parts");
                let (kind, body) = if audio {
                    ("audio/wav", wav())
                } else {
                    ("text/xml", xml.as_bytes().to_vec())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            });
        }
    });
    base
}

fn queue_file(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/shmc/queue.json")
    } else {
        home.join("state/shmc/queue.json")
    }
}

fn set_size(tty: &OwnedFd, rows: u16, cols: u16) {
    let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the descriptor is open and `size` outlives the call.
    assert_eq!(unsafe { libc::ioctl(tty.as_raw_fd(), libc::TIOCSWINSZ, &size) }, 0);
}

struct Player {
    child: Child,
    keys: Option<std::fs::File>,
    screen: Option<std::fs::File>,
    seen: Vec<u8>,
}

impl Player {
    fn start(home: &Path, config: &str) -> Self {
        let server = plex();
        let queue = queue_file(home);
        std::fs::create_dir_all(queue.parent().unwrap()).unwrap();
        let saved = format!(
            r#"{{"server":"{server}","tracks":["1"],"current":null,"position":0.0,
               "unshuffled":null,"random":false,"loop_playlist":false,"loop_file":false,
               "consume":false}}"#
        );
        std::fs::write(&queue, saved).unwrap();
        let config = format!(
            "[plex]\nserver = \"{server}\"\ntoken = \"faketoken\"\nmusic_section = \"1\"\n\
             report_playback = false\n[ui]\nrestore_queue = true\n[album_art]\nbackend = \"none\"\n\
             [mpv]\nextra_args = [\"--ao=null\"]\n{config}"
        );
        let (keys, input) = terminal();
        let (screen, output) = terminal();
        set_size(&input, 30, 100);
        set_size(&output, 30, 100);
        let child =
            shmc(home, &config).stdin(input).stdout(output).stderr(Stdio::piped()).spawn().unwrap();
        // SAFETY: the descriptor is open; reads then return at once when nothing was drawn.
        unsafe { libc::fcntl(screen.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        let mut player = Self { child, keys: Some(keys), screen: Some(screen), seen: Vec::new() };
        // Without an answer to the status query, its reader swallows the first keys.
        player.wait_for("\u{1b}[5n");
        player.press("\u{1b}[0n");
        player.wait_for("queue restored");
        player
    }

    fn read_screen(&mut self) {
        let mut buf = [0; 65536];
        while let Some(Ok(n @ 1..)) = self.screen.as_mut().map(|s| s.read(&mut buf)) {
            self.seen.extend(&buf[..n]);
        }
    }

    fn wait_for(&mut self, text: &str) {
        self.wait_until(text, |p| {
            p.read_screen();
            if let Some(status) = p.child.try_wait().unwrap() {
                panic!("ended before {text:?}: {status}, {:?}", p.end().1);
            }
            String::from_utf8_lossy(&p.seen).contains(text)
        });
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            if started.elapsed() > Duration::from_secs(20) {
                panic!("no {what}: {:?}", String::from_utf8_lossy(&self.seen));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, keys: &str) {
        self.keys.as_mut().unwrap().write_all(keys.as_bytes()).unwrap();
    }

    fn signal(&self, signal: i32) {
        // SAFETY: the child is still ours to signal: it has not been waited for.
        unsafe { libc::kill(self.child.id() as i32, signal) };
    }

    /// The exit code and stderr.
    fn end(&mut self) -> (Option<i32>, String) {
        let mut status = None;
        self.wait_until("exit", |p| {
            p.read_screen();
            status = p.child.try_wait().unwrap();
            status.is_some()
        });
        let mut err = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        (status.unwrap().code(), err)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

const NO_CAVA: &str = "[cava]\nenabled = false\n";

#[test]
fn a_closed_window_still_saves_the_queue() {
    let home = tempfile::tempdir().unwrap();
    let mut player = Player::start(home.path(), NO_CAVA);
    player.screen = None;
    player.press("C");
    let (code, _) = player.end();
    assert_eq!(code, Some(1));
    let saved = std::fs::read_to_string(queue_file(home.path())).unwrap();
    assert!(saved.contains("\"consume\":true"), "{saved}");
}

#[test]
fn a_signal_sets_the_exit_status_when_the_terminal_is_gone() {
    let home = tempfile::tempdir().unwrap();
    let mut player = Player::start(home.path(), NO_CAVA);
    player.screen = None;
    player.signal(libc::SIGHUP);
    assert_eq!(player.end(), (Some(128 + libc::SIGHUP), String::new()));
}

#[test]
fn a_signal_ends_a_player_that_cannot_draw() {
    let home = tempfile::tempdir().unwrap();
    let mut player = Player::start(home.path(), NO_CAVA);
    // Unread output fills the terminal, and the next draw waits for good.
    for _ in 0..40 {
        for tab in ["1", "2"] {
            player.press(tab);
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    player.signal(libc::SIGTERM);
    std::thread::sleep(Duration::from_millis(500));
    assert!(player.child.try_wait().unwrap().is_none(), "the draw was not stuck");
    let started = Instant::now();
    let mut ended = None;
    while ended.is_none() && started.elapsed() < Duration::from_secs(12) {
        ended = player.child.try_wait().unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ended.and_then(|s| s.code()), Some(128 + libc::SIGTERM));
}

#[test]
fn a_cava_that_is_still_starting_ends_with_the_player() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let pid_file = home.path().join("cava.pid");
    let cava = home.path().join("cava");
    std::fs::write(
        &cava,
        format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid_file.display()),
    )
    .unwrap();
    std::fs::set_permissions(&cava, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = format!("[cava]\nenabled = true\npath = \"{}\"\n", cava.display());
    let mut player = Player::start(home.path(), &config);
    player.press("\r");
    let mut pid = None;
    player.wait_until("cava", |p| {
        p.read_screen();
        pid = std::fs::read_to_string(&pid_file).ok().and_then(|s| s.trim().parse().ok());
        pid.is_some()
    });
    player.signal(libc::SIGTERM);
    assert_eq!(player.end().0, Some(128 + libc::SIGTERM));
    std::thread::sleep(Duration::from_millis(100));
    let left = alive(pid.unwrap());
    if left {
        let _ = Command::new("kill").arg(pid.unwrap().to_string()).status();
    }
    assert!(!left, "cava outlived the player");
}

#[test]
fn mpv_ends_with_a_killed_player() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let pid_file = home.path().join("mpv.pid");
    let mpv = home.path().join("mpv");
    std::fs::write(
        &mpv,
        format!("#!/bin/sh\necho $$ > '{}'\nexec mpv \"$@\"\n", pid_file.display()),
    )
    .unwrap();
    std::fs::set_permissions(&mpv, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut player =
        Player::start(home.path(), &format!("path = \"{}\"\n{NO_CAVA}", mpv.display()));
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(alive(pid));
    player.signal(libc::SIGKILL);
    player.child.wait().unwrap();
    let killed = Instant::now();
    while alive(pid) && killed.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = alive(pid);
    if left {
        // SAFETY: the test's own mpv, seen alive just above.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!left, "mpv outlived the player");
}

#[test]
fn the_player_refuses_an_output_that_is_not_a_terminal() {
    let home = tempfile::tempdir().unwrap();
    let out = home.path().join("out");
    let (_keys, input) = terminal();
    let config = "[plex]\nserver = \"http://127.0.0.1:1\"\ntoken = \"faketoken\"\n\
                  music_section = \"1\"\n[cava]\nenabled = false\n[mpv]\nextra_args = [\"--ao=null\"]\n";
    let mut child = shmc(home.path(), config)
        .stdin(input)
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(8) {
            // SAFETY: not waited for yet.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert_eq!(std::fs::read(&out).unwrap(), b"");
}
