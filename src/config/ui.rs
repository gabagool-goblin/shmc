//! The `[ui]` settings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumeDisplay {
    Meter,
    Percent,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RatingStyle {
    Five,
    One,
    Off,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// vim's scrolloff, clamped to (pane_height - 1) / 2.
    pub scrolloff: usize,
    /// On `o`, in Browser and Playlists.
    pub center_cursor: bool,
    pub auto_follow: bool,
    pub restore_queue: bool,
    pub check_for_updates: bool,
    /// "nerd" or "ascii"; ASCII when the locale is not UTF-8.
    pub icons: String,
    /// "meter", "percent" or "both".
    pub volume_display: String,
    /// "icons" or "words".
    pub mode_flags: String,
    /// "five", "one" or "off".
    pub rating_style: String,
    /// "full" or "compact".
    pub header: String,
    /// Art width in percent: the cap when square, the split otherwise.
    pub art_pct: u16,
    pub art_square: bool,
    /// Only below a width-capped square cover.
    pub art_metadata: bool,
    /// Padding on the art's limiting axis, in pixels.
    pub art_pad_px: u16,
    /// Visualizer height in percent of the queue column (0 = hidden).
    pub visualizer_pct: u16,
    /// "adaptive" (as many bars as fit) or "spread" (up to `visualizer_bars`).
    pub visualizer_mode: String,
    pub visualizer_bars: u16,
    /// Spread mode: "bar" or "gap", whichever keeps its set size.
    pub visualizer_anchor: String,
    /// At least, in cells.
    pub visualizer_bar_width: u16,
    /// At least, in cells.
    pub visualizer_bar_gap: u16,
    /// "year", "year_desc" or "title".
    pub album_sort: String,
    pub release_types: bool,
    /// After this many seconds `<` restarts the track (0 = always go back).
    pub prev_restart_secs: u64,
    /// "position" (1..N) or "none".
    pub playlist_numbering: String,
    /// 0 = preview off.
    pub preview_tracks: usize,
    pub preview_debounce_ms: u64,
    /// In tracks (0 = never).
    pub confirm_playlist_over: usize,
    /// Title, Artist and Album widths; 0 hides a column, but not all three.
    pub column_weights: Vec<i64>,
    pub queue_columns: Vec<String>,
}

pub const DEFAULT_COLUMN_WEIGHTS: [i64; 3] = [30, 24, 46];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueColumn {
    Title,
    Artist,
    Album,
    Len,
    Track,
    Year,
    Codec,
}

impl QueueColumn {
    pub const DEFAULT: [QueueColumn; 4] =
        [QueueColumn::Title, QueueColumn::Artist, QueueColumn::Album, QueueColumn::Len];

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "title" => Self::Title,
            "artist" => Self::Artist,
            "album" => Self::Album,
            "len" => Self::Len,
            "track" => Self::Track,
            "year" => Self::Year,
            "codec" => Self::Codec,
            _ => return None,
        })
    }

    /// Index into the Title, Artist, Album weights.
    pub fn text_index(self) -> Option<usize> {
        match self {
            Self::Title => Some(0),
            Self::Artist => Some(1),
            Self::Album => Some(2),
            _ => None,
        }
    }
}

pub fn default_queue_columns() -> Vec<String> {
    ["title", "artist", "album", "len"].map(String::from).to_vec()
}

/// Names the key, never the value.
pub fn queue_columns_problem(cols: &[String]) -> Option<String> {
    if cols.is_empty() {
        return Some("ui.queue_columns is empty".into());
    }
    let mut seen = Vec::new();
    for name in cols {
        let Some(col) = QueueColumn::parse(name) else {
            return Some("ui.queue_columns has an unknown column name".into());
        };
        if seen.contains(&col) {
            return Some("ui.queue_columns lists a column twice".into());
        }
        seen.push(col);
    }
    if !seen.iter().any(|c| c.text_index().is_some()) {
        return Some("ui.queue_columns needs title, artist or album".into());
    }
    None
}

/// Keeps the arithmetic far from overflowing.
const COLUMN_WEIGHT_MAX: i64 = 10_000;

/// Names the key, never the value.
pub fn column_weights_problem(weights: &[i64]) -> Option<String> {
    if weights.len() != 3 {
        return Some("ui.column_weights needs three numbers: Title, Artist, Album".into());
    }
    if weights.iter().any(|w| !(0..=COLUMN_WEIGHT_MAX).contains(w)) {
        return Some(format!("ui.column_weights numbers must be 0-{COLUMN_WEIGHT_MAX}"));
    }
    if weights.iter().all(|w| *w == 0) {
        return Some("ui.column_weights needs at least one column above 0".into());
    }
    None
}

impl UiConfig {
    pub fn ascii_icons(&self) -> bool {
        self.icons.eq_ignore_ascii_case("ascii") || !locale_is_utf8()
    }

    pub fn volume_mode(&self) -> VolumeDisplay {
        if self.volume_display.eq_ignore_ascii_case("meter") {
            VolumeDisplay::Meter
        } else if self.volume_display.eq_ignore_ascii_case("percent") {
            VolumeDisplay::Percent
        } else {
            VolumeDisplay::Both
        }
    }

    pub fn rating_mode(&self) -> RatingStyle {
        if self.rating_style.eq_ignore_ascii_case("one") {
            RatingStyle::One
        } else if self.rating_style.eq_ignore_ascii_case("off") {
            RatingStyle::Off
        } else {
            RatingStyle::Five
        }
    }

    pub fn compact_header(&self) -> bool {
        self.header.eq_ignore_ascii_case("compact")
    }

    pub fn mode_words(&self) -> bool {
        self.mode_flags.eq_ignore_ascii_case("words")
    }

    /// Names the keys, never the values.
    pub fn enum_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !["bar", "gap"].contains(&self.visualizer_anchor.as_str()) {
            out.push("ui.visualizer_anchor is not bar or gap; using gap".to_string());
        }
        if !["full", "compact"].iter().any(|v| self.header.eq_ignore_ascii_case(v)) {
            out.push("ui.header is not full or compact; using full".to_string());
        }
        out
    }

    pub fn effective_column_weights(&self) -> [u32; 3] {
        let w = if column_weights_problem(&self.column_weights).is_none() {
            &self.column_weights[..]
        } else {
            &DEFAULT_COLUMN_WEIGHTS[..]
        };
        [w[0] as u32, w[1] as u32, w[2] as u32]
    }

    pub fn effective_queue_columns(&self) -> Vec<QueueColumn> {
        if queue_columns_problem(&self.queue_columns).is_some() {
            return QueueColumn::DEFAULT.to_vec();
        }
        self.queue_columns.iter().filter_map(|n| QueueColumn::parse(n)).collect()
    }

    pub fn queue_columns_all_hidden(&self) -> bool {
        let w = self.effective_column_weights();
        !self.effective_queue_columns().iter().any(|c| c.text_index().is_some_and(|i| w[i] > 0))
    }

    /// Zero-weight text columns hidden; the default list if none would be left.
    pub fn resolved_queue_columns(&self) -> Vec<QueueColumn> {
        let w = self.effective_column_weights();
        let mut cols = self.effective_queue_columns();
        if self.queue_columns_all_hidden() {
            cols = QueueColumn::DEFAULT.to_vec();
        }
        cols.retain(|c| c.text_index().is_none_or(|i| w[i] > 0));
        cols
    }

    pub fn numbers_playlists(&self) -> bool {
        !self.playlist_numbering.eq_ignore_ascii_case("none")
    }
}

fn locale_is_utf8() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .map(|v| {
            let up = v.to_ascii_uppercase();
            up.contains("UTF-8") || up.contains("UTF8")
        })
        .unwrap_or(true)
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            scrolloff: 4,
            center_cursor: true,
            auto_follow: true,
            restore_queue: true,
            check_for_updates: false,
            icons: "nerd".into(),
            volume_display: "both".into(),
            rating_style: "five".into(),
            mode_flags: "icons".into(),
            header: "full".into(),
            art_pct: 40,
            art_square: true,
            art_metadata: false,
            art_pad_px: 1,
            visualizer_pct: 50,
            visualizer_mode: "adaptive".into(),
            visualizer_bars: 20,
            visualizer_anchor: "gap".into(),
            visualizer_bar_width: 3,
            visualizer_bar_gap: 1,
            album_sort: "year".into(),
            release_types: true,
            prev_restart_secs: 3,
            playlist_numbering: "position".into(),
            preview_tracks: 500,
            preview_debounce_ms: 150,
            confirm_playlist_over: 1000,
            column_weights: DEFAULT_COLUMN_WEIGHTS.to_vec(),
            queue_columns: default_queue_columns(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_queue_columns_named_and_default() {
        let list = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for bad in [&["title", "nope"][..], &["title", "title"], &[], &["len", "year"]] {
            let problem = queue_columns_problem(&list(bad)).expect("a problem");
            assert!(problem.contains("ui.queue_columns"), "{bad:?}");
            let ui = UiConfig { queue_columns: list(bad), ..UiConfig::default() };
            assert_eq!(ui.effective_queue_columns(), QueueColumn::DEFAULT, "{bad:?}");
        }
        assert!(queue_columns_problem(&default_queue_columns()).is_none());
    }

    #[test]
    fn zero_weight_hides_text_column() {
        let ui = UiConfig {
            queue_columns: ["album", "track", "title", "len"].map(String::from).to_vec(),
            column_weights: vec![30, 24, 0],
            ..UiConfig::default()
        };
        use QueueColumn::*;
        assert_eq!(ui.resolved_queue_columns(), [Track, Title, Len]);
        let ui = UiConfig { queue_columns: ["album", "len"].map(String::from).to_vec(), ..ui };
        assert!(ui.queue_columns_all_hidden());
        assert_eq!(ui.resolved_queue_columns(), [Title, Artist, Len]);
    }

    #[test]
    fn bad_column_weights_named_and_default() {
        let with = |w: &[i64]| UiConfig { column_weights: w.to_vec(), ..UiConfig::default() };
        assert_eq!(with(&[10, 0, 5]).effective_column_weights(), [10, 0, 5]);
        for bad in [&[30, 24][..], &[1, 2, 3, 4], &[-1, 5, 5], &[0, 0, 0], &[1, 2, 99_999]] {
            assert_eq!(with(bad).effective_column_weights(), [30, 24, 46], "{bad:?}");
            assert!(column_weights_problem(bad).is_some(), "{bad:?}");
        }
        assert!(column_weights_problem(&DEFAULT_COLUMN_WEIGHTS).is_none());
    }
}
