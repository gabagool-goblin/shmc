//! The palette and its text helpers; the rest of the UI gets colours only
//! through accessors. A `RwLock` so the config screen can preview colours.

use crate::config::ThemeConfig;
use ratatui::style::{Color, Modifier, Style};
use std::sync::RwLock;

mod look;
mod styles;
mod text;

pub use look::*;
pub use styles::*;
pub use text::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Interaction: the cursor, the active tab, the filled progress bar, icons.
    pub accent: Color,
    /// Text drawn on an accent background.
    pub on_accent: Color,
    /// Default content.
    pub text: Color,
    /// Dimmed content and the inactive tab.
    pub dim: Color,
    /// Emphasis: Help keys, the header artist, filter matches.
    pub secondary: Color,
    pub error: Color,
    /// Pane and box outlines.
    pub border: Color,
    /// The cursor of a pane that does not have keyboard focus.
    pub highlight: Color,
    /// The visualizer ramp: bottom, middle, top.
    pub viz_bottom: Color,
    pub viz_mid: Color,
    pub viz_top: Color,
    /// `None` is the terminal's own background.
    pub background: Option<Color>,
}

pub const DEFAULT: Theme = Theme {
    accent: Color::Rgb(0x7a, 0xa2, 0xf7),
    on_accent: Color::Rgb(0x16, 0x1e, 0x2e),
    text: Color::Rgb(0xc0, 0xca, 0xf5),
    dim: Color::Rgb(0x56, 0x5f, 0x89),
    secondary: Color::Rgb(0xe0, 0xaf, 0x68),
    error: Color::Rgb(0xf7, 0x76, 0x8e),
    border: Color::Rgb(0x56, 0x5f, 0x89),
    highlight: Color::Rgb(0x41, 0x48, 0x68),
    viz_bottom: Color::Rgb(0xff, 0x2d, 0x78),
    viz_mid: Color::Rgb(0xb0, 0x80, 0xff),
    viz_top: Color::Rgb(0x22, 0xc0, 0xff),
    background: None,
};

impl Default for Theme {
    fn default() -> Self {
        DEFAULT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appearance {
    pub theme: Theme,
    pub look: Look,
}

#[cfg(not(test))]
static LOOK: RwLock<Look> = RwLock::new(Look::DEFAULT);

// Per thread in unit tests so glyphs do not leak between tests.
#[cfg(test)]
thread_local! {
    static LOOK: std::cell::Cell<Look> = const { std::cell::Cell::new(Look::DEFAULT) };
}

pub fn look() -> Look {
    #[cfg(test)]
    {
        LOOK.get()
    }
    #[cfg(not(test))]
    {
        *LOOK.read().expect("look lock")
    }
}

pub fn set_look(look: Look) {
    #[cfg(test)]
    LOOK.set(look);
    #[cfg(not(test))]
    {
        *LOOK.write().expect("look lock") = look;
    }
}

/// `ascii` is `ui.icons = "ascii"`.
pub fn set_appearance(appearance: Appearance, ascii: bool) {
    set_theme(appearance.theme);
    set_look(if ascii { appearance.look.for_ascii() } else { appearance.look });
}

pub fn spacing() -> Spacing {
    look().spacing
}

pub fn symbols() -> Symbols {
    look().symbols
}

pub fn ellipsis() -> char {
    symbols().ellipsis
}

static THEME: RwLock<Theme> = RwLock::new(DEFAULT);

pub fn theme() -> Theme {
    *THEME.read().expect("theme lock")
}

pub fn set_theme(theme: Theme) {
    *THEME.write().expect("theme lock") = theme;
}

/// Held by a test that sets the palette or checks a colour; survives poisoning.
#[cfg(test)]
pub(crate) fn palette_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The chosen theme without overrides; an unknown name is the default, and a problem.
pub fn base_appearance(cfg: &ThemeConfig) -> (Appearance, Vec<String>) {
    let (found, mut problems) = crate::ui::themes::resolve_base(&cfg.name, cfg.dir.as_deref());
    match found {
        Some(appearance) => (appearance, problems),
        None => {
            problems.push(format!(
                "theme.name = {:?} is not a known theme; using the default",
                cfg.name
            ));
            (Appearance::default(), problems)
        }
    }
}

/// The chosen theme with `[theme]` overrides; a bad one is the theme's, and a problem.
pub fn appearance_from_config(cfg: &ThemeConfig) -> (Appearance, Vec<String>) {
    let (base, problems) = base_appearance(cfg);
    let (theme, more) = with_overrides(base.theme, cfg);
    let (look, most) = look_with_overrides(base.look, cfg);
    (Appearance { theme, look }, [problems, more, most].concat())
}

pub fn from_config(cfg: &ThemeConfig) -> (Theme, Vec<String>) {
    let (appearance, problems) = appearance_from_config(cfg);
    (appearance.theme, problems)
}

/// The picker uses it to preview a theme under the user's own colours.
pub fn with_overrides(base: Theme, cfg: &ThemeConfig) -> (Theme, Vec<String>) {
    let mut theme = base;
    let mut problems = Vec::new();
    for role in ThemeConfig::ROLES {
        let Some(value) = cfg.colour(role) else {
            continue;
        };
        if !set_role(&mut theme, role, value) {
            problems.push(format!(
                "theme.{role} = {value:?} is not a #rrggbb colour; using the theme's"
            ));
        }
    }
    (theme, problems)
}

/// A value that does not fit is the theme's; the problem names the key, never the value.
pub fn look_with_overrides(base: Look, cfg: &ThemeConfig) -> (Look, Vec<String>) {
    let mut look = base;
    let mut problems = Vec::new();
    for key in ThemeConfig::SPACING {
        if let Some(value) = cfg.spacing(key) {
            if !set_spacing(&mut look, key, value) {
                problems.push(format!(
                    "theme.{key} must be a whole number from 0 to {}; using the theme's",
                    Spacing::MAX
                ));
            }
        }
    }
    for key in ThemeConfig::SPACING_TEXT {
        if let Some(text) = cfg.symbol(key) {
            if !set_spacing_text(&mut look, key, text) {
                problems.push(format!("theme.{key} {}; using the theme's", spacing_text_rule(key)));
            }
        }
    }
    for key in ThemeConfig::SYMBOLS {
        if let Some(text) = cfg.symbol(key) {
            if !set_symbol(&mut look, key, text) {
                problems.push(format!("theme.{key} {}; using the theme's", symbol_rule(key)));
            }
        }
    }
    (look, problems)
}

/// The eleven always-set colours; `background` is optional and not reached here.
pub(crate) fn role_slot<'a>(theme: &'a mut Theme, role: &str) -> Option<&'a mut Color> {
    Some(match role {
        "accent" => &mut theme.accent,
        "on_accent" => &mut theme.on_accent,
        "text" => &mut theme.text,
        "dim" => &mut theme.dim,
        "secondary" => &mut theme.secondary,
        "error" => &mut theme.error,
        "border" => &mut theme.border,
        "highlight" => &mut theme.highlight,
        "viz_bottom" => &mut theme.viz_bottom,
        "viz_mid" => &mut theme.viz_mid,
        "viz_top" => &mut theme.viz_top,
        _ => return None,
    })
}

/// `#rrggbb`, or `none` for `background`; false, theme untouched, when it does not fit.
pub(crate) fn set_role(theme: &mut Theme, role: &str, value: &str) -> bool {
    if role == "background" {
        if value.trim().eq_ignore_ascii_case("none") {
            theme.background = None;
            return true;
        }
        return match parse_hex(value) {
            Some(colour) => {
                theme.background = Some(colour);
                true
            }
            None => false,
        };
    }
    match (parse_hex(value), role_slot(theme, role)) {
        (Some(colour), Some(slot)) => {
            *slot = colour;
            true
        }
        _ => false,
    }
}

/// `None` for no such role and for an unset `background`.
pub fn role_colour(theme: &Theme, role: &str) -> Option<Color> {
    if role == "background" {
        return theme.background;
    }
    let mut copy = *theme;
    role_slot(&mut copy, role).map(|c| *c)
}

/// `#rrggbb`, or `none` for no background.
pub fn role_text(theme: &Theme, role: &str) -> Option<String> {
    match role {
        "background" => Some(theme.background.map_or_else(|| "none".into(), hex)),
        _ => role_colour(theme, role).map(hex),
    }
}

pub fn hex(colour: Color) -> String {
    match colour {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        other => other.to_string(),
    }
}

/// First in a frame; sets only `bg`, so a widget's own bg and the cover stay.
pub fn paint_background(buf: &mut ratatui::buffer::Buffer, area: ratatui::layout::Rect) {
    if let Some(bg) = theme().background {
        buf.set_style(area, Style::default().bg(bg));
    }
}

pub fn accent() -> Style {
    styled(Element::Accent, Style::default().fg(theme().accent))
}

pub fn accent_color() -> Color {
    theme().accent
}

pub fn on_accent() -> Style {
    Style::default().fg(theme().on_accent).add_modifier(Modifier::BOLD)
}

fn styled(element: Element, base: Style) -> Style {
    match look().styles.get(element) {
        Some(patch) => patch.apply(base, &theme()),
        None => base,
    }
}

pub fn secondary() -> Style {
    styled(Element::Secondary, Style::default().fg(theme().secondary))
}

pub fn text() -> Style {
    styled(Element::Text, Style::default().fg(theme().text))
}

pub fn dim() -> Style {
    styled(Element::Dim, Style::default().fg(theme().dim))
}

pub fn border() -> Style {
    styled(Element::Border, Style::default().fg(theme().border))
}

pub fn current() -> Style {
    styled(Element::Current, current_base())
}

fn current_base() -> Style {
    Style::default().fg(theme().on_accent).bg(theme().accent).add_modifier(Modifier::BOLD)
}

pub fn current_unfocused() -> Style {
    styled(Element::CurrentUnfocused, Style::default().fg(theme().text).bg(theme().highlight))
}

pub fn tab_active() -> Style {
    styled(Element::TabActive, current_base())
}

pub fn tab_inactive() -> Style {
    styled(Element::TabInactive, Style::default().fg(theme().text))
}

pub fn progress_fill() -> Style {
    styled(Element::ProgressFill, Style::default().fg(theme().accent))
}

/// The colour of a part drawn without a glyph: a theme's `bg` counts when it sets no `fg`.
pub fn progress_solid(element: Element, style: Style) -> Color {
    let sets_fg = look().styles.get(element).is_some_and(|patch| patch.fg.is_some());
    let bg = style.bg.filter(|_| !sets_fg);
    bg.or(style.fg).unwrap_or(Color::Reset)
}

/// A solid track defaults to the border colour, a glyph track to the dim one.
pub fn progress_track(solid: bool) -> Style {
    let base =
        if solid { border().fg.unwrap_or(theme().border) } else { dim().fg.unwrap_or(theme().dim) };
    styled(Element::ProgressTrack, Style::default().fg(base))
}

pub fn error() -> Style {
    styled(Element::Error, Style::default().fg(theme().error))
}

pub fn warn() -> Style {
    styled(Element::Warn, Style::default().fg(theme().secondary))
}

/// The leading `#` is optional.
pub fn parse_hex(value: &str) -> Option<Color> {
    let hex = value.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

/// By absolute row, so only tall bars reach the top colour.
pub fn viz_color(t_from_bottom: f32) -> Color {
    let t = t_from_bottom.clamp(0.0, 1.0);
    let palette = theme();
    let (from, to, f) = if t <= 0.5 {
        (palette.viz_bottom, palette.viz_mid, t / 0.5)
    } else {
        (palette.viz_mid, palette.viz_top, (t - 0.5) / 0.5)
    };
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f).round() as u8;
    let (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) = (from, to) else {
        return to;
    };
    Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsize_ascii() {
        assert_eq!(ellipsize("hello", 10), "hello");
        assert_eq!(ellipsize("hello", 5), "hello");
        assert_eq!(ellipsize("hello", 4), "hel…");
        assert_eq!(ellipsize("hello", 1), "…");
        assert_eq!(ellipsize("hello", 0), "");
    }

    #[test]
    fn ellipsize_cjk_counts_double() {
        // デスロウ is 4 wide chars = 8 columns
        assert_eq!(ellipsize("デスロウ", 8), "デスロウ");
        assert_eq!(ellipsize("デスロウ", 5), "デス…");
        assert_eq!(ellipsize("デスロウx", 6), "デス…");
    }

    #[test]
    fn format_time_units() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(42.0), "0:42");
        assert_eq!(format_time(257.0), "4:17");
        assert_eq!(format_time(3599.0), "59:59");
        assert_eq!(format_time(3600.0), "1:00:00");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(-1.0), "--:--");
        assert_eq!(format_time(f64::NAN), "--:--");
    }

    #[test]
    fn str_width_handles_emoji_and_vs16() {
        assert_eq!(str_width("abc"), 3);
        assert_eq!(str_width("デス"), 4);
        assert_eq!(str_width("\u{263a}\u{fe0f}"), 2);
        assert_eq!(str_width("\u{263a}"), 1);
        assert_eq!(str_width("a\u{263a}\u{fe0f}b"), 4);
    }

    #[test]
    fn ellipsize_emoji_keeps_vs16_attached() {
        // 3 columns: "😀" (2) + ellipsis (1)
        assert_eq!(ellipsize("😀abc", 3), "😀…");
        assert_eq!(ellipsize("\u{263a}\u{fe0f}xy", 3), "\u{263a}\u{fe0f}…");
    }

    #[test]
    fn row_number_width_grows_9_10_100() {
        assert_eq!(digits(0), 1);
        assert_eq!(digits(9), 1);
        assert_eq!(digits(10), 2);
        assert_eq!(digits(99), 2);
        assert_eq!(digits(100), 3);
    }

    /// Run `f` under another palette; the caller holds `palette_test_lock()`.
    fn with_palette<T>(palette: Theme, f: impl FnOnce() -> T) -> T {
        let previous = theme();
        set_theme(palette);
        let out = f();
        set_theme(previous);
        out
    }

    #[test]
    fn override_beats_preset() {
        let mocha = crate::ui::themes::preset("catppuccin-mocha").unwrap().theme;
        let cfg = ThemeConfig {
            name: "catppuccin-mocha".into(),
            accent: Some("#123456".into()),
            text: Some("#12345".into()),
            ..ThemeConfig::default()
        };
        let (theme, problems) = from_config(&cfg);
        assert_eq!(theme.accent, Color::Rgb(0x12, 0x34, 0x56));
        // A typo falls back to the theme's colour, not the default's.
        assert_eq!(theme.text, mocha.text);
        assert_eq!(theme.secondary, mocha.secondary);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("theme.text"), "{problems:?}");

        let cfg = ThemeConfig { name: "nope".into(), ..ThemeConfig::default() };
        let (theme, problems) = from_config(&cfg);
        assert_eq!(theme, DEFAULT);
        assert!(problems[0].contains("theme.name"), "{problems:?}");
    }

    #[test]
    fn background_none_clears_override() {
        let nord = crate::ui::themes::preset("nord").unwrap().theme;
        let with = |name: &str, bg: Option<&str>| {
            from_config(&ThemeConfig {
                name: name.into(),
                background: bg.map(Into::into),
                ..ThemeConfig::default()
            })
        };
        assert_eq!(with("default", None).0.background, None, "the default has none");
        assert_eq!(with("nord", None).0.background, nord.background, "the theme's");
        let (t, problems) = with("nord", Some("#010203"));
        assert_eq!(t.background, Some(Color::Rgb(1, 2, 3)), "an override beats the theme");
        assert!(problems.is_empty(), "{problems:?}");
        let (t, problems) = with("nord", Some("none"));
        assert_eq!(t.background, None, "none clears the preset's");
        assert!(problems.is_empty(), "{problems:?}");
        let (t, problems) = with("nord", Some("mauve"));
        assert_eq!(t.background, nord.background, "a bad one is the theme's");
        assert!(problems.len() == 1 && problems[0].contains("theme.background"), "{problems:?}");
    }

    #[test]
    fn visualizer_ramp_runs_bottom_to_top() {
        let _palette = palette_test_lock();
        with_palette(DEFAULT, || {
            assert_eq!(viz_color(0.0), DEFAULT.viz_bottom);
            assert_eq!(viz_color(0.5), DEFAULT.viz_mid);
            assert_eq!(viz_color(1.0), DEFAULT.viz_top);
            let quarter = viz_color(0.25);
            assert_ne!(quarter, DEFAULT.viz_bottom);
            assert_ne!(quarter, DEFAULT.viz_mid);
            // 0.15 is 30% of the way from the bottom colour to the middle one.
            assert_eq!(viz_color(0.15), Color::Rgb(0xe7, 0x46, 0xa1));
        });
    }

    #[test]
    fn colour_parses_with_or_without_hash() {
        assert_eq!(parse_hex("#7aa2f7"), Some(Color::Rgb(0x7a, 0xa2, 0xf7)));
        assert_eq!(parse_hex("7aa2f7"), Some(Color::Rgb(0x7a, 0xa2, 0xf7)));
        assert_eq!(parse_hex("  #7aa2f7 "), Some(Color::Rgb(0x7a, 0xa2, 0xf7)));
        assert_eq!(parse_hex("##7aa2f7"), None);
        assert_eq!(parse_hex("#7aa2f"), None);
        assert_eq!(parse_hex("#zzzzzz"), None);
        assert_eq!(parse_hex(""), None);
    }

    /// Run `f` under another look; the caller holds `palette_test_lock()`.
    fn with_look<T>(look: Look, f: impl FnOnce() -> T) -> T {
        let previous = self::look();
        set_look(look);
        let out = f();
        set_look(previous);
        out
    }

    /// By display width, not length.
    #[test]
    fn symbol_lengths_are_checked() {
        for good in ["x", "…", "▶", "█", " ", "·"] {
            assert!(parse_glyph(good).is_some(), "{good:?}");
        }
        for bad in
            ["", "ab", "界", "😀", "\t", "\u{1b}", "\u{200b}", "e\u{301}", "\u{263a}\u{fe0f}"]
        {
            assert!(parse_glyph(bad).is_none(), "{bad:?}");
        }
        assert_eq!(parse_ramp("▁▂▃▄▅▆▇█"), Some(EIGHTHS));
        assert!(parse_ramp("▁▂▃▄▅▆▇").is_none(), "seven");
        assert!(parse_ramp("▁▂▃▄▅▆▇██").is_none(), "nine");
        assert!(parse_ramp("▁▂▃▄▅▆▇界").is_none(), "one wide glyph spoils it");
        assert_eq!(parse_meter("▁▂▃▄▅▆▇█"), Some(Meter::Ramp(EIGHTHS)));
        assert_eq!(parse_meter("■·"), Some(Meter::Pair('■', '·')));
        for bad in ["", "■", "■··", "■界", "abcdefg"] {
            assert!(parse_meter(bad).is_none(), "{bad:?}");
        }
        let mut look = Look::DEFAULT;
        assert!(!set_symbol(&mut look, "visualizer", "■·"));
        assert!(!set_symbol(&mut look, "ellipsis", "界"));
        assert_eq!(look, Look::DEFAULT, "a refused value changes nothing");
    }

    #[test]
    fn ellipsize_uses_active_glyph() {
        let _palette = palette_test_lock();
        let mut look = Look::DEFAULT;
        assert!(set_symbol(&mut look, "ellipsis", "~"));
        with_look(look, || {
            assert_eq!(ellipsize("hello", 4), "hel~");
            assert_eq!(ellipsize("hello", 1), "~");
            assert_eq!(ellipsize("デスロウx", 6), "デス~", "wide text still counts two");
        });
        assert_eq!(ellipsize("hello", 4), "hel…", "the default is back");
    }

    /// `solid` beats a theme's glyph, from the config and from a theme file.
    #[test]
    fn solid_overrides_a_themes_progress_glyph() {
        let mut base = Look::DEFAULT;
        for key in ["progress_filled", "progress_empty", "progress_head"] {
            assert!(set_symbol(&mut base, key, "#"));
        }
        let cfg = ThemeConfig {
            progress_empty: Some("solid".into()),
            progress_head: Some("solid".into()),
            ..ThemeConfig::default()
        };
        let (look, problems) = look_with_overrides(base, &cfg);
        assert!(problems.is_empty(), "{problems:?}");
        let s = look.symbols;
        assert_eq!((s.progress_filled, s.progress_empty, s.progress_head), (Some('#'), None, None));
        assert_eq!(look_text(&look, "progress_head").as_deref(), Some("solid"));

        let mut file = Look::DEFAULT;
        assert!(set_symbol(&mut file, "progress_filled", "solid"), "a theme file may say it too");
        assert!(!set_symbol(&mut file, "ellipsis", "solid"), "only the progress glyphs take it");
    }

    /// A preset sets all five slots; a glyph set after it replaces its part only.
    #[test]
    fn part_after_preset_wins() {
        for (name, glyphs) in PROGRESS_PRESETS {
            let mut look = Look::DEFAULT;
            assert!(set_symbol(&mut look, "progress_bar", name), "{name}");
            assert_eq!(look.symbols.progress(), *glyphs, "{name}");
            assert_eq!(look_text(&look, "progress_bar").as_deref(), Some(*name));
            for c in glyphs.iter().flatten() {
                assert!(parse_glyph(&c.to_string()).is_some(), "{name}: {c:?} is not one column");
            }
            if *name != "solid" {
                assert!(!set_symbol(&mut look, "progress_head", name), "{name}");
            }
        }
        let rounded = PROGRESS_PRESETS.iter().find(|(n, _)| *n == "rounded").unwrap().1;
        assert_eq!(rounded, [None, None, None, Some('\u{e0b6}'), Some('\u{e0b4}')]);
        let mut look = Look::DEFAULT;
        for bad in ["", "=", "━", "Line", "line "] {
            assert!(!set_symbol(&mut look, "progress_bar", bad), "{bad:?}");
        }
        assert_eq!(look, Look::DEFAULT, "a refused value changes nothing");

        let cfg = ThemeConfig {
            progress_head: Some("solid".into()),
            progress_end: Some("]".into()),
            progress_bar: Some("dot".into()),
            ..ThemeConfig::default()
        };
        let (look, problems) = look_with_overrides(Look::DEFAULT, &cfg);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(look.symbols.progress(), [Some('━'), Some('─'), None, None, Some(']')]);
        assert_eq!(look_text(&look, "progress_bar").as_deref(), Some("custom"));
    }

    /// `ui.icons = "ascii"`: a preset with a glyph that is not ASCII is solid.
    #[test]
    fn ascii_mode_makes_progress_presets_solid() {
        for (name, glyphs) in PROGRESS_PRESETS {
            let mut look = Look::DEFAULT;
            assert!(set_symbol(&mut look, "progress_bar", name));
            let want =
                if glyphs.iter().flatten().all(char::is_ascii) { *glyphs } else { [None; 5] };
            assert_eq!(look.for_ascii().symbols.progress(), want, "{name}");
        }
    }

    /// `ui.icons = "ascii"`: a theme's non-ASCII symbols give way to the defaults.
    #[test]
    fn ascii_mode_drops_only_non_ascii_symbols() {
        let _palette = palette_test_lock();
        let mut look = Look::DEFAULT;
        for (key, value) in [
            ("ellipsis", "~"),
            ("scroll_up", "↑"),
            ("progress_filled", "#"),
            ("progress_empty", "░"),
            ("volume_meter", "[]"),
            ("visualizer", "12345678"),
        ] {
            assert!(set_symbol(&mut look, key, value), "{key}");
        }
        let kept = look.for_ascii().symbols;
        assert_eq!(kept.ellipsis, '~');
        assert_eq!(kept.scroll_up, Symbols::DEFAULT.scroll_up, "↑ is not ASCII");
        assert_eq!(kept.progress_filled, Some('#'));
        assert_eq!(kept.progress_empty, None, "░ is not ASCII");
        assert_eq!(kept.volume_meter, Meter::Pair('[', ']'));
        assert_eq!(kept.visualizer, ['1', '2', '3', '4', '5', '6', '7', '8']);

        let before = (theme(), self::look());
        set_appearance(Appearance { theme: DEFAULT, look }, true);
        assert_eq!(symbols().scroll_up, Symbols::DEFAULT.scroll_up);
        assert_eq!(ellipsis(), '~');
        set_appearance(Appearance { theme: DEFAULT, look }, false);
        assert_eq!(symbols().scroll_up, '↑');
        set_theme(before.0);
        set_look(before.1);
    }

    /// Override beats theme beats default; a bad value is the theme's, named by key.
    #[test]
    fn override_beats_theme_beats_default() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("mine.toml"),
            "[spacing]\nblock_gap = 2\ninset = 3\n[symbols]\nellipsis = \"~\"\nscroll_up = \"^\"\n",
        )
        .unwrap();
        let mut cfg = ThemeConfig {
            name: "mine".into(),
            dir: Some(tmp.path().to_path_buf()),
            inset: Some(0),
            scroll_up: Some("A".into()),
            ..ThemeConfig::default()
        };
        let (appearance, problems) = appearance_from_config(&cfg);
        assert!(problems.is_empty(), "{problems:?}");
        let look = appearance.look;
        assert_eq!(
            look.spacing,
            Spacing { block_gap: 2, inset: 0, ..Spacing::DEFAULT },
            "inset: override; gap: theme"
        );
        assert_eq!(look.symbols.scroll_up, 'A', "override over the theme's ^");
        assert_eq!(look.symbols.ellipsis, '~', "the theme's");
        assert_eq!(look.symbols.scroll_down, Symbols::DEFAULT.scroll_down, "the default");

        cfg.block_gap = Some(7);
        cfg.scroll_up = Some("SECRET界".into());
        let (appearance, problems) = appearance_from_config(&cfg);
        assert_eq!(appearance.look.spacing.block_gap, 2, "a bad override is the theme's");
        assert_eq!(appearance.look.symbols.scroll_up, '^');
        let text = problems.join("\n");
        assert!(text.contains("theme.block_gap") && text.contains("theme.scroll_up"), "{text}");
        assert!(!text.contains("SECRET") && !text.contains('7'), "keys only: {text}");
    }

    /// Matched without case; a bad word is named by key and leaves the theme's.
    #[test]
    fn bad_border_word_is_named() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("mine.toml"), "[spacing]\nborders = \"rounded\"\n").unwrap();
        let mut cfg = ThemeConfig {
            name: "mine".into(),
            dir: Some(tmp.path().to_path_buf()),
            ..ThemeConfig::default()
        };
        let (appearance, problems) = appearance_from_config(&cfg);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(appearance.look.spacing.borders, BorderStyle::Rounded, "the theme's");

        cfg.borders = Some("LINES".into());
        assert_eq!(
            appearance_from_config(&cfg).0.look.spacing.borders,
            BorderStyle::Lines,
            "override over theme"
        );

        cfg.borders = Some("SECRETframes".into());
        let (appearance, problems) = appearance_from_config(&cfg);
        assert_eq!(
            appearance.look.spacing.borders,
            BorderStyle::Rounded,
            "a bad override is the theme's"
        );
        let text = problems.join("\n");
        assert!(text.contains("theme.borders") && !text.contains("SECRET"), "{text}");
    }

    #[test]
    fn block_gap_yields_before_content_loses_rows() {
        // 10 rows are header, tab bar and progress; the content keeps 6.
        for (height, set, got) in [
            (30, 3, 3),
            (25, 3, 3),
            (24, 3, 2),
            (19, 3, 1),
            (18, 3, 0),
            (10, 3, 0),
            (60, 1, 1),
            (30, 0, 0),
        ] {
            assert_eq!(effective_block_gap(height, set, 10, 3), got, "{height} rows, gap {set}");
            let used = 10 + 3 * got;
            assert!(height < 16 || height - used >= 6, "{height}");
        }
    }

    #[test]
    fn fixed_rows_follow_header_and_borders() {
        let rows = |compact, style| fixed_block_rows(compact, style);
        let got = [
            BorderStyle::Box,
            BorderStyle::Rounded,
            BorderStyle::Double,
            BorderStyle::Lines,
            BorderStyle::None,
        ]
        .map(|s| (rows(false, s), rows(true, s)));
        assert_eq!(got, [(10, 6), (10, 6), (10, 6), (7, 4), (4, 3)]);
        assert_eq!(
            effective_block_gap(20, 3, 4, 3),
            3,
            "a borderless layout has room for more gap"
        );
    }

    #[test]
    fn preset_names_map_to_glyphs() {
        let meter = |text: &str| parse_meter(text);
        assert_eq!(meter("blocks"), Some(Meter::Ramp(EIGHTHS)));
        assert_eq!(meter("squares"), Some(Meter::Pair('■', '·')));
        assert_eq!(meter("outline"), Some(Meter::Pair('■', '□')));
        assert_eq!(meter("plain"), Some(Meter::Pair('#', '-')));
        assert_eq!(parse_visualizer("blocks"), Some(EIGHTHS));
        assert_eq!(parse_visualizer("ascii"), Some(['_', '.', '-', '=', '+', '*', '#', '@']));
        assert_eq!(meter("■·"), Some(Meter::Pair('■', '·')));
        assert_eq!(meter("12345678"), Some(Meter::Ramp(['1', '2', '3', '4', '5', '6', '7', '8'])));
        assert_eq!(parse_visualizer("12345678").map(|r| r[7]), Some('8'));
        assert!(meter("square").is_none() && parse_visualizer("Ascii").is_none(), "no near misses");
        for (name, m) in METER_PRESETS {
            let glyphs: Vec<char> = match m {
                Meter::Ramp(r) => r.to_vec(),
                Meter::Pair(a, b) => vec![*a, *b],
            };
            assert!(glyphs.iter().all(|c| parse_glyph(&c.to_string()).is_some()), "{name}");
        }
        for (name, r) in VISUALIZER_PRESETS {
            assert!(r.iter().all(|c| parse_glyph(&c.to_string()).is_some()), "{name}");
        }
        let mut look = Look::DEFAULT;
        assert_eq!(look_text(&look, "volume_meter").as_deref(), Some("blocks"));
        assert!(set_symbol(&mut look, "volume_meter", "■·"));
        assert_eq!(look_text(&look, "volume_meter").as_deref(), Some("squares"));
        assert!(set_symbol(&mut look, "volume_meter", "<>"));
        assert_eq!(look_text(&look, "volume_meter").as_deref(), Some("<>"));
    }

    /// A preset name is neither a valid literal nor the length of one.
    #[test]
    fn preset_names_never_read_as_glyphs() {
        let names =
            METER_PRESETS.iter().map(|(n, _)| *n).chain(VISUALIZER_PRESETS.iter().map(|(n, _)| *n));
        for name in names {
            let n = name.chars().count();
            assert!(n != 2 && n != 8, "{name} is the length of a literal");
            assert!(parse_ramp(name).is_none(), "{name}");
            let mut chars = name.chars();
            let pair = chars.next().zip(chars.next()).filter(|_| n == 2);
            assert!(pair.is_none(), "{name}");
        }
    }

    /// `ui.icons = "ascii"` treats a preset like its glyphs.
    #[test]
    fn ascii_mode_replaces_non_ascii_presets_only() {
        let looked = |meter: &str, viz: &str| {
            let mut look = Look::DEFAULT;
            assert!(set_symbol(&mut look, "volume_meter", meter));
            assert!(set_symbol(&mut look, "visualizer", viz));
            look.for_ascii().symbols
        };
        for meter in ["squares", "outline"] {
            assert_eq!(
                looked(meter, "ascii").volume_meter,
                Symbols::DEFAULT.volume_meter,
                "{meter}"
            );
        }
        let kept = looked("plain", "ascii");
        assert_eq!(kept.volume_meter, Meter::Pair('#', '-'));
        assert_eq!(kept.visualizer, VISUALIZER_PRESETS[1].1);
        assert_eq!(looked("blocks", "blocks").visualizer, EIGHTHS);
    }

    fn patch(
        fg: Option<ColorRef>,
        bg: Option<ColorRef>,
        add: Modifier,
        remove: Modifier,
    ) -> StylePatch {
        StylePatch { fg, bg, add, remove }
    }

    fn styles_of(element: Element, p: StylePatch) -> Look {
        let mut look = Look::DEFAULT;
        look.styles.set(element, p);
        look
    }

    /// A patch changes only the fields it lists; roles are read at call time.
    #[test]
    fn style_patch_changes_only_listed_fields() {
        let _palette = palette_test_lock();
        let before = theme();
        set_theme(DEFAULT);
        let shipped = current();
        assert_eq!(shipped.bg, Some(DEFAULT.accent));
        assert_eq!(shipped.fg, Some(DEFAULT.on_accent));
        assert!(shipped.add_modifier.contains(Modifier::BOLD));
        let none = Modifier::empty();

        let italic = with_look(
            styles_of(Element::Current, patch(None, None, Modifier::ITALIC, none)),
            current,
        );
        assert_eq!((italic.fg, italic.bg), (shipped.fg, shipped.bg), "colours stay");
        assert!(
            italic.add_modifier.contains(Modifier::BOLD | Modifier::ITALIC),
            "bold stays, italic added"
        );

        let unbold = with_look(
            styles_of(Element::Current, patch(None, None, none, Modifier::BOLD)),
            current,
        );
        assert!(
            !unbold.add_modifier.contains(Modifier::BOLD)
                && unbold.sub_modifier.contains(Modifier::BOLD)
        );
        assert_eq!((unbold.fg, unbold.bg), (shipped.fg, shipped.bg));

        let secondary_fg = patch(Some(ColorRef::Role(Role::Secondary)), None, none, none);
        let recoloured = with_look(styles_of(Element::Current, secondary_fg), current);
        assert_eq!(recoloured.fg, Some(DEFAULT.secondary));
        assert_eq!(recoloured.bg, shipped.bg, "only the foreground");
        assert_eq!(recoloured.add_modifier, shipped.add_modifier);

        let other = Theme { secondary: Color::Rgb(1, 2, 3), ..DEFAULT };
        let fixed = patch(Some(ColorRef::Rgb(9, 9, 9)), None, none, none);
        with_look(styles_of(Element::Current, secondary_fg), || {
            set_theme(other);
            assert_eq!(
                current().fg,
                Some(Color::Rgb(1, 2, 3)),
                "a role follows the palette now in force"
            );
        });
        with_look(styles_of(Element::Current, fixed), || {
            assert_eq!(current().fg, Some(Color::Rgb(9, 9, 9)), "#rrggbb is fixed");
            assert_eq!(tab_active(), current_base(), "tab_active is its own element");
            assert_eq!(dim(), Style::default().fg(other.dim), "an unlisted element is today's");
        });
        set_theme(before);
    }
}
