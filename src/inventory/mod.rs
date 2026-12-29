//! Every setting, described once. `every_setting_is_described` fails when a
//! `Config` field is added or renamed without an entry here.

mod settings;

pub use settings::{ALL, NEXT_START};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    /// A secret: never rendered, only replaced.
    Secret,
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Float {
        min: Option<f64>,
        max: Option<f64>,
    },
    Bool,
    Enum {
        options: &'static [&'static str],
    },
    /// One of a set found when the editor opens: cava's sources, the themes.
    EnumDynamic,
    /// A list, one item per line.
    List,
    /// Two numbers, `[width, height]`.
    Pair,
    /// Three whole numbers, `[title, artist, album]` weights.
    Triple,
    /// A colour: one of the 16 ANSI colours, or `#rrggbb`.
    Color,
    /// A glyph or a few (a theme's symbols): checked by `theme::set_symbol`.
    Symbol,
}

#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// Dotted key: `ui.art_pct`.
    pub key: &'static str,
    pub label: &'static str,
    /// One line: what it changes.
    pub help: &'static str,
    pub kind: Kind,
    pub group: &'static str,
    /// A row that does not apply is dimmed, and still editable.
    pub applies: Option<Applies>,
}

/// A setting that only matters while another one holds a value.
#[derive(Debug, Clone, Copy)]
pub struct Applies {
    pub key: &'static str,
    pub when: When,
    /// Shown in the details pane while the rule does not hold.
    pub reason: &'static str,
}

/// As `shmc config --list` prints it (`true`/`false` for a yes/no).
#[derive(Debug, Clone, Copy)]
pub enum When {
    Is(&'static str),
    IsNot(&'static str),
}

impl Setting {
    /// Why this setting has no effect now, if so; `current` reads a value by key.
    pub fn unused_because(&self, current: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
        let rule = self.applies?;
        let now = current(rule.key)?;
        let holds = match rule.when {
            When::Is(v) => now == v,
            When::IsNot(v) => now != v,
        };
        (!holds).then_some(rule.reason)
    }
}

pub const GROUPS: &[&str] = &[
    "Plex",
    "Playback",
    "Album art",
    "Visualizer",
    "Interface",
    "Playlists",
    "Theme",
    "Spacing",
    "Symbols",
];

/// The groups the Theme tab lists; every other group is on the Config tab.
pub const THEME_GROUPS: &[&str] = &["Theme", "Spacing", "Symbols"];

pub fn is_theme_group(group: &str) -> bool {
    THEME_GROUPS.contains(&group)
}

impl Setting {
    pub fn next_start(&self) -> bool {
        NEXT_START.contains(&self.key)
    }
}

pub fn find(key: &str) -> Option<&'static Setting> {
    ALL.iter().find(|s| s.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::BTreeSet;

    #[test]
    fn every_setting_is_described() {
        let keys = Config::default().flat_settings();
        let described: BTreeSet<&str> = ALL.iter().map(|s| s.key).collect();
        for key in keys.keys() {
            assert!(described.contains(key.as_str()), "{key} has no description");
        }
        for setting in ALL {
            assert!(keys.contains_key(setting.key), "{} is not a setting any more", setting.key);
        }
    }

    #[test]
    fn next_start_keys_are_settings() {
        for key in NEXT_START {
            assert!(find(key).is_some(), "{key}");
        }
    }

    #[test]
    fn every_setting_has_label_and_help() {
        for setting in ALL {
            assert!(!setting.label.is_empty(), "{} has no label", setting.key);
            assert!(!setting.help.is_empty(), "{} has no help", setting.key);
            assert!(!setting.help.contains('\n'), "{} help must be one line", setting.key);
            assert!(
                setting.help.chars().count() <= 110,
                "{} help is too long for the pane: {}",
                setting.key,
                setting.help
            );
            assert!(
                GROUPS.contains(&setting.group),
                "{} has an unknown group {}",
                setting.key,
                setting.group
            );
        }
    }

    #[test]
    fn applies_rules_name_real_setting_and_value() {
        let keys = Config::default().flat_settings();
        for setting in ALL {
            let Some(rule) = setting.applies else { continue };
            assert!(keys.contains_key(rule.key), "{}: {} is not a setting", setting.key, rule.key);
            assert_ne!(rule.key, setting.key, "{} depends on itself", setting.key);
            let (When::Is(v) | When::IsNot(v)) = rule.when;
            match find(rule.key).map(|s| s.kind) {
                Some(Kind::Enum { options }) => assert!(
                    options.contains(&v),
                    "{}: {v:?} is not an option of {}",
                    setting.key,
                    rule.key
                ),
                Some(Kind::Bool) => assert!(v == "true" || v == "false", "{}: {v:?}", setting.key),
                _ => {}
            }
            assert!(!rule.reason.is_empty(), "{} has no reason", setting.key);
        }
    }

    #[test]
    fn keys_and_labels_are_unique() {
        let mut keys = BTreeSet::new();
        let mut labels = BTreeSet::new();
        for setting in ALL {
            assert!(keys.insert(setting.key), "{} is listed twice", setting.key);
            assert!(
                labels.insert(setting.label),
                "{} reuses the label {:?}",
                setting.key,
                setting.label
            );
        }
    }

    #[test]
    fn enum_options_match_what_code_accepts() {
        assert_eq!(options("ui.icons"), Some(&["nerd", "ascii"][..]), "ui.icons");
        assert_eq!(
            options("ui.volume_display"),
            Some(&["meter", "percent", "both"][..]),
            "ui.volume_display"
        );
        assert_eq!(
            options("ui.rating_style"),
            Some(&["five", "one", "off"][..]),
            "ui.rating_style"
        );
        assert_eq!(options("ui.header"), Some(&["full", "compact"][..]), "ui.header");
        assert_eq!(
            options("theme.borders"),
            Some(&["box", "rounded", "double", "lines", "none"][..]),
            "theme.borders"
        );
        assert_eq!(options("ui.mode_flags"), Some(&["icons", "words"][..]), "ui.mode_flags");
        assert_eq!(
            options("ui.visualizer_mode"),
            Some(&["adaptive", "spread"][..]),
            "ui.visualizer_mode"
        );
        assert_eq!(
            options("ui.visualizer_anchor"),
            Some(&["bar", "gap"][..]),
            "ui.visualizer_anchor"
        );
        assert_eq!(
            options("ui.album_sort"),
            Some(&["year", "year_desc", "title"][..]),
            "ui.album_sort"
        );
        assert_eq!(
            options("ui.playlist_numbering"),
            Some(&["position", "none"][..]),
            "ui.playlist_numbering"
        );
        assert_eq!(
            options("album_art.backend"),
            Some(&["auto", "kitty", "iterm2", "sixel", "halfblocks", "none"][..]),
            "album_art.backend"
        );
    }

    #[test]
    fn enum_has_two_options_at_least() {
        for setting in ALL {
            if let Kind::Enum { options } = setting.kind {
                assert!(
                    options.len() >= 2,
                    "{} is an enum with {} option(s)",
                    setting.key,
                    options.len()
                );
            }
        }
    }

    #[test]
    fn int_defaults_are_within_their_range() {
        let values = Config::default().flat_values().unwrap();
        for setting in ALL {
            let Kind::Int { min, max } = setting.kind else { continue };
            let Some(n) = values.get(setting.key).and_then(|v| v.as_integer()) else { continue };
            assert!(min.is_none_or(|m| n >= m), "{} default {n} is below its minimum", setting.key);
            assert!(max.is_none_or(|m| n <= m), "{} default {n} is above its maximum", setting.key);
        }
    }

    fn options(key: &str) -> Option<&'static [&'static str]> {
        match find(key)?.kind {
            Kind::Enum { options } => Some(options),
            _ => None,
        }
    }
}
