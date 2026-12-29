//! Column widths, cutting to a width, and times.

use super::ellipsis;

pub fn format_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "--:--".into();
    }
    let s = secs as u64;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

/// Fits `59:59`; a table widens it to its longest time.
pub const LEN_COL_MIN: u16 = 5;

/// Width of a right-aligned row number column.
pub fn digits(n: usize) -> u16 {
    n.max(1).to_string().len() as u16
}

/// VS16 (U+FE0F) is zero-width and makes its base a 2-cell emoji.
fn char_width(c: char, next: Option<char>) -> usize {
    if c == '\u{fe0f}' {
        return 0;
    }
    let base = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    if next == Some('\u{fe0f}') {
        base.max(2)
    } else {
        base
    }
}

pub fn str_width(s: &str) -> usize {
    let chars: Vec<char> = s.chars().collect();
    chars.iter().enumerate().map(|(i, &c)| char_width(c, chars.get(i + 1).copied())).sum()
}

/// Truncate to `w` columns with the ellipsis, never splitting off a VS16.
pub fn ellipsize(s: &str, w: u16) -> String {
    ellipsize_with(s, w, ellipsis())
}

pub fn ellipsize_with(s: &str, w: u16, ellipsis: char) -> String {
    let w = w as usize;
    if str_width(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    if w == 1 {
        return ellipsis.into();
    }
    let target = w - 1;
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut acc = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let cw = char_width(chars[i], chars.get(i + 1).copied());
        if acc + cw > target {
            break;
        }
        out.push(chars[i]);
        acc += cw;
        i += 1;
    }
    out.push(ellipsis);
    out
}
