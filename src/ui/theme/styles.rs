//! The `[styles]` of a theme file: colours and modifiers per element.

use super::{parse_hex, Theme};
use ratatui::style::{Color, Modifier, Style};

/// What a style's `fg` and `bg` may point at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Accent,
    OnAccent,
    Text,
    Dim,
    Secondary,
    Error,
    Border,
    Highlight,
    VizBottom,
    VizMid,
    VizTop,
    Background,
}

impl Role {
    pub const ALL: [(&'static str, Role); 12] = [
        ("accent", Role::Accent),
        ("on_accent", Role::OnAccent),
        ("text", Role::Text),
        ("dim", Role::Dim),
        ("secondary", Role::Secondary),
        ("error", Role::Error),
        ("border", Role::Border),
        ("highlight", Role::Highlight),
        ("viz_bottom", Role::VizBottom),
        ("viz_mid", Role::VizMid),
        ("viz_top", Role::VizTop),
        ("background", Role::Background),
    ];

    fn name(self) -> &'static str {
        Role::ALL.iter().find(|(_, r)| *r == self).map_or("", |(n, _)| n)
    }

    fn colour(self, theme: &Theme) -> Color {
        match self {
            Role::Accent => theme.accent,
            Role::OnAccent => theme.on_accent,
            Role::Text => theme.text,
            Role::Dim => theme.dim,
            Role::Secondary => theme.secondary,
            Role::Error => theme.error,
            Role::Border => theme.border,
            Role::Highlight => theme.highlight,
            Role::VizBottom => theme.viz_bottom,
            Role::VizMid => theme.viz_mid,
            Role::VizTop => theme.viz_top,
            Role::Background => theme.background.unwrap_or(Color::Reset),
        }
    }
}

/// Looked up each time a style is built, so it follows overrides and the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorRef {
    Role(Role),
    Rgb(u8, u8, u8),
}

impl ColorRef {
    pub fn parse(text: &str) -> Option<ColorRef> {
        if let Some((_, role)) = Role::ALL.iter().find(|(n, _)| *n == text.trim()) {
            return Some(ColorRef::Role(*role));
        }
        match parse_hex(text)? {
            Color::Rgb(r, g, b) => Some(ColorRef::Rgb(r, g, b)),
            _ => None,
        }
    }

    fn resolve(self, theme: &Theme) -> Color {
        match self {
            ColorRef::Role(role) => role.colour(theme),
            ColorRef::Rgb(r, g, b) => Color::Rgb(r, g, b),
        }
    }

    fn text(self) -> String {
        match self {
            ColorRef::Role(role) => role.name().to_string(),
            ColorRef::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Element {
    Accent,
    Secondary,
    Text,
    Dim,
    Error,
    Warn,
    Border,
    Current,
    CurrentUnfocused,
    TabActive,
    TabInactive,
    ProgressFill,
    ProgressTrack,
}

impl Element {
    /// In export order. `tab_active` does not follow `current`, nor `warn` `secondary`.
    pub const ALL: [(&'static str, Element); 13] = [
        ("accent", Element::Accent),
        ("secondary", Element::Secondary),
        ("text", Element::Text),
        ("dim", Element::Dim),
        ("error", Element::Error),
        ("warn", Element::Warn),
        ("border", Element::Border),
        ("current", Element::Current),
        ("current_unfocused", Element::CurrentUnfocused),
        ("tab_active", Element::TabActive),
        ("tab_inactive", Element::TabInactive),
        ("progress_fill", Element::ProgressFill),
        ("progress_track", Element::ProgressTrack),
    ];
}

const MODIFIERS: [(&str, Modifier); 5] = [
    ("bold", Modifier::BOLD),
    ("italic", Modifier::ITALIC),
    ("underline", Modifier::UNDERLINED),
    ("reversed", Modifier::REVERSED),
    ("dim", Modifier::DIM),
];

/// Only the fields a theme lists, over the element's default style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StylePatch {
    pub fg: Option<ColorRef>,
    pub bg: Option<ColorRef>,
    pub add: Modifier,
    pub remove: Modifier,
}

impl StylePatch {
    fn is_empty(&self) -> bool {
        self.fg.is_none() && self.bg.is_none() && self.add.is_empty() && self.remove.is_empty()
    }

    pub(super) fn apply(&self, mut style: Style, theme: &Theme) -> Style {
        if let Some(c) = self.fg {
            style = style.fg(c.resolve(theme));
        }
        if let Some(c) = self.bg {
            style = style.bg(c.resolve(theme));
        }
        style.add_modifier(self.add).remove_modifier(self.remove)
    }

    /// What does not fit is left out and its key returned; the rest applies.
    pub fn parse(entry: &toml::Table) -> (StylePatch, Vec<String>) {
        let mut patch =
            StylePatch { fg: None, bg: None, add: Modifier::empty(), remove: Modifier::empty() };
        let mut bad = Vec::new();
        for (key, value) in entry {
            let ok = match key.as_str() {
                "fg" => {
                    value.as_str().and_then(ColorRef::parse).map(|c| patch.fg = Some(c)).is_some()
                }
                "bg" => {
                    value.as_str().and_then(ColorRef::parse).map(|c| patch.bg = Some(c)).is_some()
                }
                other => match (MODIFIERS.iter().find(|(n, _)| *n == other), value.as_bool()) {
                    (Some((_, m)), Some(true)) => {
                        patch.add |= *m;
                        true
                    }
                    (Some((_, m)), Some(false)) => {
                        patch.remove |= *m;
                        true
                    }
                    _ => false,
                },
            };
            if !ok {
                bad.push(key.clone());
            }
        }
        (patch, bad)
    }

    /// As a theme file writes it: `{ fg = "accent", bold = true }`.
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        for (key, colour) in [("fg", self.fg), ("bg", self.bg)] {
            if let Some(c) = colour {
                parts.push(format!("{key} = \"{}\"", c.text()));
            }
        }
        for (name, m) in MODIFIERS {
            if self.add.contains(m) {
                parts.push(format!("{name} = true"));
            } else if self.remove.contains(m) {
                parts.push(format!("{name} = false"));
            }
        }
        format!("{{ {} }}", parts.join(", "))
    }
}

/// One slot per [`Element`]; unset is the element's default style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Styles([Option<StylePatch>; 13]);

impl Styles {
    pub const NONE: Styles = Styles([None; 13]);

    pub fn get(&self, element: Element) -> Option<StylePatch> {
        self.0[element as usize]
    }

    /// An empty patch clears the slot.
    pub fn set(&mut self, element: Element, patch: StylePatch) {
        self.0[element as usize] = (!patch.is_empty()).then_some(patch);
    }

    pub fn count(&self) -> usize {
        self.0.iter().flatten().count()
    }
}
