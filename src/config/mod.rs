//! The config schema and its defaults.

mod cava;
mod file;
mod paths;
mod settings;
mod theme;
mod ui;
pub mod watch;

pub use cava::{
    CavaConfig, CavaSettings, CAVA_FRAMERATE, CAVA_HIGHER_CUTOFF_HZ, CAVA_LOWER_CUTOFF_HZ,
    CAVA_NOISE_REDUCTION, CAVA_SENSITIVITY,
};
pub(crate) use file::Conflicts;
pub(crate) use file::{ensure_config_dir, scrub_value, write_text};
pub use file::{retired_keys, shared_config_warning};
pub use paths::{
    cache_dir, config_path, log_dir, queue_path, state_dir, themes_dir_for, usable_log_dir, NO_HOME,
};
pub use settings::{SettingChange, SettingRow, NO_DEFAULT};
pub use theme::ThemeConfig;
pub use ui::{
    column_weights_problem, default_queue_columns, queue_columns_problem, QueueColumn, RatingStyle,
    UiConfig, VolumeDisplay, DEFAULT_COLUMN_WEIGHTS,
};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The raw `[keys]` table; `ui::keymap` validates and applies it.
pub type KeyTable = BTreeMap<String, BTreeMap<String, Vec<String>>>;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub plex: PlexConfig,
    pub keys: KeyTable,
    pub mpv: MpvConfig,
    pub album_art: AlbumArtConfig,
    pub cava: CavaConfig,
    pub ui: UiConfig,
    pub theme: ThemeConfig,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlexConfig {
    pub server: String,
    pub token: String,
    /// Empty uses the first music library.
    pub music_section: String,
    /// Ratings, radio and playlist changes.
    pub allow_writes: bool,
    pub report_playback: bool,
}

impl std::fmt::Debug for PlexConfig {
    /// The token never appears in a debug dump.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlexConfig")
            .field("server", &crate::redact::shown_server(&self.server))
            .field("token", &token_label(&self.token))
            .field("music_section", &self.music_section)
            .field("allow_writes", &self.allow_writes)
            .field("report_playback", &self.report_playback)
            .finish()
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("plex", &self.plex)
            .field("mpv", &self.mpv)
            .field("album_art", &self.album_art)
            .field("cava", &self.cava)
            .field("ui", &self.ui)
            .finish()
    }
}

/// Goes into bug reports.
pub(crate) fn token_label(token: &str) -> &'static str {
    if token.is_empty() {
        "(missing)"
    } else {
        "(set)"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MpvConfig {
    pub path: String,
    pub extra_args: Vec<String>,
    /// 0-100, at startup.
    pub volume: f64,
    pub loudness_leveling: String,
    pub leveling_preamp: f64,
}

pub const LEVELING_PREAMP_DB: (f64, f64) = (-15.0, 15.0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbumArtConfig {
    /// auto | kitty | iterm2 | sixel | halfblocks | none
    pub backend: String,
    /// [width, height]; [0, 0] = no limit.
    pub max_size_px: [u32; 2],
    /// In MiB (0 = no cache).
    pub cache_mb: u64,
}

impl Default for MpvConfig {
    fn default() -> Self {
        Self {
            path: "mpv".into(),
            extra_args: Vec::new(),
            volume: 100.0,
            loudness_leveling: "off".into(),
            leveling_preamp: 0.0,
        }
    }
}

impl MpvConfig {
    pub fn leveling(&self) -> crate::playback::Leveling {
        crate::playback::Leveling::parse(&self.loudness_leveling).unwrap_or_default()
    }

    pub fn preamp_db(&self) -> f64 {
        let (lo, hi) = LEVELING_PREAMP_DB;
        if (lo..=hi).contains(&self.leveling_preamp) {
            self.leveling_preamp
        } else {
            0.0
        }
    }

    /// Names the keys, never the values.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if crate::playback::Leveling::parse(&self.loudness_leveling).is_none() {
            out.push("mpv.loudness_leveling is not off, track or album; using off".to_string());
        }
        if self.preamp_db() != self.leveling_preamp {
            let (lo, hi) = LEVELING_PREAMP_DB;
            out.push(format!("mpv.leveling_preamp must be {lo}-{hi}; using 0"));
        }
        out
    }
}

impl Default for AlbumArtConfig {
    fn default() -> Self {
        Self { backend: "auto".into(), max_size_px: [0, 0], cache_mb: 200 }
    }
}

pub fn server_is_https(server: &str) -> bool {
    server.trim().to_ascii_lowercase().starts_with("https://")
}

/// Only a warning: plain HTTP on a LAN is legitimate.
pub fn plain_http_warning(server: &str) -> Option<String> {
    let server = server.trim();
    if server.is_empty() || server_is_https(server) {
        return None;
    }
    Some(
        "plex.server is not https://: the token travels in cleartext; outside your own network, use https:// or a VPN."
            .to_string(),
    )
}

impl Config {
    pub fn needs_setup(&self) -> bool {
        self.plex.server.trim().is_empty() || self.plex.token.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_setup_until_both_are_present() {
        let mut c = Config::default();
        assert!(c.needs_setup());
        c.plex.server = "http://host:32400".into();
        assert!(c.needs_setup());
        c.plex.token = "abc".into();
        assert!(!c.needs_setup());
        c.plex.token = "   ".into();
        assert!(c.needs_setup());
    }

    #[test]
    fn server_must_be_https_to_be_encrypted() {
        assert!(server_is_https("https://plex.example:32400"));
        assert!(plain_http_warning("https://plex.example:32400").is_none());
        assert!(!server_is_https("http://192.168.1.100:32400"));
        assert!(plain_http_warning("http://192.168.1.100:32400").is_some());
        assert!(!server_is_https("192.168.1.100:32400"));
        assert!(!server_is_https(""));
        assert!(plain_http_warning("").is_none());
    }

    #[test]
    fn missing_fields_fall_back_to_current_defaults() {
        let cfg: Config = toml::from_str(
            "[plex]\nserver = \"http://host:32400\"\ntoken = \"t\"\n\
             [album_art]\nbackend = \"iterm2\"\n",
        )
        .unwrap();
        assert_eq!(cfg.album_art.backend, "iterm2");
        assert_eq!(cfg.album_art.cache_mb, 200);
        assert_eq!(cfg.cava.source, "");
        assert_eq!(cfg.cava.framerate, 60);
        assert!(cfg.ui.auto_follow, "missing auto_follow defaults to on");
        assert_eq!(cfg.ui.prev_restart_secs, 3);
        assert_eq!(cfg.ui.album_sort, "year");
    }

    #[test]
    fn debug_output_never_contains_the_token() {
        let cfg = Config {
            plex: PlexConfig {
                server: "http://host:32400".into(),
                token: "s3cr3t-token-value".into(),
                ..PlexConfig::default()
            },
            ..Config::default()
        };
        let text = format!("{cfg:?}");
        assert!(!text.contains("s3cr3t"), "{text}");
        assert!(text.contains("(set)"), "{text}");
    }
}
