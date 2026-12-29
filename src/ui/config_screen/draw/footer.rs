//! The keys, and under them the status, a question or the filter.

use super::input_spans;
use crate::ui::config_screen::{Editor, QuitAsk, Screen, Tab};
use crate::ui::theme;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

impl Screen {
    pub(super) fn draw_footer(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let block = ratatui::widgets::Block::bordered()
            .border_style(theme::border())
            .title(Span::styled(" keys ", theme::text()));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let mut spans: Vec<Span> = Vec::new();
        let keys: &[(&str, &str)] = if self.review.is_some() {
            &[("s/⏎", "save"), ("j/k", "scroll"), ("Esc", "back")]
        } else if self.conflict_ask.is_some() {
            &[("o", "keep mine"), ("t", "take the file's"), ("Esc", "cancel")]
        } else if self.restore_ask.is_some() {
            &[("y", "restore"), ("n", "cancel")]
        } else if let Some(ask) = self.quit_ask {
            match ask {
                QuitAsk::Clean => &[("y", "quit"), ("n", "stay")],
                QuitAsk::Dirty => {
                    &[("s", "save and quit"), ("y", "quit without saving"), ("Esc", "stay")]
                }
            }
        } else if self.filter.typing {
            &[("⏎", "keep"), ("Esc", "clear")]
        } else if matches!(self.editor, Some(Editor::Export { .. })) {
            &[("⏎", "export"), ("Esc", "cancel")]
        } else if matches!(self.editor, Some(Editor::Library(_))) {
            &[("↑↓", "choose"), ("⏎", "pick"), ("t", "type an id"), ("Esc", "cancel")]
        } else if let Some(Editor::List(list)) = &self.editor {
            if list.editing.is_some() {
                &[("⏎", "keep"), ("Esc", "cancel")]
            } else {
                &[("⏎", "edit"), ("a", "add"), ("d", "delete"), ("J/K", "move"), ("Esc", "done")]
            }
        } else if self.editor.is_some() {
            &[("↑↓", "choose"), ("⏎", "keep"), ("Esc", "cancel")]
        } else if self.tab == Tab::Theme {
            &[
                ("↑↓", "move"),
                ("⏎", "edit"),
                ("←→", "change"),
                ("x", "export"),
                ("/", "filter"),
                ("⇥", "tab"),
                ("s", "save"),
                ("r", "reset"),
                ("R", "restore tab"),
                ("q", "quit"),
            ]
        } else {
            &[
                ("↑↓", "move"),
                ("⏎", "edit"),
                ("←→", "change"),
                ("/", "filter"),
                ("[ ]", "groups"),
                ("⇥", "tab"),
                ("s", "save"),
                ("r", "reset"),
                ("R", "restore tab"),
                ("d", "checks"),
                ("q", "quit"),
            ]
        };
        let mut keys: Vec<(&str, &str)> = keys.to_vec();
        let width = |keys: &[(&str, &str)]| {
            keys.iter()
                .map(|(k, a)| theme::str_width(k) + 1 + theme::str_width(a) + 2)
                .sum::<usize>()
                .saturating_sub(2)
        };
        for drop in KEYS_DROP_ORDER {
            if width(&keys) <= inner.width as usize || keys.len() <= 1 {
                break;
            }
            keys.retain(|(k, _)| **k != *drop);
        }
        for (i, (key, action)) in keys.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw("  "));
            }
            spans.push(Span::styled(*key, theme::secondary()));
            spans.push(Span::styled(format!(" {action}"), theme::text()));
        }
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            ratatui::layout::Rect { height: 1, ..inner },
        );

        // A status or question takes this row over the filter.
        if inner.height > 1 && self.filter.typing && self.status.is_empty() {
            let counter =
                format!("{}/{}", self.filter.len(self.visible().len()), self.visible().len());
            let cw = theme::str_width(&counter) as u16 + 1;
            let cols = Layout::horizontal([Constraint::Min(4), Constraint::Length(cw)])
                .split(Rect { y: inner.y + 1, height: 1, ..inner });
            f.render_widget(
                Paragraph::new(Line::from(
                    vec![Span::styled("/ ", theme::secondary())]
                        .into_iter()
                        .chain(input_spans(
                            &self.filter.text,
                            self.filter_cursor,
                            (cols[0].width as usize).saturating_sub(2),
                            "█",
                            theme::text(),
                        ))
                        .collect::<Vec<_>>(),
                )),
                cols[0],
            );
            f.render_widget(
                Paragraph::new(counter).style(theme::dim()).alignment(Alignment::Right),
                cols[1],
            );
        } else if inner.height > 1
            && self.restore_ask.is_none()
            && self.status.is_empty()
            && self.filter.is_active()
        {
            let text = self.filter.indicator(self.visible().len()).unwrap_or_default();
            f.render_widget(
                Paragraph::new(Line::from(text)).style(theme::dim()).alignment(Alignment::Center),
                Rect { y: inner.y + 1, height: 1, ..inner },
            );
        } else if inner.height > 1 && (self.restore_ask.is_some() || !self.status.is_empty()) {
            let text = match self.restore_ask {
                Some(n) => format!(
                    "restore {n} setting{} on this tab to their defaults? y yes · any other key cancels",
                    if n == 1 { "" } else { "s" }
                ),
                None => self.status.clone(),
            };
            let style = if self.status_error { theme::error() } else { theme::text() };
            // Centred text wider than the box is cut at both ends; the key name leads.
            let align = if theme::str_width(&text) > inner.width as usize {
                Alignment::Left
            } else {
                Alignment::Center
            };
            f.render_widget(
                Paragraph::new(Line::from(text)).style(style).alignment(align),
                ratatui::layout::Rect { y: inner.y + 1, height: 1, ..inner },
            );
        }
    }
}

/// Footer hints, dropped in this order when they do not fit.
const KEYS_DROP_ORDER: [&str; 12] =
    ["←→", "[ ]", "j/k", "J/K", "t", "d", "x", "R", "/", "r", "⇥", "⏎"];
