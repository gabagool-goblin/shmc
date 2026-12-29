mod checks;
mod details;
mod footer;
mod preview;

use super::save::review_line;
use super::{Row, Screen, Tab};
use crate::config::SettingRow;
use crate::inventory::Kind;
use crate::ui::theme;
use preview::{draw_theme_preview, preview_rows};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph};
use ratatui::Frame;

impl Screen {
    pub(super) fn draw(&mut self, f: &mut Frame) {
        self.poll_check();
        self.poll_library();
        let area = f.area();
        theme::paint_background(f.buffer_mut(), area);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(3),
                // keys + status; a one-row box would clip the status.
                Constraint::Length(4),
            ])
            .split(area);

        let changed = self.cfg.changed_keys(&self.saved);
        let names: Vec<String> = Tab::ALL
            .iter()
            .map(|t| match Self::changes_on(*t, &changed) {
                0 => t.name().to_string(),
                n => format!("{} •{n}", t.name()),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let active = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
        crate::ui::views::draw_tabs(f, chunks[0], &names, active);

        let panes = if self.tab == Tab::Theme {
            // Blocks like the player's, so the gap is `theme.block_gap`.
            let gap = theme::spacing().block_gap;
            let rows = preview_rows(&self.cfg.ui);
            let preview_h = if chunks[1].height >= THEME_SAMPLE_MIN_HEIGHT + gap {
                rows.header + rows.rule + gap + rows.sample
            } else {
                rows.header
            };
            let theme = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(preview_h), Constraint::Min(3)])
                .split(chunks[1]);
            draw_theme_preview(f, theme[0], &self.cfg.ui);
            theme[1]
        } else {
            chunks[1]
        };
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Min(20)])
            .split(panes);

        match self.tab {
            Tab::Diagnostics => self.draw_diagnostics(f, chunks[1]),
            _ => {
                let values = self.values();
                self.draw_list(f, body[0], &values);
                self.draw_help(f, body[1], &values);
            }
        }
        if self.review.is_some() {
            self.draw_review(f, chunks[1]);
        }
        self.draw_footer(f, chunks[2]);
    }

    fn draw_review(&mut self, f: &mut Frame, body: Rect) {
        let Some(review) = &mut self.review else {
            return;
        };
        let width = body.width.min(90);
        let n = review.rows.len();
        let area = Rect {
            x: body.x + (body.width - width) / 2,
            width,
            height: ((n + 2).min(body.height as usize)).max(3.min(body.height as usize)) as u16,
            ..body
        };
        f.render_widget(ratatui::widgets::Clear, area);
        theme::paint_background(f.buffer_mut(), area);
        let block = Block::bordered().border_style(theme::border()).title(Span::styled(
            format!(" save {n} change{}? ", if n == 1 { "" } else { "s" }),
            theme::text(),
        ));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 2 || inner.height == 0 {
            return;
        }
        let rows_h = inner.height as usize;
        review.visible = rows_h;
        review.scroll = review.scroll.min(n.saturating_sub(rows_h));
        let text_w = inner.width.saturating_sub(1) as usize;
        let lines: Vec<Line> = review
            .rows
            .iter()
            .skip(review.scroll)
            .take(rows_h)
            .map(|(key, old, new, secret)| {
                Line::from(Span::styled(review_line(key, old, new, *secret, text_w), theme::text()))
            })
            .collect();
        f.render_widget(Paragraph::new(lines), Rect { width: inner.width - 1, ..inner });
        crate::ui::scrollbar::render_scrollbar(f, inner, n, review.scroll, rows_h);
    }

    fn draw_list(
        &mut self,
        f: &mut Frame,
        area: ratatui::layout::Rect,
        values: &std::collections::BTreeMap<String, SettingRow>,
    ) {
        let view = self.view();
        let rows = self.rows(&view);
        let total = rows.len();

        let title = match self.tab {
            Tab::Theme => " Theme ",
            _ => " Settings ",
        };
        let block = ratatui::widgets::Block::bordered()
            .border_style(theme::border())
            .title(Span::styled(title, theme::text()))
            .title_bottom(Span::styled(" * changed from default ", theme::dim()));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        // The last column is the scrollbar's.
        let list_area = ratatui::layout::Rect { width: inner.width.saturating_sub(1), ..inner };
        // By the tab's longest label, not the filtered ones, so a filter does not move it.
        let longest = self.visible().iter().map(|s| theme::str_width(s.label)).max().unwrap_or(0);
        let avail = list_area.width as usize;
        let label_w = longest
            .min(avail.saturating_sub(LIST_LEAD + LIST_GAP + VALUE_MIN).max(LABEL_MIN))
            .min(avail.saturating_sub(LIST_LEAD + LIST_GAP));
        let value_w = avail.saturating_sub(LIST_LEAD + label_w + LIST_GAP);

        let on_cursor = self.cursor.min(view.len().saturating_sub(1));
        let items: Vec<ListItem> = if view.is_empty() {
            vec![ListItem::new(Line::from(Span::styled(" no settings match", theme::dim())))]
        } else {
            rows.iter()
                .map(|row| match row {
                    Row::Header(group) => ListItem::new(Line::from(Span::styled(
                        format!(" {group}"),
                        theme::accent().add_modifier(Modifier::BOLD),
                    ))),
                    Row::Item(i) => {
                        let setting = view[*i];
                        let current = values
                            .get(setting.key)
                            .map(|row| row.current.clone())
                            .unwrap_or_default();
                        let marker = if self.is_changed(setting, values) { " *" } else { "" };
                        // The cursor's row keeps its own style so it stays readable.
                        let unused =
                            *i != on_cursor && self.unused_because(setting, values).is_some();
                        let body = if unused { theme::dim() } else { theme::text() };
                        let label = theme::ellipsize(setting.label, label_w as u16);
                        let pad = label_w.saturating_sub(theme::str_width(&label));
                        let mut spans = vec![Span::styled(
                            format!(
                                "{}{label}{}",
                                " ".repeat(LIST_LEAD),
                                " ".repeat(pad + LIST_GAP)
                            ),
                            body,
                        )];
                        match (setting.kind, theme::parse_hex(&current)) {
                            (Kind::Color, Some(colour)) => {
                                spans.push(Span::styled("███ ", Style::default().fg(colour)));
                                spans.push(Span::styled(current, theme::dim()));
                            }
                            _ => {
                                let room = value_w.saturating_sub(marker.len());
                                spans.push(Span::styled(
                                    theme::ellipsize(&current, room as u16),
                                    body,
                                ));
                            }
                        }
                        spans.push(Span::styled(marker, theme::secondary()));
                        ListItem::new(Line::from(spans))
                    }
                })
                .collect()
        };

        let visible = inner.height as usize;
        // A group's first row keeps its heading in view.
        let cursor = self.cursor.min(view.len().saturating_sub(1));
        let at = rows.iter().position(|r| *r == Row::Item(cursor)).unwrap_or(0);
        let heading = at > 0 && matches!(rows[at - 1], Row::Header(_));
        let mut offset = self.scroll.update(self.scroll_id(), at, visible, total, self.scrolloff);
        if heading && visible >= 2 && offset > at - 1 {
            offset = at - 1;
            self.scroll.set_offset(self.scroll_id(), offset);
        }
        let mut state = ListState::default()
            .with_offset(offset)
            .with_selected(if view.is_empty() { None } else { Some(at) });
        f.render_stateful_widget(
            List::new(items).highlight_style(theme::current()),
            list_area,
            &mut state,
        );
        crate::ui::scrollbar::render_scrollbar(f, inner, total, offset, visible);
    }
}

/// The label column stops growing when the value column would drop below this:
/// room for a swatch and its hex.
const VALUE_MIN: usize = 12;
const LABEL_MIN: usize = 6;
const LIST_LEAD: usize = 1;
pub(super) const LIST_GAP: usize = 2;

/// Below this body height the sample is dropped so the colour list keeps its rows.
const THEME_SAMPLE_MIN_HEIGHT: u16 = 25;

/// An input line `width` columns wide, with the cursor drawn over its char (or
/// as `end` after the last). Scrolls to keep the cursor in view.
fn input_spans(
    text: &str,
    cursor: usize,
    width: usize,
    end: &'static str,
    style: Style,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let cell = chars.get(cursor).map_or_else(|| end.to_string(), |c| c.to_string());
    let cell_w = theme::str_width(&cell).max(1);
    let width_of = |s: &[char]| theme::str_width(&s.iter().collect::<String>());
    let mut start = 0;
    while start < cursor && width_of(&chars[start..cursor]) + cell_w > width {
        start += 1;
    }
    let mut used = width_of(&chars[start..cursor]) + cell_w;
    let mut stop = (cursor + 1).min(chars.len());
    while stop < chars.len() {
        let w = theme::str_width(&chars[stop].to_string());
        if used + w > width {
            break;
        }
        used += w;
        stop += 1;
    }
    let before: String = chars[start..cursor].iter().collect();
    let after: String = chars.get(cursor + 1..stop).unwrap_or(&[]).iter().collect();
    let cursor_style =
        if chars.get(cursor).is_some() { style.add_modifier(Modifier::REVERSED) } else { style };
    vec![Span::styled(before, style), Span::styled(cell, cursor_style), Span::styled(after, style)]
}

/// Where a window of `rows` rows starts so `index` is in it, centred if possible.
fn window_start(len: usize, index: usize, rows: usize) -> usize {
    index.saturating_sub(rows / 2).min(len.saturating_sub(rows))
}
