//! The Checks tab.

use crate::doctor;
use crate::ui::config_screen::Screen;
use crate::ui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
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

        let lines = self.report_lines();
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
            Paragraph::new(shown).wrap(Wrap { trim: false }),
            Rect { width: report_area.width.saturating_sub(1), ..report_area },
        );
        crate::ui::scrollbar::render_scrollbar(f, report_area, total, offset, report_h);
    }

    fn report_lines(&self) -> Vec<Line<'static>> {
        let mut lines: Vec<Line> = Vec::new();
        if let Some(error) = &self.check_error {
            lines.push(Line::from(Span::styled(error.clone(), theme::error())));
            return lines;
        }
        match &self.report {
            None => {}
            Some(report) => {
                lines.push(Line::from(Span::styled("config", theme::secondary())));
                for entry in &report.settings {
                    entry_lines(&mut lines, entry, false);
                }
                for section in &report.sections {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled(section.title, theme::secondary())));
                    for entry in &section.entries {
                        entry_lines(&mut lines, entry, true);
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
fn entry_lines(lines: &mut Vec<Line<'static>>, entry: &doctor::Entry, check: bool) {
    let (symbol, style) = match entry.severity {
        doctor::Severity::Ok if check => ("✔ ", theme::text()),
        doctor::Severity::Ok => ("", theme::text()),
        doctor::Severity::Warn => ("! ", theme::secondary()),
        doctor::Severity::Fail => ("✘ ", theme::error()),
    };
    for (i, line) in entry.text.lines().enumerate() {
        let prefix = if i == 0 { format!("  {symbol}") } else { "    ".to_string() };
        lines.push(Line::from(vec![Span::styled(prefix, style), Span::raw(line.to_string())]));
    }
}
