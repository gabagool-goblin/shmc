use crate::ui::app::App;
use crate::ui::filter::{self, ListFilter};
use crate::ui::scroll::ScrollId;
use crate::ui::scrollbar::{list_split, render_scrollbar};
use crate::ui::theme;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

/// Collapse whitespace and drop format characters that can spoof a row (bidi
/// controls, zero-widths, BOM). ZWJ and variation selectors stay.
pub(super) fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.trim().chars() {
        if is_spoofing_format(c) {
            continue;
        }
        if c.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else if c.is_control() {
            continue;
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out
}

fn is_spoofing_format(c: char) -> bool {
    matches!(c,
        '\u{00AD}'                  // soft hyphen
        | '\u{061C}'                // arabic letter mark
        | '\u{180E}'                // mongolian vowel separator
        | '\u{200B}'                // zero-width space
        | '\u{200E}' | '\u{200F}'   // left-to-right / right-to-left mark
        | '\u{202A}'..='\u{202E}'   // bidi embedding / override
        | '\u{2060}'..='\u{2064}'   // word joiner and invisible operators
        | '\u{2066}'..='\u{2069}'   // bidi isolates
        | '\u{FEFF}'                // BOM / zero-width no-break space
    )
}

pub(super) fn cell(text: &str, w: u16, needle: &str, base: Style) -> Cell<'static> {
    let shown = theme::ellipsize(&clean(text), w);
    Cell::from(Line::from(spans_clean(shown, needle, base)))
}

/// The title, then its rating when it fits with at least three cells of title.
pub(super) fn title_spans(
    text: &str,
    rating: Option<&str>,
    w: u16,
    needle: &str,
    base: Style,
    rating_style: Style,
) -> Vec<Span<'static>> {
    let title = clean(text);
    let rating = rating.filter(|r| w as usize >= theme::str_width(r) + 1 + 3);
    let Some(r) = rating else {
        return spans_clean(theme::ellipsize(&title, w), needle, base);
    };
    let room = w - theme::str_width(r) as u16 - 1;
    let mut spans = spans_clean(theme::ellipsize(&title, room), needle, base);
    spans.push(Span::styled(format!(" {r}"), rating_style));
    spans
}

pub(super) fn spans_clean(text: String, needle: &str, base: Style) -> Vec<Span<'static>> {
    if needle.is_empty() {
        return vec![Span::styled(text, base)];
    }
    filter::highlight(&text, needle, base, theme::secondary())
        .into_iter()
        .map(|s| Span::styled(s.content.into_owned(), s.style))
        .collect()
}

/// `None` while the filter is empty or being typed.
pub(super) fn indicator_text(f: &ListFilter, total: usize) -> Option<String> {
    if f.typing {
        None
    } else {
        f.indicator(total)
    }
}

pub(super) fn begin_list(
    f: &mut Frame,
    pane: Rect,
    total: usize,
    filter: &ListFilter,
    raw: usize,
) -> (Rect, Option<Rect>) {
    let mut body = pane;
    if let Some(ind) = indicator_text(filter, raw) {
        if body.height > 1 {
            let r = Rect { x: body.x, y: body.y, width: body.width, height: 1 };
            f.render_widget(Paragraph::new(Line::from(Span::styled(ind, theme::dim()))), r);
            body.y += 1;
            body.height -= 1;
        }
    }
    list_split(body, total, body.height as usize)
}

pub(super) fn render_bar(
    f: &mut Frame,
    bar: Option<Rect>,
    total: usize,
    offset: usize,
    visible: usize,
) {
    if let Some(bar) = bar {
        render_scrollbar(f, bar, total, offset, visible);
    }
}

/// The offset and the number of visible rows.
pub(super) fn window(
    app: &mut App,
    id: ScrollId,
    cursor: Option<usize>,
    total: usize,
    area: Rect,
) -> (usize, usize) {
    let visible = area.height as usize;
    let offset = app.scroll.update(id, cursor.unwrap_or(0), visible, total, app.ui.scrolloff);
    (offset, visible)
}

pub(super) fn build_range(
    offset: usize,
    visible: usize,
    total: usize,
    mut push: impl FnMut(usize, &mut Vec<ListItem<'static>>),
) -> Vec<ListItem<'static>> {
    let end = (offset + visible).min(total);
    let mut items = Vec::new();
    for fi in offset..end {
        push(fi, &mut items);
    }
    items
}

pub(super) fn render_list(
    f: &mut Frame,
    area: Rect,
    items: Vec<ListItem<'static>>,
    cursor: Option<usize>,
    offset: usize,
    highlight: Style,
) {
    if area.width == 0 || area.height == 0 || items.is_empty() {
        return;
    }
    let mut state = ListState::default();
    if let Some(c) = cursor {
        state.select(Some(c.saturating_sub(offset).min(items.len() - 1)));
    }
    f.render_stateful_widget(List::new(items).highlight_style(highlight), area, &mut state);
}

pub(super) fn hl(focused: bool) -> Style {
    if focused {
        theme::current()
    } else {
        theme::current_unfocused()
    }
}

pub(super) fn no_matches(f: &mut Frame, area: Rect) {
    placeholder(f, area, "No matches");
}

pub(super) fn placeholder(f: &mut Frame, area: Rect, msg: &str) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let y = area.y + area.height / 2;
    let line_area = Rect { x: area.x, y, width: area.width, height: 1 };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(msg.to_string(), theme::dim())))
            .alignment(Alignment::Center),
        line_area,
    );
}

pub(super) fn placeholder_box(f: &mut Frame, rect: Rect, msg: &str) {
    if rect.width < 3 || rect.height < 3 || theme::spacing().borders == theme::BorderStyle::None {
        placeholder(f, rect, msg);
        return;
    }
    let block = Block::bordered().border_style(theme::border());
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let line_area =
        Rect { x: inner.x, y: inner.y + inner.height / 2, width: inner.width, height: 1 };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(msg.to_string(), theme::dim())))
            .alignment(Alignment::Center),
        line_area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_drops_spoofing_format_characters() {
        assert_eq!(clean("abc\u{202E}def"), "abcdef");
        assert_eq!(clean("a\u{200B}b"), "ab");
        assert_eq!(clean("a\u{FEFF}b"), "ab");
        assert_eq!(clean("a\u{200D}b\u{FE0F}"), "a\u{200D}b\u{FE0F}");
        assert_eq!(clean("a\u{200C}b"), "a\u{200C}b");
    }
}
