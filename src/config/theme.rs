//! The `[theme]` settings.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A theme plus overrides; an unset or bad override is the theme's value.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub name: String,
    /// `themes/` beside the config file, `None` for presets only; not a setting.
    #[serde(skip)]
    pub dir: Option<PathBuf>,
    /// Interaction: the cursor, the active tab, the filled progress bar, icons.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Dimmed content and the inactive tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim: Option<String>,
    /// Emphasis: Help keys, the header artist, filter matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    /// The cursor of a pane that does not have keyboard focus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    /// The visualizer ramp: bottom, middle, top.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viz_bottom: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viz_mid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viz_top: Option<String>,
    /// `#rrggbb`, or `none` for the terminal's own background.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Empty rows between the header, tabs, content and progress row: 0 to 3.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_gap: Option<i64>,
    /// Columns inside a box's border on each side: 0 to 3.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inset: Option<i64>,
    /// box, rounded, double, lines or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub borders: Option<String>,
    /// A preset for the five glyphs below; any of them set too replaces its part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_bar: Option<String>,
    /// The progress bar's filled and empty cells and its head, one character each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_filled: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_empty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_head: Option<String>,
    /// The bar's end caps, one character each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress_end: Option<String>,
    /// The end of a text that is cut short, one character.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ellipsis: Option<String>,
    /// The scrollbar's ends and thumb, one character each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_up: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_down: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_thumb: Option<String>,
    /// The volume meter: 8 characters (a level ramp) or 2 (lit, unlit).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_meter: Option<String>,
    /// The visualizer's bar tops: 8 characters, lowest level first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visualizer: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            name: "default".into(),
            dir: None,
            accent: None,
            on_accent: None,
            text: None,
            dim: None,
            secondary: None,
            error: None,
            border: None,
            highlight: None,
            viz_bottom: None,
            viz_mid: None,
            viz_top: None,
            background: None,
            block_gap: None,
            inset: None,
            borders: None,
            progress_bar: None,
            progress_filled: None,
            progress_empty: None,
            progress_head: None,
            progress_start: None,
            progress_end: None,
            ellipsis: None,
            scroll_up: None,
            scroll_down: None,
            scroll_thumb: None,
            volume_meter: None,
            visualizer: None,
        }
    }
}

impl ThemeConfig {
    pub const ROLES: [&'static str; 12] = [
        "accent",
        "on_accent",
        "text",
        "dim",
        "secondary",
        "error",
        "border",
        "highlight",
        "viz_bottom",
        "viz_mid",
        "viz_top",
        "background",
    ];

    pub const SPACING: [&'static str; 2] = ["block_gap", "inset"];

    /// Spacing keys that are words, not numbers.
    pub const SPACING_TEXT: [&'static str; 1] = ["borders"];

    /// `progress_bar` first: a preset applies before the glyphs that replace it.
    pub const SYMBOLS: [&'static str; 12] = [
        "progress_bar",
        "progress_filled",
        "progress_empty",
        "progress_head",
        "progress_start",
        "progress_end",
        "ellipsis",
        "scroll_up",
        "scroll_down",
        "scroll_thumb",
        "volume_meter",
        "visualizer",
    ];

    pub fn is_look_key(key: &str) -> bool {
        Self::SPACING.contains(&key)
            || Self::SPACING_TEXT.contains(&key)
            || Self::SYMBOLS.contains(&key)
    }

    pub fn colour(&self, role: &str) -> Option<&str> {
        match role {
            "accent" => self.accent.as_deref(),
            "on_accent" => self.on_accent.as_deref(),
            "text" => self.text.as_deref(),
            "dim" => self.dim.as_deref(),
            "secondary" => self.secondary.as_deref(),
            "error" => self.error.as_deref(),
            "border" => self.border.as_deref(),
            "highlight" => self.highlight.as_deref(),
            "viz_bottom" => self.viz_bottom.as_deref(),
            "viz_mid" => self.viz_mid.as_deref(),
            "viz_top" => self.viz_top.as_deref(),
            "background" => self.background.as_deref(),
            _ => None,
        }
    }

    pub fn spacing(&self, key: &str) -> Option<i64> {
        match key {
            "block_gap" => self.block_gap,
            "inset" => self.inset,
            _ => None,
        }
    }

    pub fn symbol(&self, key: &str) -> Option<&str> {
        match key {
            "borders" => self.borders.as_deref(),
            "progress_bar" => self.progress_bar.as_deref(),
            "progress_filled" => self.progress_filled.as_deref(),
            "progress_empty" => self.progress_empty.as_deref(),
            "progress_head" => self.progress_head.as_deref(),
            "progress_start" => self.progress_start.as_deref(),
            "progress_end" => self.progress_end.as_deref(),
            "ellipsis" => self.ellipsis.as_deref(),
            "scroll_up" => self.scroll_up.as_deref(),
            "scroll_down" => self.scroll_down.as_deref(),
            "scroll_thumb" => self.scroll_thumb.as_deref(),
            "volume_meter" => self.volume_meter.as_deref(),
            "visualizer" => self.visualizer.as_deref(),
            _ => None,
        }
    }

    pub fn overridden(&self, key: &str) -> bool {
        self.colour(key).is_some() || self.spacing(key).is_some() || self.symbol(key).is_some()
    }

    pub fn override_count(&self) -> usize {
        Self::ROLES
            .iter()
            .chain(&Self::SPACING)
            .chain(&Self::SPACING_TEXT)
            .chain(&Self::SYMBOLS)
            .filter(|key| self.overridden(key))
            .count()
    }

    /// False when there was no override (or no such key).
    pub fn clear_look(&mut self, key: &str) -> bool {
        match key {
            "block_gap" => self.block_gap.take().is_some(),
            "inset" => self.inset.take().is_some(),
            "borders" => self.borders.take().is_some(),
            "progress_bar" => self.progress_bar.take().is_some(),
            "progress_filled" => self.progress_filled.take().is_some(),
            "progress_empty" => self.progress_empty.take().is_some(),
            "progress_head" => self.progress_head.take().is_some(),
            "progress_start" => self.progress_start.take().is_some(),
            "progress_end" => self.progress_end.take().is_some(),
            "ellipsis" => self.ellipsis.take().is_some(),
            "scroll_up" => self.scroll_up.take().is_some(),
            "scroll_down" => self.scroll_down.take().is_some(),
            "scroll_thumb" => self.scroll_thumb.take().is_some(),
            "volume_meter" => self.volume_meter.take().is_some(),
            "visualizer" => self.visualizer.take().is_some(),
            _ => false,
        }
    }

    pub fn slot(&mut self, role: &str) -> Option<&mut Option<String>> {
        match role {
            "accent" => Some(&mut self.accent),
            "on_accent" => Some(&mut self.on_accent),
            "text" => Some(&mut self.text),
            "dim" => Some(&mut self.dim),
            "secondary" => Some(&mut self.secondary),
            "error" => Some(&mut self.error),
            "border" => Some(&mut self.border),
            "highlight" => Some(&mut self.highlight),
            "viz_bottom" => Some(&mut self.viz_bottom),
            "viz_mid" => Some(&mut self.viz_mid),
            "viz_top" => Some(&mut self.viz_top),
            "background" => Some(&mut self.background),
            _ => None,
        }
    }

    pub fn clear_overrides(&mut self) {
        let name = std::mem::take(&mut self.name);
        let dir = self.dir.take();
        *self = Self { name, dir, ..Self::default() };
    }
}
