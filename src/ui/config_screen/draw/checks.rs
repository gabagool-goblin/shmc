//! The Checks tab.

use crate::doctor;
use crate::ui::config_screen::Screen;
use crate::ui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

impl Screen {
    pub(super) fn draw_diagnostics(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let block = Block::bordered()
            .border_style(theme::border())
            .title(Span::styled(" Checks ", theme::text()));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        // The last column is the scrollbar's.
        let lines = self.report_lines(inner.width.saturating_sub(1) as usize);
        let total = lines.len();
        // A check can take most of a minute, so the hint is always visible.
        let (hint, hint_style) = if self.checking {
            ("checking …", theme::secondary())
        } else if self.report.is_some() {
            ("press d to run the checks again", theme::dim())
        } else {
            ("press d to run the checks", theme::dim())
        };
        let report_h = inner.height.saturating_sub(1) as usize;
        let report_area = Rect { height: report_h as u16, ..inner };
        let hint_area = Rect { y: inner.y + inner.height - 1, height: 1, ..inner };
        f.render_widget(Paragraph::new(Line::from(Span::styled(hint, hint_style))), hint_area);
        // Recorded before the early return so a later page does not use a stale height.
        self.diag_scroll = self.diag_scroll.min(total.saturating_sub(report_h));
        self.diag_visible = report_h;
        self.diag_max = total.saturating_sub(report_h);
        if report_h == 0 {
            return;
        }

        let offset = self.diag_scroll;
        let shown: Vec<Line> = lines.into_iter().skip(offset).take(report_h).collect();
        f.render_widget(
            Paragraph::new(shown),
            Rect { width: report_area.width.saturating_sub(1), ..report_area },
        );
        crate::ui::scrollbar::render_scrollbar(f, report_area, total, offset, report_h);
    }

    /// Wrapped here, not by the widget: scrolling counts the rows on screen.
    fn report_lines(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines: Vec<Line> = Vec::new();
        if let Some(error) = &self.check_error {
            let rows = wrapped(error, width).into_iter();
            return rows.map(|row| Line::from(Span::styled(row, theme::error()))).collect();
        }
        match &self.report {
            None => {}
            Some(report) => {
                lines.push(Line::from(Span::styled("config", theme::secondary())));
                for entry in &report.settings {
                    entry_lines(&mut lines, entry, false, width);
                }
                for section in &report.sections {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(section.title, theme::secondary())));
                    for entry in &section.entries {
                        entry_lines(&mut lines, entry, true, width);
                    }
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(report.summary(), theme::secondary())));
            }
        }
        lines
    }
}

/// One check result as the CLI prints it: a passed setting has no symbol,
/// a passed check a tick.
fn entry_lines(lines: &mut Vec<Line<'static>>, entry: &doctor::Entry, check: bool, width: usize) {
    let (symbol, style) = match entry.severity {
        doctor::Severity::Ok if check => ("✔ ", theme::text()),
        doctor::Severity::Ok => ("", theme::text()),
        doctor::Severity::Warn => ("! ", theme::secondary()),
        doctor::Severity::Fail => ("✘ ", theme::error()),
    };
    let rows = entry.text.lines().flat_map(|line| wrapped(line, width.saturating_sub(4)));
    for (i, row) in rows.enumerate() {
        let prefix = if i == 0 { format!("  {symbol}") } else { "    ".to_string() };
        lines.push(Line::from(vec![Span::styled(prefix, style), Span::raw(row)]));
    }
}

/// Breaks between words, and inside one wider than `width`.
fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let (mut row, mut used) = (String::new(), 0);
    for word in text.split_inclusive(' ') {
        let fits = used + theme::str_width(word.trim_end()) <= width;
        if !fits && !row.trim().is_empty() {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        for c in word.chars() {
            let w = theme::str_width(c.encode_utf8(&mut [0; 4]));
            if used + w > width && c == ' ' {
                continue;
            }
            if used + w > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += w;
        }
    }
    rows.push(row);
    rows
}
