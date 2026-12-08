//! Line prompts for setup.

use anyhow::{bail, Context, Result};
use std::io::{self, BufRead, Write};

pub(super) fn prompt(label: &str, default: Option<&str>) -> Result<String> {
    ask(&mut io::stdin().lock(), &mut io::stdout(), label, default)
}

pub(super) fn ask(
    input: &mut impl BufRead,
    out: &mut impl Write,
    label: &str,
    default: Option<&str>,
) -> Result<String> {
    loop {
        match default {
            Some(d) => write!(out, "{label} [{d}]: ")?,
            None => write!(out, "{label}: ")?,
        }
        out.flush().ok();
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            bail!("cancelled (no input)");
        }
        let value = line.trim();
        let value =
            if value.is_empty() { default.unwrap_or("").to_string() } else { value.to_string() };
        if !value.is_empty() {
            return Ok(value);
        }
        writeln!(out, "  a value is required")?;
    }
}

/// Read with echo off.
pub(super) fn prompt_secret(label: &str, default: Option<&str>) -> Result<String> {
    use crossterm::event::{self, Event, KeyCode, KeyModifiers};
    use crossterm::terminal;

    let hint = if default.is_some() { " [keep existing]" } else { "" };
    print!("{label}{hint}: ");
    io::stdout().flush().ok();

    terminal::enable_raw_mode().context("enabling raw mode")?;
    let mut buf = String::new();
    let outcome = (|| -> Result<()> {
        loop {
            if let Event::Key(k) = event::read()? {
                match k.code {
                    KeyCode::Enter => return Ok(()),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        bail!("cancelled");
                    }
                    KeyCode::Backspace => {
                        buf.pop();
                    }
                    KeyCode::Char(c) => buf.push(c),
                    _ => {}
                }
            }
        }
    })();
    terminal::disable_raw_mode().ok();
    println!();
    outcome?;

    let value = buf.trim();
    if value.is_empty() {
        if let Some(d) = default {
            return Ok(d.to_string());
        }
        bail!("no token entered");
    }
    Ok(value.to_string())
}

pub(super) fn confirm(label: &str, default_yes: bool) -> Result<bool> {
    ask_yes_no(&mut io::stdin().lock(), &mut io::stdout(), label, default_yes)
}

pub(super) fn ask_yes_no(
    input: &mut impl BufRead,
    out: &mut impl Write,
    label: &str,
    default_yes: bool,
) -> Result<bool> {
    let hint = if default_yes { "[Y/n]" } else { "[y/N]" };
    loop {
        write!(out, "{label} {hint} ")?;
        out.flush().ok();
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(default_yes);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" => return Ok(default_yes),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
    }
}
