//! Setup: sign in through plex.tv or ask for the server URL and token, check them, save.

use anyhow::{bail, Context, Result};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::plex::account::{self, PlexTv};
use crate::plex::PlexClient;
use crate::redact::shown_server;

mod keys;
mod prompt;
mod questions;

pub(crate) use keys::{backup_config, get_by_key, set_by_key};
use prompt::{ask_server, confirm, prompt, prompt_secret};

pub fn can_prompt() -> bool {
    io::stdin().is_terminal()
}

pub fn hint(path: &Path) -> String {
    format!(
        "config not found at {}\n\nRun 'shmc config' in a terminal to set it up, or create the file:\n  \
         [plex]\n  server = \"http://<plex-host>:32400\"\n  token  = \"<your X-Plex-Token>\"\n\n\
         Find your token: https://app.plex.tv/desktop#!/settings/account",
        path.display()
    )
}

pub async fn interactive(path: &PathBuf, existing: Option<Config>) -> Result<Config> {
    println!();
    println!("shmc setup");
    println!();
    println!("Config file: {}", path.display());
    println!();
    println!("  1) Sign in with plex.tv");
    println!("  2) Enter a server URL and token");
    let signing_in = loop {
        match prompt("Choose", Some("1"))?.as_str() {
            "1" => break true,
            "2" => break false,
            _ => println!("  1 or 2"),
        }
    };
    let (server, token, answered) = if signing_in {
        let (server, token) = sign_in(path).await?;
        (server, token, true)
    } else {
        typed(existing.as_ref()).await?
    };

    // Against what the file held, so only the answers that changed are written.
    let baseline = existing.clone().unwrap_or_default();
    let mut cfg = existing.unwrap_or_default();
    if answered {
        match questions::music_libraries(&server, &token).await {
            Some(libraries) if libraries.is_empty() => {
                println!("  ! this server has no music library");
            }
            Some(libraries) => questions::ask_library(
                &mut cfg,
                &libraries,
                &mut io::stdin().lock(),
                &mut io::stdout(),
            )?,
            None => println!("  ! could not list the music libraries; choose one in 'shmc config'"),
        }
    }
    questions::ask_opt_ins(&mut cfg, &mut io::stdin().lock(), &mut io::stdout())?;
    cfg.plex.server = server;
    cfg.plex.token = token;
    cfg.save_changes(path, &baseline)?;
    println!();
    println!("saved {}", path.display());
    if let Some(warning) = crate::config::shared_config_warning(path) {
        println!("  ! {warning}");
    }
    println!("Run 'shmc config' for themes, icons, leveling and the rest.");

    Config::load(path)
}

async fn typed(existing: Option<&Config>) -> Result<(String, String, bool)> {
    let d_server = existing.map(|c| c.plex.server.as_str()).filter(|s| !s.is_empty());
    let d_token = existing.map(|c| c.plex.token.as_str()).filter(|s| !s.is_empty());
    println!();
    println!("Find your Plex token at https://app.plex.tv/desktop#!/settings/account");
    println!("(View XML, then copy the X-Plex-Token=... value from the URL).");
    println!();

    let server = ask_server(&mut io::stdin().lock(), &mut io::stdout(), d_server)?;
    if let Some(warning) = crate::config::plain_http_warning(&server) {
        println!("  ! {warning}");
        println!();
    }
    let token = prompt_secret("Plex token", d_token)?;

    print!("checking {} ... ", shown_server(&server));
    io::stdout().flush().ok();
    let client = PlexClient::new(&server, &token);
    let answered = match client.identity().await {
        Ok((machine, version)) => {
            println!("ok");
            println!("  Plex Media Server {version} ({})", crate::doctor::short_id(&machine));
            true
        }
        Err(e) => {
            println!("failed");
            println!("  {e:#}");
            if !confirm("Save this config anyway?", false)? {
                bail!("setup cancelled; nothing was written");
            }
            false
        }
    };
    Ok((server, token, answered))
}

fn client_id_beside(path: &Path) -> Result<String> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    crate::config::ensure_config_dir(dir).with_context(|| format!("creating {}", dir.display()))?;
    crate::plex::client_id::load_or_create(dir).context("storing the client id")
}

async fn sign_in(path: &Path) -> Result<(String, String)> {
    let tv = PlexTv::new(&client_id_beside(path)?);
    let pin = tv.create_pin().await?;
    println!();
    println!("Go to https://plex.tv/link and enter the code  {}", pin.code);
    println!(
        "Waiting for plex.tv... (the code lasts {} minutes; Ctrl-C cancels)",
        pin.expires_in.as_secs() / 60
    );
    let account_token = tv.wait_for_token(&pin, account::POLL_EVERY).await?;
    println!("signed in");

    let mut servers = tv.servers(&account_token).await?;
    if servers.is_empty() {
        bail!("this Plex account has no servers; the config was not changed");
    }
    let ask = servers.len() > 1;
    loop {
        let pick = if ask { choose_server(&servers)? } else { 0 };
        if let Some(found) = connect(servers.remove(pick)).await {
            return Ok(found);
        }
        if servers.is_empty() {
            bail!("no server answered from here; the config was not changed");
        }
    }
}

fn choose_server(servers: &[account::Server]) -> Result<usize> {
    println!();
    for (i, s) in servers.iter().enumerate() {
        let shared = if s.owned { "" } else { " (shared)" };
        println!("  {}) {}{shared}", i + 1, s.name);
    }
    let n = servers.len();
    loop {
        match prompt("Server", Some("1"))?.parse::<usize>() {
            Ok(i) if (1..=n).contains(&i) => return Ok(i - 1),
            _ => println!("  a number from 1 to {n}"),
        }
    }
}

async fn connect(server: account::Server) -> Option<(String, String)> {
    println!();
    print!("checking {} ... ", server.name);
    io::stdout().flush().ok();
    let addresses = server.addresses();
    let Some((i, version)) = account::first_answering(
        &addresses,
        &server.token,
        &server.machine_id,
        account::ANSWER_WITHIN,
    )
    .await
    else {
        println!("failed");
        println!("  none of its {} addresses answered from here", addresses.len());
        return None;
    };
    let address = &addresses[i];
    let kind = match (address.relay, address.local, address.https) {
        (true, _, _) => "relay",
        (_, true, true) => "local, https",
        (_, true, false) => "local, http",
        (_, false, _) => "remote, https",
    };
    println!("ok");
    println!("  {} ({kind})", crate::redact::escape_field(&address.uri));
    println!("  Plex Media Server {version} ({})", crate::doctor::short_id(&server.machine_id));
    if address.relay {
        println!("  ! a relay is slow; shmc uses it because no direct address answered");
    }
    if let Some(warning) = crate::config::plain_http_warning(&address.uri) {
        println!("  ! {warning}");
    }
    Some((address.uri.clone(), server.token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_sign_in_creates_the_config_dir() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("shmc");
        let id = client_id_beside(&dir.join("config.toml")).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("client-id")).unwrap(), id);
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
