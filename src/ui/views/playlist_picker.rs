use super::bottom::tail_fit;
use super::widgets::{clean, hl};
use crate::ui::app::{App, PickerView};
use crate::ui::theme;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use ratatui::Frame;

const MAX_WIDTH: u16 = 44;
const MIN_WIDTH: u16 = 12;

pub(super) fn draw_playlist_picker(f: &mut Frame, app: &App, pane: Rect) {
    let Some(view) = app.playlist_picker() else { return };
    let width = pane.width.saturating_sub(2).min(MAX_WIDTH);
    let height = (view.rows.len() as u16 + 2).min(pane.height.saturating_sub(1));
    if height < 3 || width < MIN_WIDTH {
        return;
    }
    let rect = Rect {
        x: pane.x + pane.width - 1 - width,
        y: pane.y + pane.height - height,
        width,
        height,
    };
    // A wide character cut in half by the left border would hide it
    for y in rect.top()..rect.bottom() {
        let cell = &mut f.buffer_mut()[(rect.x - 1, y)];
        if theme::str_width(cell.symbol()) == 2 {
            cell.set_symbol(" ");
        }
    }
    f.render_widget(Clear, rect);
    theme::paint_background(f.buffer_mut(), rect);

    let title = match (&view.label, view.tracks) {
        (Some(name), _) => {
            let room = width.saturating_sub(2 + " Add  to ".len() as u16);
            format!(" Add {} to ", theme::ellipsize(&clean(name), room))
        }
        (None, 1) => " Add track to ".to_string(),
        (None, n) => format!(" Add {n} tracks to "),
    };
    let counter = format!(" {}/{} ", view.shown, view.total);
    let border_type = match theme::spacing().borders {
        theme::BorderStyle::Rounded => BorderType::Rounded,
        theme::BorderStyle::Double => BorderType::Double,
        _ => BorderType::Plain,
    };
    let block = Block::bordered()
        .border_type(border_type)
        .border_style(theme::border())
        .title(Span::styled(title, theme::accent()))
        .title_bottom(Line::from(Span::styled(counter, theme::dim())).right_aligned());
    let inner = block.inner(rect);
    f.render_widget(block, rect);

    let visible = inner.height as usize;
    let offset = (view.cursor + 1).saturating_sub(visible);
    for (i, row) in view.rows.iter().enumerate().skip(offset).take(visible) {
        let area = Rect { y: inner.y + (i - offset) as u16, height: 1, ..inner };
        let selected = i == view.cursor;
        let count = row.count.map(|n| n.to_string()).unwrap_or_default();
        let count_w = theme::str_width(&count);
        let room = (inner.width as usize).saturating_sub(if count_w > 0 { count_w + 1 } else { 0 });
        let label = theme::ellipsize(&clean(&row.label), room as u16);
        let pad = (inner.width as usize).saturating_sub(theme::str_width(&label) + count_w);
        let (label_style, count_style) = match (selected, i) {
            (true, _) => (hl(true), hl(true)),
            (false, 0) => (theme::accent(), theme::dim()),
            (false, _) => (theme::text(), theme::dim()),
        };
        let line = Line::from(vec![
            Span::styled(label, label_style),
            Span::styled(" ".repeat(pad), label_style),
            Span::styled(count, count_style),
        ]);
        f.render_widget(Paragraph::new(line), area);
    }
}

pub(super) fn draw_picker_bar(f: &mut Frame, view: &PickerView, inner: Rect) {
    let prompt = if view.naming { "new playlist: " } else { "add to: " };
    let reserved = theme::str_width(prompt) as u16 + 1;
    let (side, style) = match &view.error {
        Some(e) => (e.clone(), theme::error()),
        None if view.naming => (String::new(), theme::dim()),
        None => (format!("{}/{}", view.shown, view.total), theme::dim()),
    };
    let room = inner.width.saturating_sub(reserved + 4);
    let cw = if side.is_empty() { 0 } else { (theme::str_width(&side) as u16 + 1).min(room) };
    let cols = Layout::horizontal([Constraint::Min(4), Constraint::Length(cw)]).split(inner);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(prompt, theme::secondary()),
            Span::styled(tail_fit(&view.text, cols[0].width, reserved), theme::text()),
            Span::styled("█", theme::accent()),
        ])),
        cols[0],
    );
    if cw > 0 {
        f.render_widget(Paragraph::new(side).style(style).alignment(Alignment::Right), cols[1]);
    }
}
