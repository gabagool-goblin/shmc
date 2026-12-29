//! Spacing, borders and symbols: what a theme sets besides colours.

use super::{str_width, Styles};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    Box,
    Rounded,
    Double,
    Lines,
    None,
}

impl BorderStyle {
    pub const NAMES: [&'static str; 5] = ["box", "rounded", "double", "lines", "none"];

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "box" => Some(Self::Box),
            "rounded" => Some(Self::Rounded),
            "double" => Some(Self::Double),
            "lines" => Some(Self::Lines),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    pub fn boxed(self) -> bool {
        matches!(self, Self::Box | Self::Rounded | Self::Double)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spacing {
    /// Empty rows between the header, tabs, content and progress row.
    pub block_gap: u16,
    /// Columns inside a box's border on each side.
    pub inset: u16,
    pub borders: BorderStyle,
}

impl Spacing {
    pub const DEFAULT: Spacing = Spacing { block_gap: 0, inset: 1, borders: BorderStyle::Box };
    pub const MAX: i64 = 3;
}

/// The header reserves eight cells for the meter either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meter {
    /// Lowest first: cell `i` draws the `i`th glyph, lit or not.
    Ramp([char; 8]),
    /// Lit, unlit.
    Pair(char, char),
}

/// Each slot is one single-column character, so the layout never changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Symbols {
    /// `None` is a cell coloured through its background, no glyph.
    pub progress_filled: Option<char>,
    pub progress_empty: Option<char>,
    pub progress_head: Option<char>,
    /// Drawn outside the bar; `None` is no cap.
    pub progress_start: Option<char>,
    pub progress_end: Option<char>,
    pub ellipsis: char,
    pub scroll_up: char,
    pub scroll_down: char,
    pub scroll_thumb: char,
    pub volume_meter: Meter,
    /// Lowest level first.
    pub visualizer: [char; 8],
}

pub const EIGHTHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Filled, empty, head, start cap, end cap: the order of [`PROGRESS_PRESETS`].
pub type ProgressGlyphs = [Option<char>; 5];

impl Symbols {
    pub fn progress(&self) -> ProgressGlyphs {
        [
            self.progress_filled,
            self.progress_empty,
            self.progress_head,
            self.progress_start,
            self.progress_end,
        ]
    }

    fn set_progress(&mut self, g: ProgressGlyphs) {
        [
            self.progress_filled,
            self.progress_empty,
            self.progress_head,
            self.progress_start,
            self.progress_end,
        ] = g;
    }

    pub const DEFAULT: Symbols = Symbols {
        progress_filled: None,
        progress_empty: None,
        progress_head: None,
        progress_start: None,
        progress_end: None,
        ellipsis: '…',
        scroll_up: '▲',
        scroll_down: '▼',
        scroll_thumb: '█',
        volume_meter: Meter::Ramp(EIGHTHS),
        visualizer: EIGHTHS,
    };
}

/// What a theme sets besides colours; styles come from theme files only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub spacing: Spacing,
    pub symbols: Symbols,
    pub styles: Styles,
}

impl Look {
    pub const DEFAULT: Look =
        Look { spacing: Spacing::DEFAULT, symbols: Symbols::DEFAULT, styles: Styles::NONE };

    /// Every non-ASCII symbol back to the default, for `ui.icons = "ascii"`.
    pub fn for_ascii(self) -> Look {
        let (mut s, d) = (self.symbols, Symbols::DEFAULT);
        let keep = |c: &Option<char>| c.is_none_or(|c| c.is_ascii());
        if !keep(&s.progress_filled) {
            s.progress_filled = d.progress_filled;
        }
        if !keep(&s.progress_empty) {
            s.progress_empty = d.progress_empty;
        }
        if !keep(&s.progress_head) {
            s.progress_head = d.progress_head;
        }
        if !keep(&s.progress_start) {
            s.progress_start = d.progress_start;
        }
        if !keep(&s.progress_end) {
            s.progress_end = d.progress_end;
        }
        for (slot, default) in [
            (&mut s.ellipsis, d.ellipsis),
            (&mut s.scroll_up, d.scroll_up),
            (&mut s.scroll_down, d.scroll_down),
            (&mut s.scroll_thumb, d.scroll_thumb),
        ] {
            if !slot.is_ascii() {
                *slot = default;
            }
        }
        let meter_ascii = match s.volume_meter {
            Meter::Ramp(r) => r.iter().all(char::is_ascii),
            Meter::Pair(a, b) => a.is_ascii() && b.is_ascii(),
        };
        if !meter_ascii {
            s.volume_meter = d.volume_meter;
        }
        if !s.visualizer.iter().all(char::is_ascii) {
            s.visualizer = d.visualizer;
        }
        Look { symbols: s, ..self }
    }
}

impl Default for Look {
    fn default() -> Self {
        Look::DEFAULT
    }
}

/// One character, one column wide: anything else shifts the cells the layout counts.
pub fn parse_glyph(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control() && str_width(text) == 1).then_some(c)
}

/// One character, or `solid` for none; `solid` overrides a theme's glyph.
fn parse_progress_glyph(text: &str) -> Option<Option<char>> {
    if text == "solid" {
        return Some(None);
    }
    parse_glyph(text).map(Some)
}

pub fn parse_ramp(text: &str) -> Option<[char; 8]> {
    let glyphs: Vec<char> = text.chars().collect();
    let glyphs: [char; 8] = glyphs.try_into().ok()?;
    glyphs.iter().all(|c| parse_glyph(&c.to_string()).is_some()).then_some(glyphs)
}

/// A value that is exactly a name is that preset, else glyphs; the first is the default.
pub const METER_PRESETS: &[(&str, Meter)] = &[
    ("blocks", Meter::Ramp(EIGHTHS)),
    ("squares", Meter::Pair('■', '·')),
    ("outline", Meter::Pair('■', '□')),
    ("plain", Meter::Pair('#', '-')),
];

pub const VISUALIZER_PRESETS: &[(&str, [char; 8])] =
    &[("blocks", EIGHTHS), ("ascii", ['_', '.', '-', '=', '+', '*', '#', '@'])];

/// `angled` and `rounded` need Powerline glyphs.
pub const PROGRESS_PRESETS: &[(&str, ProgressGlyphs)] = &[
    ("solid", [None; 5]),
    ("line", [Some('━'), Some('─'), None, None, None]),
    ("dot", [Some('━'), Some('─'), Some('●'), None, None]),
    ("plain", [Some('='), Some('-'), Some('>'), None, None]),
    ("angled", [None, None, Some('\u{e0b0}'), None, None]),
    ("rounded", [None, None, None, Some('\u{e0b6}'), Some('\u{e0b4}')]),
];

/// For the config screen's picker.
pub fn symbol_presets(key: &str) -> Option<Vec<&'static str>> {
    match key {
        "progress_bar" => Some(PROGRESS_PRESETS.iter().map(|(n, _)| *n).collect()),
        "volume_meter" => Some(METER_PRESETS.iter().map(|(n, _)| *n).collect()),
        "visualizer" => Some(VISUALIZER_PRESETS.iter().map(|(n, _)| *n).collect()),
        _ => None,
    }
}

pub fn parse_visualizer(text: &str) -> Option<[char; 8]> {
    match VISUALIZER_PRESETS.iter().find(|(name, _)| *name == text) {
        Some((_, ramp)) => Some(*ramp),
        None => parse_ramp(text),
    }
}

pub fn parse_meter(text: &str) -> Option<Meter> {
    if let Some((_, meter)) = METER_PRESETS.iter().find(|(name, _)| *name == text) {
        return Some(*meter);
    }
    if let Some(ramp) = parse_ramp(text) {
        return Some(Meter::Ramp(ramp));
    }
    let glyphs: Vec<char> = text.chars().collect();
    match glyphs[..] {
        [a, b] if [a, b].iter().all(|c| parse_glyph(&c.to_string()).is_some()) => {
            Some(Meter::Pair(a, b))
        }
        _ => None,
    }
}

pub fn symbol_rule(key: &str) -> &'static str {
    match key {
        "volume_meter" => {
            "must be blocks, squares, outline or plain, or 8 characters, or 2 (lit, unlit), each one column wide"
        }
        "visualizer" => "must be blocks or ascii, or 8 characters, each one column wide",
        "progress_bar" => "must be solid, line, dot, plain, angled or rounded",
        "progress_filled" | "progress_empty" | "progress_head" | "progress_start" | "progress_end" => {
            "must be one character, one column wide, or solid"
        }
        _ => "must be one character, one column wide",
    }
}

/// False, and the look untouched, when the key or the text does not fit.
pub fn set_symbol(look: &mut Look, key: &str, text: &str) -> bool {
    let s = &mut look.symbols;
    match key {
        "progress_bar" => PROGRESS_PRESETS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, glyphs)| s.set_progress(*glyphs)),
        "progress_filled" => parse_progress_glyph(text).map(|c| s.progress_filled = c),
        "progress_empty" => parse_progress_glyph(text).map(|c| s.progress_empty = c),
        "progress_head" => parse_progress_glyph(text).map(|c| s.progress_head = c),
        "progress_start" => parse_progress_glyph(text).map(|c| s.progress_start = c),
        "progress_end" => parse_progress_glyph(text).map(|c| s.progress_end = c),
        "ellipsis" => parse_glyph(text).map(|c| s.ellipsis = c),
        "scroll_up" => parse_glyph(text).map(|c| s.scroll_up = c),
        "scroll_down" => parse_glyph(text).map(|c| s.scroll_down = c),
        "scroll_thumb" => parse_glyph(text).map(|c| s.scroll_thumb = c),
        "volume_meter" => parse_meter(text).map(|m| s.volume_meter = m),
        "visualizer" => parse_visualizer(text).map(|r| s.visualizer = r),
        _ => None,
    }
    .is_some()
}

/// False, and the look untouched, for an unknown key or a value outside `0..=3`.
pub fn set_spacing(look: &mut Look, key: &str, value: i64) -> bool {
    let Ok(v) = u16::try_from(value) else {
        return false;
    };
    if i64::from(v) > Spacing::MAX {
        return false;
    }
    match key {
        "block_gap" => look.spacing.block_gap = v,
        "inset" => look.spacing.inset = v,
        _ => return false,
    }
    true
}

/// False, and the look untouched, for an unknown key or word.
pub fn set_spacing_text(look: &mut Look, key: &str, text: &str) -> bool {
    match (key, BorderStyle::parse(text)) {
        ("borders", Some(style)) => look.spacing.borders = style,
        _ => return false,
    }
    true
}

pub fn spacing_text_rule(key: &str) -> &'static str {
    match key {
        "borders" => "must be box, rounded, double, lines or none",
        _ => "is not a setting",
    }
}

/// As the config shows and an export writes it; an unset progress glyph is `solid`.
pub fn look_text(look: &Look, key: &str) -> Option<String> {
    let s = &look.symbols;
    let glyph = |c: Option<char>| c.map_or_else(|| "solid".to_string(), String::from);
    Some(match key {
        "block_gap" => look.spacing.block_gap.to_string(),
        "inset" => look.spacing.inset.to_string(),
        "borders" => look.spacing.borders.name().to_string(),
        "progress_filled" => glyph(s.progress_filled),
        "progress_empty" => glyph(s.progress_empty),
        "progress_head" => glyph(s.progress_head),
        "progress_start" => glyph(s.progress_start),
        "progress_end" => glyph(s.progress_end),
        // `custom` is no value to set; the glyphs are the other rows.
        "progress_bar" => PROGRESS_PRESETS
            .iter()
            .find(|(_, g)| *g == s.progress())
            .map_or("custom", |(name, _)| *name)
            .to_string(),
        "ellipsis" => s.ellipsis.to_string(),
        "scroll_up" => s.scroll_up.to_string(),
        "scroll_down" => s.scroll_down.to_string(),
        "scroll_thumb" => s.scroll_thumb.to_string(),
        "volume_meter" => match METER_PRESETS.iter().find(|(_, m)| *m == s.volume_meter) {
            Some((name, _)) => (*name).to_string(),
            None => match s.volume_meter {
                Meter::Ramp(r) => r.iter().collect(),
                Meter::Pair(a, b) => format!("{a}{b}"),
            },
        },
        "visualizer" => match VISUALIZER_PRESETS.iter().find(|(_, r)| *r == s.visualizer) {
            Some((name, _)) => (*name).to_string(),
            None => s.visualizer.iter().collect(),
        },
        _ => return None,
    })
}

/// Chrome rows that do not depend on the gap; compact `none` keeps one for the track.
pub fn fixed_block_rows(compact: bool, style: BorderStyle) -> u16 {
    let boxed = style.boxed();
    let blocks: u16 = if compact { 2 } else { 3 };
    let header = match (compact, boxed) {
        (true, _) => 0,
        (false, true) => 4,
        (false, false) => 2,
    };
    let tabs_and_progress = if boxed { 6 } else { 2 };
    let rules = if style == BorderStyle::Lines { blocks } else { 0 };
    let np_row = u16::from(compact && style == BorderStyle::None);
    header + tabs_and_progress + rules + np_row
}

pub fn block_gaps(compact: bool) -> u16 {
    if compact {
        2
    } else {
        3
    }
}

/// The largest gap up to `block_gap` that leaves the content six rows.
pub fn effective_block_gap(height: u16, block_gap: u16, fixed: u16, gaps: u16) -> u16 {
    let room = height.saturating_sub(fixed + 6) / gaps.max(1);
    block_gap.min(room)
}
