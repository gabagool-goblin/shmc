use super::{shown_values, Screen, Tab};
use crate::config::Conflicts;
use crate::config::{Config, SettingRow};
use crate::inventory::{self, Kind};
use crate::ui::theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl Screen {
    pub(super) fn changes_on(tab: Tab, changed: &[String]) -> usize {
        changed
            .iter()
            .filter(|key| {
                let theme = inventory::find(key)
                    .map(|s| inventory::is_theme_group(s.group))
                    .unwrap_or_else(|| key.starts_with("theme."));
                match tab {
                    Tab::Theme => theme,
                    Tab::Config => !theme,
                    Tab::Diagnostics => false,
                }
            })
            .count()
    }

    pub(super) fn open_review(&mut self) {
        let mut keys = self.cfg.changed_keys(&self.saved);
        if keys.is_empty() {
            self.status = "nothing to save".into();
            self.status_error = false;
            return;
        }
        let place =
            |key: &String| inventory::ALL.iter().position(|s| s.key == key).unwrap_or(usize::MAX);
        keys.sort_by_key(place);
        let current = self.values();
        let before = shown_values(&self.saved);
        let set_in = |cfg: &Config| cfg.flat_values().unwrap_or_default();
        let (flat_now, flat_before) = (set_in(&self.cfg), set_in(&self.saved));
        let shown = |rows: &std::collections::BTreeMap<String, SettingRow>,
                     flat: &std::collections::BTreeMap<String, toml::Value>,
                     key: &str| {
            if !flat.contains_key(key) {
                return if key.starts_with("theme.") { "(theme)" } else { "(unset)" }.to_string();
            }
            rows.get(key).map_or_else(|| "(unset)".to_string(), |r| r.current.clone())
        };
        let rows = keys
            .iter()
            .map(|key| {
                let secret = key == "plex.token"
                    || inventory::find(key).is_some_and(|s| s.kind == Kind::Secret);
                let (old, new) = if secret {
                    (String::new(), String::new())
                } else {
                    (shown(&before, &flat_before, key), shown(&current, &flat_now, key))
                };
                (key.clone(), old, new, secret)
            })
            .collect();
        self.review = Some(Review { rows, scroll: 0, visible: 0 });
    }

    pub(super) fn handle_review(&mut self, key: KeyEvent) {
        let Some(review) = &mut self.review else {
            return;
        };
        let page = review.visible.max(1);
        match key.code {
            KeyCode::Char('s') | KeyCode::Enter => {
                self.review = None;
                self.save();
            }
            KeyCode::Esc => self.review = None,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.review = None;
            }
            KeyCode::Down | KeyCode::Char('j') => review.scroll = review.scroll.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => review.scroll = review.scroll.saturating_sub(1),
            KeyCode::PageDown => review.scroll = review.scroll.saturating_add(page),
            KeyCode::PageUp => review.scroll = review.scroll.saturating_sub(page),
            _ => {}
        }
    }

    pub(super) fn dirty(&self) -> bool {
        // Not `setting_rows()`: its redacted token would hide a new one.
        toml::to_string(&self.cfg).ok() != toml::to_string(&self.saved).ok()
    }

    /// True when written.
    pub(super) fn save(&mut self) -> bool {
        let outside = match self.outside_changes() {
            Ok(outside) => outside,
            Err(e) => return self.save_failed(&e),
        };
        let conflicts = self.conflicts(&outside);
        if !conflicts.is_empty() {
            self.ask_conflict(conflicts);
            return false;
        }
        self.write(outside.len(), Conflicts::None)
    }

    /// None for a file that is not there, which a save creates.
    fn outside_changes(&self) -> anyhow::Result<Vec<String>> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        Config::outside_changes(&self.path, &self.saved)
    }

    fn save_failed(&mut self, e: &anyhow::Error) -> bool {
        self.status = format!("save failed: {e:#}");
        self.status_error = true;
        false
    }

    fn ask_conflict(&mut self, conflicts: Vec<String>) {
        self.quit_ask = None;
        self.status = format!(
            "the file has other values for {}; o keeps yours, t takes the file's, Esc cancels",
            name_keys(&conflicts)
        );
        self.status_error = true;
        self.conflict_ask = Some(conflicts);
    }

    /// Settings changed here and in the file. A token and a library only fit their
    /// server, and overrides their theme, so those conflict together.
    fn conflicts(&self, outside: &[String]) -> Vec<String> {
        let mine = self.cfg.changed_keys(&self.saved);
        let Some(file) = self.file() else {
            return Vec::new();
        };
        let of_server = |k: &str| matches!(k, "plex.server" | "plex.token" | "plex.music_section");
        let of_theme = |k: &str| k.starts_with("theme.");
        let both =
            |of: fn(&str) -> bool| mine.iter().any(|k| of(k)) && outside.iter().any(|k| of(k));
        let server =
            both(of_server) && !crate::setup::same_server(&self.cfg.plex.server, &file.plex.server);
        let theme = both(of_theme) && self.cfg.theme.name != file.theme.name;
        let clash = |k: &String| {
            (server && of_server(k))
                || (theme && of_theme(k))
                || (mine.contains(k) && outside.contains(k))
        };
        self.cfg.changed_keys(&file).into_iter().filter(clash).collect()
    }

    /// `kept` is how many changes made elsewhere the file still has.
    fn write(&mut self, kept: usize, conflicts: Conflicts) -> bool {
        let before = self.file().unwrap_or_else(|| self.saved.clone());
        let mut backup = None;
        let written = self.cfg.changed_text(&self.path, &self.saved, conflicts).and_then(|text| {
            if self.path.exists() {
                backup = Some(crate::setup::backup_config(&self.path));
            }
            crate::config::write_text(&self.path, &text)
        });
        if let Err(e) = written {
            return self.save_failed(&e);
        }
        self.reload_from_file();
        let later = before.next_start_changes(&self.cfg);
        self.status_error = false;
        let mut status = match backup {
            Some(Ok(_)) => {
                format!("saved {} (previous kept as config.toml.bak)", self.path.display())
            }
            Some(Err(e)) => {
                self.status_error = true;
                format!("saved without a backup: {e:#}")
            }
            None => format!("saved {}", self.path.display()),
        };
        if kept > 0 {
            status.push_str(&format!(
                "; kept {kept} change{} made elsewhere",
                if kept == 1 { "" } else { "s" }
            ));
        }
        if !later.is_empty() {
            status.push_str(&format!(
                "; a running player applies {} on the next start",
                name_keys(&later)
            ));
        }
        if let Some(warning) = crate::config::shared_config_warning(&self.path) {
            self.status_error = true;
            status = format!("{warning}; {status}");
        }
        self.status = status;
        true
    }

    fn file(&self) -> Option<Config> {
        std::fs::read_to_string(&self.path).ok().and_then(|text| Config::parse(&text).ok())
    }

    fn reload_from_file(&mut self) {
        let look = self.look();
        if let Some(mut cfg) = self.file() {
            cfg.theme.dir = self.cfg.theme.dir.clone();
            self.cfg = cfg;
        }
        self.saved = self.cfg.clone();
        if self.look() != look {
            self.apply_theme();
        }
    }

    /// What `apply_theme` draws from.
    fn look(&self) -> (Option<String>, bool) {
        (toml::to_string(&self.cfg.theme).ok(), self.cfg.ui.ascii_icons())
    }

    pub(super) fn handle_conflict_ask(&mut self, key: KeyEvent) {
        let Some(conflicts) = self.conflict_ask.clone() else {
            return;
        };
        match key.code {
            KeyCode::Char(answer @ ('o' | 't')) => {
                self.conflict_ask = None;
                let outside = match self.outside_changes() {
                    Ok(outside) => outside,
                    Err(e) => {
                        self.save_failed(&e);
                        return;
                    }
                };
                let now = self.conflicts(&outside);
                if answer == 'o' && !self.path.exists() {
                    self.write(0, Conflicts::None);
                } else if !self.path.exists() {
                    self.status = "config.toml is gone, so nothing was taken from it".into();
                    self.status_error = true;
                } else if now.is_empty() {
                    self.status = "config.toml changed again, so nothing was saved".into();
                    self.status_error = true;
                } else if now != conflicts {
                    self.ask_conflict(now);
                } else if answer == 'o' {
                    let kept = outside.iter().filter(|k| !now.contains(k)).count();
                    self.write(kept, Conflicts::Mine(&now));
                } else {
                    self.write(outside.len(), Conflicts::File(&now));
                }
            }
            KeyCode::Esc => {
                self.conflict_ask = None;
                self.status.clear();
                self.status_error = false;
            }
            _ => {}
        }
    }

    fn restorable_keys(&self) -> Vec<&'static str> {
        let values = self.values();
        self.visible().into_iter().filter(|s| self.is_changed(s, &values)).map(|s| s.key).collect()
    }

    pub(super) fn reset_selected(&mut self) {
        if self.tab == Tab::Diagnostics {
            self.status = "nothing to restore on this tab".into();
            return;
        }
        let Some(setting) = self.selected() else {
            return;
        };
        let key = setting.key;
        if crate::config::NO_DEFAULT.contains(&key) {
            self.status = format!("{key} has no default to restore");
            return;
        }
        let look = self.look();
        if self.cfg.restore_one(key).is_none() {
            self.status = format!("{key} already matches the default");
            return;
        }
        let cleared = if key == "theme.name" { self.clear_overrides() } else { String::new() };
        if self.look() != look {
            self.apply_theme();
        }
        // Overrides any palette problem `apply_theme` put in the status.
        self.status = if self.tab == Tab::Theme && key != "theme.name" {
            format!("removed the {key} override; press s to save")
        } else {
            format!("restored {key}{cleared}; press s to save")
        };
    }

    pub(super) fn ask_to_restore(&mut self) {
        if self.tab == Tab::Diagnostics {
            self.status = "nothing to restore on this tab".into();
            return;
        }
        let n = self.restorable_keys().len();
        if n == 0 {
            self.status = "every setting on this tab already matches the default".into();
            return;
        }
        self.restore_ask = Some(n);
    }

    pub(super) fn handle_restore_ask(&mut self, key: KeyEvent) {
        self.restore_ask = None;
        self.status.clear();
        self.status_error = false;
        if key.code != KeyCode::Char('y') {
            return;
        }
        let look = self.look();
        let mut done = 0;
        for k in self.restorable_keys() {
            if self.cfg.restore_one(k).is_some() {
                done += 1;
            }
        }
        if self.tab == Tab::Theme {
            // The loop skipped overrides equal to the theme's; they must not stay pinned.
            self.cfg.theme.clear_overrides();
        }
        if self.look() != look {
            self.apply_theme();
        }
        if self.status.is_empty() {
            self.status = format!(
                "restored {done} setting{}; press s to save",
                if done == 1 { "" } else { "s" }
            );
        }
    }
}

pub(super) struct Review {
    /// Key, old, new, and whether it is a secret (whose values are not kept).
    pub(super) rows: Vec<(String, String, String, bool)>,
    pub(super) scroll: usize,
    /// Rows the panel showed at the last draw.
    pub(super) visible: usize,
}

/// `key  old → new`, each value cut to its share of the width.
pub(super) fn review_line(key: &str, old: &str, new: &str, secret: bool, width: usize) -> String {
    let key = theme::ellipsize(key, (width / 2).max(1) as u16);
    if secret {
        return format!(" {key}  (changed)");
    }
    let room = width.saturating_sub(theme::str_width(&key) + 6).max(2);
    let half = room / 2;
    format!(
        " {key}  {} → {}",
        theme::ellipsize(old, half as u16),
        theme::ellipsize(new, (room - half) as u16)
    )
}

fn name_keys<S: AsRef<str>>(keys: &[S]) -> String {
    let shown = keys.iter().take(3).map(S::as_ref).collect::<Vec<_>>().join(", ");
    match keys.len().saturating_sub(3) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
