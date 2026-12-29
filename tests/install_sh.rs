//! `scripts/install.sh` with stand-ins for `curl`, `git`, `cargo` and `uname`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CARGO: &str = r#"#!/bin/sh
dir="${CARGO_TARGET_DIR:-target}"
while [ $# -gt 0 ]; do
    [ "$1" = --target-dir ] && dir="$2"
    shift
done
mkdir -p "$dir/release"
echo "built in $(basename "$PWD")" > "$dir/release/shmc"
"#;

const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$STUB_LOG"
for last in "$@"; do :; done
mkdir -p "$last"
"#;

/// `STUB_HTTP` is the status it reports; `STUB_EXIT` is its exit code.
const CURL: &str = r#"#!/bin/sh
case "$*" in *http_code*) printf '%s' "$STUB_HTTP" ;; esac
exit "$STUB_EXIT"
"#;

struct Install {
    root: tempfile::TempDir,
    cwd: PathBuf,
    env: Vec<(&'static str, String)>,
}

impl Install {
    fn new(platform: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("stubs");
        std::fs::create_dir(&bin).unwrap();
        let (os, arch) = platform.split_once('/').unwrap();
        let uname = format!("#!/bin/sh\n[ \"$1\" = -s ] && echo {os} || echo {arch}\n");
        for (name, script) in
            [("cargo", CARGO), ("git", GIT), ("curl", CURL), ("uname", uname.as_str())]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = bin.join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let cwd = root.path().join("work");
        std::fs::create_dir(&cwd).unwrap();
        Self { root, cwd, env: vec![("STUB_HTTP", "404".into()), ("STUB_EXIT", "22".into())] }
    }

    fn in_checkout(mut self) -> Self {
        self.cwd = self.root.path().join("checkout");
        std::fs::create_dir(&self.cwd).unwrap();
        std::fs::write(self.cwd.join("Cargo.toml"), "[package]\nname = \"shmc\"\n").unwrap();
        self
    }

    fn env(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.env.push((key, value.into()));
        self
    }

    fn run(&self, args: &[&str]) -> Output {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/install.sh");
        let stubs = self.root.path().join("stubs");
        Command::new("sh")
            .arg(script)
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
            .env("HOME", self.root.path())
            .env("TMPDIR", self.root.path())
            .env("STUB_LOG", self.root.path().join("log"))
            .envs(self.env.iter().map(|(k, v)| (*k, v.as_str())))
            .output()
            .unwrap()
    }

    fn cloned(&self) -> String {
        std::fs::read_to_string(self.root.path().join("log")).unwrap_or_default()
    }
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

#[test]
fn relative_directory_is_where_the_script_was_started() {
    let install = Install::new("Other/cpu");
    let out = install.run(&["./bin", "--source", "--version", "0.4.0"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(install.cwd.join("bin/shmc").is_file(), "{}", text(&out));
}

#[test]
fn version_in_a_checkout_is_not_the_checked_out_source() {
    let install = Install::new("Other/cpu").in_checkout();
    let dest = install.root.path().join("bin");
    let dest = dest.to_str().unwrap();
    assert!(install.run(&[dest, "--version", "0.4.0"]).status.success());
    assert!(install.cloned().contains("--branch 0.4.0"), "{}", install.cloned());

    let plain = Install::new("Other/cpu").in_checkout();
    assert!(plain.run(&[dest]).status.success());
    assert_eq!(plain.cloned(), "", "without --version the checkout is built");
}

#[test]
fn another_cargo_target_directory_does_not_install_an_old_binary() {
    let install = Install::new("Other/cpu").in_checkout();
    let elsewhere = install.root.path().join("elsewhere");
    let install = install.env("CARGO_TARGET_DIR", elsewhere.to_str().unwrap());
    std::fs::create_dir_all(install.cwd.join("target/release")).unwrap();
    std::fs::write(install.cwd.join("target/release/shmc"), "old").unwrap();
    let dest = install.root.path().join("bin");
    let out = install.run(&[dest.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(std::fs::read_to_string(dest.join("shmc")).unwrap(), "built in checkout\n");
}

#[test]
fn only_a_missing_prebuilt_binary_starts_a_source_build() {
    for (http, exit, builds) in [("404", "22", true), ("000", "6", false), ("200", "56", false)] {
        let install = Install::new("Linux/x86_64").env("STUB_HTTP", http).env("STUB_EXIT", exit);
        let out = install.run(&["./bin", "--version", "0.4.0"]);
        assert_eq!(out.status.success(), builds, "{http}: {}", text(&out));
        assert_eq!(!install.cloned().is_empty(), builds, "{http}: {}", text(&out));
    }
}

#[test]
fn no_answer_about_the_latest_release_stops_the_install() {
    let install = Install::new("Linux/x86_64").env("STUB_HTTP", "000").env("STUB_EXIT", "6");
    let out = install.run(&["./bin"]);
    assert!(!out.status.success() && install.cloned().is_empty(), "{}", text(&out));
}
