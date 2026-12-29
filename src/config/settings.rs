//! The settings as a flat list, for `shmc config --list` and the config screen.

use super::{themes_dir_for, token_label, Config, ThemeConfig};
use crate::inventory::{Kind, Setting, ALL};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingRow {
    pub key: String,
    pub current: String,
    pub default: Option<String>,
    /// Colours are compared as colours, so `#7AA2F7` matches `#7aa2f7`.
    matches_default: bool,
}

impl SettingRow {
    pub fn is_default(&self) -> bool {
        self.matches_default
    }
}

/// A restore keeps them.
pub const NO_DEFAULT: &[&str] = &["plex.server", "plex.token", "plex.music_section"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingChange {
    pub key: String,
    pub from: String,
    pub to: String,
}

fn key_list_text(keys: &[String]) -> String {
    if keys.is_empty() {
        "[]".into()
    } else {
        format!("[{}]", keys.join(", "))
    }
}

/// What `kind` allows, when `value` is something else.
fn not_allowed(kind: Kind, value: &str, any_case: bool) -> Option<String> {
    let (min, max) = match kind {
        Kind::Enum { options } => {
            let same = |o: &&str| *o == value || (any_case && o.eq_ignore_ascii_case(value));
            return (!options.iter().any(same)).then(|| match options {
                [rest @ .., last] if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
                _ => options.concat(),
            });
        }
        Kind::Int { min, max } => (min.map(|n| n as f64), max.map(|n| n as f64)),
        Kind::Float { min, max } => (min, max),
        _ => return None,
    };
    let (min, max) = (min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX));
    let number: f64 = value.parse().ok()?;
    (!(min..=max).contains(&number)).then(|| {
        if max == f64::MAX {
            format!("{min} or more")
        } else {
            format!("{min}-{max}")
        }
    })
}

fn flatten_settings(table: &toml::Table, prefix: &str, out: &mut BTreeMap<String, String>) {
    for (key, value) in table {
        let key = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
        match value {
            toml::Value::Table(section) => flatten_settings(section, &key, out),
            value => {
                out.insert(key, setting_text(value));
            }
        }
    }
}

/// Bare, not TOML-quoted; an empty string needs a word or it reads as a missing column.
fn setting_text(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) if s.is_empty() => "(empty)".to_string(),
        toml::Value::String(s) => s.clone(),
        // 100 rather than TOML's 100.0; it parses back as the same float.
        toml::Value::Float(f) if f.is_finite() && f.fract() == 0.0 => format!("{f:.0}"),
        other => other.to_string(),
    }
}

/// Longer values push that row's default over rather than being truncated.
const SETTING_VALUE_COLUMN_MAX: usize = 44;

impl Config {
    pub fn next_start_changes(&self, new: &Config) -> Vec<&'static str> {
        let (old_values, new_values) = (self.flat_settings(), new.flat_settings());
        let differs = |key: &str| match key {
            "plex.token" => self.plex.token != new.plex.token,
            _ => old_values.get(key) != new_values.get(key),
        };
        crate::inventory::NEXT_START.into_iter().filter(|k| differs(k)).collect()
    }

    pub fn restored(&self) -> Config {
        let mut next =
            Config { plex: self.plex.clone(), keys: self.keys.clone(), ..Config::default() };
        next.theme.dir = self.theme.dir.clone();
        next
    }

    pub fn set_themes_dir(&mut self, path: &Path) {
        self.theme.dir = Some(themes_dir_for(path));
    }

    /// Sorted by dotted key.
    pub fn setting_rows(&self) -> Vec<SettingRow> {
        let shipped = shipped_settings();
        let (base, _) = crate::ui::theme::base_appearance(&self.theme);
        self.flat_settings()
            .into_iter()
            .map(|(key, current)| {
                let role = key.strip_prefix("theme.").filter(|role| {
                    ThemeConfig::ROLES.contains(role) || ThemeConfig::is_look_key(role)
                });
                let default = if NO_DEFAULT.contains(&key.as_str()) {
                    None
                } else if let Some(role) = role {
                    // Against the chosen theme: choosing a preset is not a change.
                    crate::ui::theme::role_text(&base.theme, role)
                        .or_else(|| crate::ui::theme::look_text(&base.look, role))
                } else {
                    shipped.get(&key).cloned()
                };
                let matches_default = default.as_deref().is_some_and(|d| {
                    if let Some(role) = role {
                        // An equal override would stay when the theme changes.
                        !self.theme.overridden(role)
                    } else {
                        d == current
                    }
                });
                SettingRow { key, current, default, matches_default }
            })
            .collect()
    }

    pub fn settings_list(&self) -> String {
        let mut rows = self.setting_rows();
        // Not in `setting_rows`: the config screen edits those.
        for row in rows.iter_mut().filter(|r| r.key == "plex.server") {
            row.current = crate::redact::shown_server(&row.current);
        }
        let (keymap, _) = crate::ui::keymap::Keymap::from_table(&self.keys);
        for (ctx, _, _) in crate::ui::keymap::SECTIONS {
            for binding in crate::ui::keymap::BINDINGS.iter().filter(|b| b.ctx == *ctx) {
                let Some(name) = binding.act.name() else { continue };
                let current = keymap.bound_keys(*ctx, &binding.act);
                let default: Vec<String> =
                    binding.keys.iter().map(|key| (*key).to_string()).collect();
                rows.push(SettingRow {
                    key: format!("keys.{}.{}", ctx.config_name(), name),
                    current: key_list_text(&current),
                    default: Some(key_list_text(&default)),
                    matches_default: current == default,
                });
            }
        }
        let key_w =
            rows.iter().map(|r| r.key.chars().count()).max().unwrap_or(0).max("setting".len());
        let value_w = rows
            .iter()
            .map(|r| r.current.chars().count())
            .max()
            .unwrap_or(0)
            .clamp("current".len(), SETTING_VALUE_COLUMN_MAX);

        let mut out = String::from(
            "shmc config settings\n\
             \x20 '= default' marks a value that still matches the default.\n\
             \x20 plex.server, plex.token and plex.music_section have no default and are kept by a restore.\n\n",
        );
        let header = format!("  {:<key_w$}  {:<value_w$}  {}", "setting", "current", "default");
        out.push_str(header.trim_end());
        out.push('\n');
        for row in rows {
            let marker = if row.is_default() { "  = default" } else { "" };
            let default = row.default.as_deref().unwrap_or("—");
            let line =
                format!("  {:<key_w$}  {:<value_w$}  {}{}", row.key, row.current, default, marker);
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }

    pub fn restore_defaults(&mut self) -> Vec<SettingChange> {
        let before: BTreeMap<String, String> =
            self.setting_rows().into_iter().map(|row| (row.key, row.current)).collect();
        *self = self.restored();
        self.setting_rows()
            .into_iter()
            .filter_map(|row| match before.get(&row.key) {
                Some(from) if *from != row.current => {
                    Some(SettingChange { key: row.key, from: from.clone(), to: row.current })
                }
                _ => None,
            })
            .collect()
    }

    /// `None` for an unknown key, no default, or already the default.
    pub fn restore_one(&mut self, key: &str) -> Option<SettingChange> {
        let row = self.setting_rows().into_iter().find(|r| r.key == key)?;
        let dropped = key.strip_prefix("theme.").and_then(|role| {
            if ThemeConfig::is_look_key(role) {
                Some(self.theme.clear_look(role).then_some(()))
            } else {
                self.theme.slot(role).map(|slot| slot.take().map(|_| ()))
            }
        });
        if let Some(dropped) = dropped {
            // Dropped, not set to the theme's value, so it does not stay pinned.
            dropped?;
            let to = self.setting_rows().into_iter().find(|r| r.key == key)?.current;
            return Some(SettingChange { key: row.key, from: row.current, to });
        }
        if row.default.is_none() || row.is_default() {
            return None;
        }
        let shipped = Config::default().flat_values().ok()?.remove(key)?;
        let mut next = self.clone();
        crate::setup::set_by_key(&mut next, key, shipped).ok()?;
        *self = next;
        let to = self.setting_rows().into_iter().find(|r| r.key == key)?.current;
        Some(SettingChange { key: row.key, from: row.current, to })
    }

    /// Values outside what `inventory` allows; `[cava]`, `[theme]` and leveling have
    /// checks of their own. Names the keys, never the values.
    pub fn value_problems(&self) -> Vec<String> {
        const CHECKED_ELSEWHERE: [&str; 4] =
            ["cava.", "theme.", "mpv.loudness_leveling", "mpv.leveling_preamp"];
        let (now, defaults) = (self.flat_settings(), Self::default().flat_settings());
        let mut out = Vec::new();
        for Setting { key, kind, .. } in ALL {
            if CHECKED_ELSEWHERE.iter().any(|k| key.starts_with(k)) {
                continue;
            }
            // The player ignores case in `[ui]` only.
            let any_case = key.starts_with("ui.");
            let Some(allowed) = now.get(*key).and_then(|v| not_allowed(*kind, v, any_case)) else {
                continue;
            };
            out.push(match (kind, defaults.get(*key)) {
                (Kind::Enum { .. }, Some(used)) => format!("{key} must be {allowed}; using {used}"),
                _ => format!("{key} must be {allowed}"),
            });
        }
        out
    }

    pub(crate) fn flat_settings(&self) -> BTreeMap<String, String> {
        let mut safe = self.clone();
        safe.plex.token = token_label(&safe.plex.token).to_string();
        let mut out = BTreeMap::new();
        if let Ok(table) = toml::Table::try_from(&safe) {
            flatten_settings(&table, "", &mut out);
        }
        out.retain(|key, _| !key.starts_with("keys."));
        // An unset colour is the theme's: show what is in force.
        let (effective, _) = crate::ui::theme::appearance_from_config(&self.theme);
        for role in ThemeConfig::ROLES {
            if let Some(text) = crate::ui::theme::role_text(&effective.theme, role) {
                out.entry(format!("theme.{role}")).or_insert(text);
            }
        }
        for key in ThemeConfig::SPACING
            .iter()
            .chain(&ThemeConfig::SPACING_TEXT)
            .chain(&ThemeConfig::SYMBOLS)
        {
            if let Some(text) = crate::ui::theme::look_text(&effective.look, key) {
                out.entry(format!("theme.{key}")).or_insert(text);
            }
        }
        out
    }
}

fn shipped_settings() -> &'static BTreeMap<String, String> {
    static SHIPPED: std::sync::OnceLock<BTreeMap<String, String>> = std::sync::OnceLock::new();
    SHIPPED.get_or_init(|| Config::default().flat_settings())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_start_changes_name_only_settings_read_at_startup() {
        let old = Config::default();
        let mut new = old.clone();
        new.plex.server = "http://elsewhere:32400".into();
        new.plex.token = "fake-new-token".into();
        new.ui.scrolloff += 1;
        assert_eq!(old.next_start_changes(&new), ["plex.server", "plex.token"]);
    }
    use crate::config::PlexConfig;

    #[test]
    fn settings_list_marks_defaults() {
        let mut cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "abcdef123456".into(),
                music_section: "3".into(),
                ..Default::default()
            },
            ..Config::default()
        };
        cfg.ui.art_pct = 55;
        let list = cfg.settings_list();

        let changed = list
            .lines()
            .find(|l| l.trim_start().starts_with("ui.art_pct"))
            .expect("ui.art_pct is listed");
        assert!(changed.contains("55"), "{changed}");
        assert!(changed.contains("40"), "{changed}");
        assert!(!changed.contains("= default"), "{changed}");

        let unchanged = list
            .lines()
            .find(|l| l.trim_start().starts_with("ui.scrolloff"))
            .expect("ui.scrolloff is listed");
        assert!(unchanged.contains("= default"), "{unchanged}");

        assert!(list.contains("album_art.cache_mb"));
    }

    #[test]
    fn settings_list_shows_bindings_and_defaults() {
        let cfg = Config::parse("[keys.queue]\nremove = [\"Delete\"]\nundo = []\n").unwrap();
        let list = cfg.settings_list();
        let line = |key: &str| {
            list.lines()
                .find(|l| l.trim_start().starts_with(key))
                .unwrap_or_else(|| panic!("{key} is listed\n{list}"))
                .to_string()
        };

        let remove = line("keys.queue.remove");
        assert!(remove.contains("[Delete]") && remove.contains("[d]"), "{remove}");
        assert!(!remove.contains("= default"), "{remove}");

        let undo = line("keys.queue.undo");
        assert!(undo.contains("[]") && undo.contains("[u]"), "{undo}");
        assert!(!undo.contains("= default"), "{undo}");

        let quit = line("keys.global.quit");
        assert!(quit.contains("= default"), "{quit}");

        assert!(cfg.setting_rows().iter().all(|row| !row.key.starts_with("keys.")));
    }

    #[test]
    fn required_settings_have_no_default() {
        let cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "fake-token".into(),
                music_section: "3".into(),
                ..Default::default()
            },
            ..Config::default()
        };
        let rows = cfg.setting_rows();
        for key in ["plex.server", "plex.token", "plex.music_section"] {
            let row = rows.iter().find(|r| r.key == key).expect("listed");
            assert_eq!(row.default, None, "{key}");
            assert!(!row.is_default(), "{key}");
        }
        let scrolloff = rows.iter().find(|r| r.key == "ui.scrolloff").expect("listed");
        assert!(scrolloff.is_default());
    }

    #[test]
    fn equal_override_is_still_a_change() {
        let row = |accent: Option<&str>| {
            let mut cfg = Config::default();
            cfg.theme.accent = accent.map(String::from);
            cfg.setting_rows().into_iter().find(|r| r.key == "theme.accent").expect("listed")
        };
        assert!(row(None).is_default());
        for same in ["#7aa2f7", "#7AA2F7", "7aa2f7"] {
            assert!(!row(Some(same)).is_default(), "{same}");
        }
    }

    #[test]
    fn whole_float_displays_without_decimal() {
        assert_eq!(setting_text(&toml::Value::Float(100.0)), "100");
        assert_eq!(setting_text(&toml::Value::Float(70.5)), "70.5");
    }

    #[test]
    fn list_prints_dash_without_default() {
        let cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "fake-token".into(),
                music_section: "3".into(),
                ..Default::default()
            },
            ..Config::default()
        };
        let list = cfg.settings_list();
        for key in ["plex.server", "plex.token", "plex.music_section"] {
            let line =
                list.lines().find(|l| l.split_whitespace().next() == Some(key)).expect("listed");
            assert!(line.ends_with('—'), "{line}");
            assert!(!line.contains("= default"), "{line}");
        }
        let backend =
            list.lines().find(|l| l.trim_start().starts_with("album_art.backend")).expect("listed");
        assert!(backend.contains("= default"), "{backend}");
    }

    #[test]
    fn settings_list_never_prints_token() {
        let cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "s3cr3t-token-value".into(),
                ..PlexConfig::default()
            },
            ..Config::default()
        };
        let list = cfg.settings_list();
        assert!(!list.contains("s3cr3t-token-value"), "{list}");
        assert!(!list.contains("s3cr"), "not even a prefix: {list}");
        assert!(list.contains("(set)"), "{list}");

        let cfg = Config {
            plex: PlexConfig {
                server: "https://me:hunter2@host:32400/?X-Plex-Token=s3cr3t-in-url".into(),
                ..cfg.plex.clone()
            },
            ..cfg
        };
        let list = cfg.settings_list();
        assert!(!list.contains("s3cr3t-in-url") && !list.contains("hunter2"), "{list}");
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("s3cr3t-in-url") && !debug.contains("hunter2"), "{debug}");
    }

    #[test]
    fn restoring_defaults_resets_tunables_but_keeps_access() {
        let mut cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "secret".into(),
                music_section: "3".into(),
                ..Default::default()
            },
            ..Config::default()
        };
        cfg.ui.art_pct = 55;
        cfg.cava.framerate = 90;

        let changes = cfg.restore_defaults();
        assert_eq!(cfg.ui.art_pct, 40);
        assert_eq!(cfg.cava.framerate, 60);
        assert_eq!(cfg.plex.server, "http://host:32400");
        assert_eq!(cfg.plex.token, "secret");
        assert_eq!(cfg.plex.music_section, "3");

        let keys: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
        assert!(keys.contains(&"ui.art_pct"), "{keys:?}");
        assert!(keys.contains(&"cava.framerate"), "{keys:?}");
        assert!(!keys.contains(&"plex.server"), "{keys:?}");
        assert!(!keys.contains(&"plex.token"), "{keys:?}");
        assert!(!keys.contains(&"plex.music_section"), "{keys:?}");
        assert!(cfg.restore_defaults().is_empty());
    }

    #[test]
    fn background_listed_and_restored_against_theme() {
        let row = |cfg: &Config| {
            cfg.setting_rows().into_iter().find(|r| r.key == "theme.background").unwrap()
        };
        let mut cfg = Config::default();
        let r = row(&cfg);
        assert_eq!(
            (r.current.as_str(), r.default.as_deref(), r.is_default()),
            ("none", Some("none"), true)
        );
        assert_eq!(cfg.flat_settings()["theme.background"], "none");

        cfg.theme.name = "nord".into();
        let r = row(&cfg);
        assert_eq!(
            (r.current.as_str(), r.default.as_deref(), r.is_default()),
            ("#2e3440", Some("#2e3440"), true)
        );

        // none is a real override of a theme that has one; so is the same colour.
        cfg.theme.background = Some("none".into());
        let r = row(&cfg);
        assert_eq!((r.current.as_str(), r.is_default()), ("none", false));
        let change = cfg.restore_one("theme.background").expect("an override was dropped");
        assert_eq!((change.from.as_str(), change.to.as_str()), ("none", "#2e3440"));
        cfg.theme.background = Some("#2e3440".into());
        assert!(!row(&cfg).is_default(), "an override equal to the theme's still counts");
        assert!(cfg.restore_one("theme.background").is_some());
        assert_eq!(cfg.theme.background, None);
    }
}
