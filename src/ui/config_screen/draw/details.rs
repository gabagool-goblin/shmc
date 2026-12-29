//! The details pane: the selected setting, or the editor open on it.

use super::{input_spans, window_start};
use crate::config::SettingRow;
use crate::inventory::Kind;
use crate::ui::config_screen::library::{Choice, Libraries};
use crate::ui::config_screen::{Editor, Screen};
use crate::ui::{theme, themes};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

impl Screen {
    pub(super) fn draw_help(
        &mut self,
        f: &mut Frame,
        area: ratatui::layout::Rect,
        values: &std::collections::BTreeMap<String, SettingRow>,
    ) {
        let block = ratatui::widgets::Block::bordered()
            .border_style(theme::border())
            .title(Span::styled(" details ", theme::text()));
        let mut lines: Vec<Line> = Vec::new();
        let width = (area.width as usize).saturating_sub(3);
        let input_line = |text: &str, cursor: usize, width: usize, end: &'static str| {
            let mut spans = vec![Span::raw(" ")];
            spans.extend(input_spans(text, cursor, width, end, Style::default()));
            Line::from(spans)
        };

        if let Some(editor) = &self.editor {
            match editor {
                Editor::Picker { options, index, themes } => {
                    lines.push(Line::from(Span::styled("choose", theme::secondary())));
                    // Windowed to leave room for the theme details below.
                    let details = if themes.is_empty() { 0 } else { 6 };
                    let rows =
                        (area.height.saturating_sub(2) as usize).saturating_sub(1 + details).max(1);
                    let start =
                        index.saturating_sub(rows / 2).min(options.len().saturating_sub(rows));
                    for (i, option) in options.iter().enumerate().skip(start).take(rows) {
                        let shown = if option.is_empty() {
                            "(default)".to_string()
                        } else {
                            option.clone()
                        };
                        let style = if i == *index { theme::current() } else { theme::text() };
                        lines.push(Line::from(Span::styled(format!(" {shown} "), style)));
                    }
                    if let Some(id) = options.get(*index).filter(|_| !themes.is_empty()) {
                        lines.push(Line::from(""));
                        lines.extend(theme_details(id, themes));
                    }
                }
                Editor::Library(pick) => {
                    lines.push(Line::from(Span::styled(
                        "choose a music library",
                        theme::secondary(),
                    )));
                    match &pick.libraries {
                        Libraries::Loading => {
                            lines.push(Line::from(Span::styled(" loading…", theme::dim())));
                        }
                        Libraries::Failed(reason) => {
                            lines.push(Line::from(Span::styled(
                                format!(" {reason}"),
                                theme::error(),
                            )));
                        }
                        Libraries::Loaded(_) => {}
                    }
                    let choices = pick.choices();
                    let used = lines.len();
                    let rows = (area.height.saturating_sub(2) as usize).saturating_sub(used).max(1);
                    let start = window_start(choices.len(), pick.index, rows);
                    for (i, choice) in choices.iter().enumerate().skip(start).take(rows) {
                        let shown = match choice {
                            Choice::Id(_, label) => label.clone(),
                            Choice::Type => "type an id…".to_string(),
                        };
                        let style = if i == pick.index { theme::current() } else { theme::text() };
                        lines.push(Line::from(Span::styled(format!(" {shown} "), style)));
                    }
                }
                Editor::List(list) => {
                    let key = self.selected().map(|s| s.key);
                    let hint = if key == Some("ui.queue_columns") {
                        "one column per row"
                    } else {
                        "one argument per row"
                    };
                    lines.push(Line::from(Span::styled(hint, theme::secondary())));
                    if key == Some("mpv.extra_args") {
                        lines.push(Line::from(Span::styled(
                            " a --log-file here is dropped",
                            theme::dim(),
                        )));
                    }
                    if list.rows.is_empty() {
                        lines.push(Line::from(Span::styled(" (none; a adds one)", theme::dim())));
                    }
                    let rows =
                        (area.height.saturating_sub(2) as usize).saturating_sub(lines.len()).max(1);
                    let start = window_start(list.rows.len(), list.cursor, rows);
                    for (i, row) in list.rows.iter().enumerate().skip(start).take(rows) {
                        match &list.editing {
                            Some((input, _)) if i == list.cursor => {
                                lines.push(input_line(input.text(), input.cursor(), width, "_"));
                            }
                            _ => {
                                let style =
                                    if i == list.cursor { theme::current() } else { theme::text() };
                                let shown = theme::ellipsize(row, width.max(1) as u16);
                                lines.push(Line::from(Span::styled(format!(" {shown} "), style)));
                            }
                        }
                    }
                }
                Editor::Export { text } => {
                    lines.push(Line::from(Span::styled("export the theme as", theme::secondary())));
                    lines.push(input_line(text.text(), text.cursor(), width, "_"));
                    lines.push(Line::from(Span::styled(
                        " saved as themes/<id>.toml; a-z 0-9 - _",
                        theme::dim(),
                    )));
                }
                Editor::Field { text, secret, .. } => {
                    lines.push(Line::from(Span::styled("type, Enter to keep", theme::secondary())));
                    if *secret {
                        // Masked even while typed: scrollback and screenshots keep it.
                        if text.is_empty() {
                            lines.push(Line::from(Span::raw(
                                "(empty; Enter keeps the current value)",
                            )));
                        } else {
                            let mask = "•".repeat(text.char_count());
                            lines.push(input_line(&mask, text.cursor(), width, "_"));
                        }
                    } else {
                        lines.push(input_line(text.text(), text.cursor(), width, "_"));
                    }
                    if let Some(setting) = self.selected().filter(|s| s.kind == Kind::Symbol) {
                        let rule = theme::symbol_rule(setting.key.trim_start_matches("theme."));
                        lines.push(Line::from(Span::styled(format!(" {rule}"), theme::dim())));
                    }
                    if self.selected().map(|s| s.kind) == Some(Kind::Color) {
                        let hint = if self.selected().map(|s| s.key) == Some("theme.background") {
                            " #rrggbb, none, or an ANSI name:"
                        } else {
                            " #rrggbb, or an ANSI name:"
                        };
                        lines.push(Line::from(Span::styled(hint, theme::dim())));
                        lines.push(Line::from(Span::styled(
                            " black red green yellow blue magenta cyan white",
                            theme::dim(),
                        )));
                    }
                }
            }
        } else if let Some(setting) = self.selected() {
            lines.push(Line::from(Span::styled(setting.label, theme::secondary())));
            lines.push(Line::from(Span::styled(setting.help, theme::text())));
            if setting.next_start() {
                let note = "A running player applies it on the next start.";
                lines.push(Line::from(Span::styled(note, theme::dim())));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(format!("key     {}", setting.key), theme::dim())));
            let row = values.get(setting.key);
            let current = row.map(|r| r.current.clone()).unwrap_or_default();
            let default =
                row.and_then(|r| r.default.clone()).unwrap_or_else(|| "no default".to_string());
            lines.push(Line::from(Span::styled(format!("value   {current}"), theme::text())));
            lines.push(Line::from(Span::styled(format!("default {default}"), theme::text())));
            if let Some(reason) = self.unused_because(setting, values) {
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(reason, theme::dim())));
            }
        } else {
            lines.push(Line::from(Span::styled("nothing selected", theme::dim())));
        }

        f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
    }
}

fn theme_details(id: &str, themes: &[themes::Entry]) -> Vec<Line<'static>> {
    let Some(entry) = themes.iter().find(|t| t.id == id) else {
        return vec![Line::from(Span::styled("not a known theme", theme::dim()))];
    };
    let author = if entry.author.is_empty() { "—" } else { entry.author.as_str() };
    let variant = entry.variant.map_or("—", themes::Variant::name);
    let source = match entry.source {
        themes::Source::Preset => "built in".to_string(),
        themes::Source::File => format!("file themes/{}.toml", entry.id),
    };
    let mut lines = vec![
        Line::from(Span::styled(entry.title.clone(), theme::secondary())),
        Line::from(Span::styled(format!("author  {author}"), theme::text())),
        Line::from(Span::styled(format!("variant {variant}"), theme::text())),
        Line::from(Span::styled(format!("source  {source}"), theme::text())),
    ];
    let styles = entry.look.styles.count();
    if styles > 0 {
        lines.push(Line::from(Span::styled(
            format!("styles  {styles} set by this theme"),
            theme::text(),
        )));
    }
    lines
}
