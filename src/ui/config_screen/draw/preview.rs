//! The theme preview: the player's header and a few sample rows.

use crate::ui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

/// Bar heights, in eighths of the strip, repeated across its width.
const SAMPLE_BARS: [u16; 12] = [6, 14, 22, 30, 26, 18, 10, 20, 28, 16, 8, 24];

/// Rows of the theme preview's parts for the borders and header in force.
pub(super) struct PreviewRows {
    pub header: u16,
    /// The rule between the header and the sample, in `lines`.
    pub rule: u16,
    pub sample: u16,
}

pub(super) fn preview_rows(ui: &crate::config::UiConfig) -> PreviewRows {
    let style = theme::spacing().borders;
    let boxed = style.boxed();
    PreviewRows {
        header: match (ui.compact_header(), boxed) {
            (false, true) => 4,
            (false, false) => 2,
            (true, true) => 3,
            (true, false) => 1,
        },
        rule: u16::from(style == theme::BorderStyle::Lines),
        sample: if boxed { 6 } else { 4 },
    }
}

/// The player's header with placeholder text, drawn by the same code.
pub(super) fn draw_theme_preview(f: &mut Frame, area: Rect, ui: &crate::config::UiConfig) {
    use crate::ui::views;
    let style = theme::spacing().borders;
    let rows = preview_rows(ui);
    let header = Rect { height: area.height.min(rows.header), ..area };
    let gap = theme::spacing().block_gap;
    if area.height >= rows.header + rows.rule + gap + rows.sample {
        if rows.rule > 0 {
            views::draw_rule(f, Rect { y: area.y + rows.header, height: 1, ..area });
        }
        draw_theme_sample(
            f,
            Rect { y: area.y + rows.header + rows.rule + gap, height: rows.sample, ..area },
        );
    }
    let info = views::HeaderInfo {
        stopped: false,
        paused: false,
        track: Some(("Song name".into(), "Artist name".into(), "Album".into())),
        times: "0:42 / 4:17".into(),
        audio: ("FLAC 44.1kHz/16bit".into(), "FLAC 44.1k/16".into()),
        // Not full: at 100% a preset's unlit glyph would never show.
        volume: 60.0,
        volume_display: ui.volume_mode(),
        mode_words: ui.mode_words(),
        ascii: ui.ascii_icons(),
        flags: [true, false, false, false],
        sleep: None,
        rating: views::rating_glyphs(ui.rating_mode(), 8, ui.ascii_icons()),
    };
    if ui.compact_header() {
        views::draw_tab_row(
            f,
            header,
            style,
            &["Queue", "Discover", "Browser", "Playlists", "Search", "Help"],
            0,
            &info,
        );
    } else {
        views::draw_header_block(f, header, style, &info);
    }
}

/// Queue rows and a visualizer strip, for the colours the header does not use.
fn draw_theme_sample(f: &mut Frame, area: Rect) {
    let inner = crate::ui::views::draw_block(f, area);
    if inner.width < 24 || inner.height == 0 {
        return;
    }
    let viz_w = (inner.width / 3).min(24);
    let rows_w = inner.width - viz_w - 1;
    let line = |style: Option<ratatui::style::Style>, title: Vec<Span<'static>>, rest: &str| {
        let secondary = style.unwrap_or_else(theme::dim);
        let mut spans = vec![Span::raw(" ")];
        spans.extend(title);
        spans.push(Span::styled(format!("  {rest}"), secondary));
        let mut line = Line::from(spans);
        if let Some(style) = style {
            line = line.style(style);
        }
        line
    };
    let plain = |text: &'static str| vec![Span::styled(text, theme::text())];
    let lines = [
        line(Some(theme::current()), vec![Span::raw("Song name")], "Artist  4:17"),
        line(Some(theme::current_unfocused()), plain("Another song"), "Artist  3:05"),
        line(
            None,
            vec![
                Span::styled("A ", theme::text()),
                Span::styled("match", theme::secondary()),
                Span::styled("ing song", theme::text()),
            ],
            "Artist  5:30",
        ),
        line(None, plain("A plain row"), "Artist  2:48"),
    ];
    for (i, text) in lines.into_iter().enumerate().take(inner.height as usize) {
        let row = Rect { y: inner.y + i as u16, width: rows_w, height: 1, ..inner };
        let style = text.style;
        f.render_widget(Paragraph::new(text).style(style), row);
    }

    // A bar every other column, drawn per row from the bottom like the visualizer.
    let strip =
        Rect { x: inner.x + rows_w + 1, width: viz_w, height: inner.height.min(4), ..inner };
    let ramp = theme::symbols().visualizer;
    let eighths = ramp.len() as u16;
    for row in 0..strip.height {
        let from_bottom = strip.height - 1 - row;
        let t = if strip.height > 1 { from_bottom as f32 / (strip.height - 1) as f32 } else { 0.0 };
        let mut text = String::new();
        for col in 0..strip.width {
            let height = SAMPLE_BARS[(col / 2) as usize % SAMPLE_BARS.len()] * strip.height / 4;
            let fill = height.saturating_sub(from_bottom * eighths).min(eighths);
            text.push(if col % 2 == 0 && fill > 0 { ramp[fill as usize - 1] } else { ' ' });
        }
        f.render_widget(
            Paragraph::new(text).style(ratatui::style::Style::default().fg(theme::viz_color(t))),
            Rect { y: strip.y + row, height: 1, ..strip },
        );
    }
}
