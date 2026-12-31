use super::cover::{art_meta_rows, draw_art_pane, square_art_width};
use super::tables::{build_track_rows, mark_selected, table_frame, QueueCols};
use super::tabs::draw_list_label;
use super::visualizer::draw_visualizer;
use super::widgets::{indicator_text, no_matches};
use super::{draw_block, draw_divider};
use crate::ui::app::App;
use crate::ui::scroll::ScrollId;
use crate::ui::scrollbar::{list_split, render_scrollbar};
use crate::ui::{picker_cell, theme};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Borders, Table, TableState};
use ratatui::Frame;

/// Whether the cover's metadata was drawn, and the area beside the cover.
pub(super) fn draw_queue_tab(f: &mut Frame, app: &mut App, area: Rect) -> (bool, Option<Rect>) {
    let inner = draw_block(f, area);
    if inner.width < 10 || inner.height < 5 {
        return (false, None);
    }
    let (art_area, queue_area) = if !app.art_enabled || app.ui.art_pct == 0 {
        (None, inner)
    } else {
        let cols = if app.ui.art_square && app.picker.is_some() {
            let cell = app.picker.as_ref().map(picker_cell).unwrap_or((10, 20));
            let img_h = inner.height - art_meta_rows(inner.height, app.ui.art_metadata);
            let square = square_art_width(img_h, cell);
            let art_pct = app.ui.art_pct.clamp(10, 90);
            let max_by_pct = (inner.width as u32 * art_pct as u32 / 100) as u16;
            let max_art = inner.width.saturating_sub(MIN_QUEUE_COLS).min(max_by_pct);
            let art_w = square
                .clamp(MIN_ART_COLS, max_art.max(MIN_ART_COLS))
                .min(inner.width.saturating_sub(1).max(1));
            Layout::horizontal([Constraint::Length(art_w), Constraint::Min(1)]).split(inner)
        } else {
            let art_pct = app.ui.art_pct.clamp(10, 90);
            Layout::horizontal([
                Constraint::Percentage(art_pct),
                Constraint::Percentage(100 - art_pct),
            ])
            .split(inner)
        };
        let q = cols[1];
        let gutter = theme::spacing().inset.min(q.width);
        let q = Rect { x: q.x + gutter, width: q.width - gutter, ..q };
        (Some(cols[0]), q)
    };
    let meta_shown = art_area.is_some_and(|pane| draw_art_pane(f, app, pane));

    let viz_h = viz_height(app.ui.visualizer_pct, queue_area.height);
    let rows = Layout::vertical([
        Constraint::Length(queue_area.height.saturating_sub(viz_h)),
        Constraint::Length(viz_h),
    ])
    .split(queue_area);
    let mut qarea = draw_divider(f, rows[0], Borders::BOTTOM);
    if let Some(radio) = app.radio.as_ref().filter(|_| qarea.height > 3) {
        let [label, rest] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(qarea);
        draw_list_label(f, label, &radio.name, "");
        qarea = rest;
    }
    draw_queue_table(f, app, qarea);
    if viz_h > 0 {
        draw_visualizer(f, app, rows[1]);
    }
    (meta_shown, Some(queue_area))
}

const MIN_VIZ_ROWS: u16 = 8;

const MIN_QUEUE_COLS: u16 = 30;

const MIN_ART_COLS: u16 = 6;

/// The queue keeps 6 rows: below `MIN_VIZ_ROWS` the visualizer drops to 3, then hides.
fn viz_height(pct: u16, available: u16) -> u16 {
    if pct == 0 {
        return 0;
    }
    let want = (available as u32 * pct.min(100) as u32 / 100) as u16;
    let v = want.max(MIN_VIZ_ROWS).min(available.saturating_sub(6));
    if v < 3 {
        0
    } else {
        v
    }
}

fn draw_queue_table(f: &mut Frame, app: &mut App, area: Rect) {
    if area.width < 10 || area.height < 3 {
        return;
    }
    let raw = app.queue.items.len();
    let total = app.queue.filter.len(raw);
    let ind = indicator_text(&app.queue.filter, raw);
    let visible_rows = area.height.saturating_sub(u16::from(ind.is_some()) + 2) as usize;
    let (content, _) = list_split(area, total, visible_rows);
    let qc = QueueCols::new(
        &app.ui.queue_columns,
        app.ui.column_weights,
        &app.queue.items,
        content.width,
    );
    let frame = table_frame(f, area, total, &qc.constraints(), Some(&qc.headers()), ind);

    let cursor = app.queue.state.selected();
    let visible = frame.rows.height as usize;
    let offset =
        app.scroll.update(ScrollId::Queue, cursor.unwrap_or(0), visible, total, app.ui.scrolloff);
    if total == 0 {
        if app.queue.filter.is_active() {
            no_matches(f, frame.rows);
        }
        if let Some(bar) = frame.bar {
            render_scrollbar(f, bar, total, offset, visible);
        }
        return;
    }

    let needle = app.queue.filter.text.as_str();
    let current_key = app.current_track().map(|t| t.rating_key.clone());
    let rows = build_track_rows(
        &app.queue.items,
        &app.queue.filter,
        offset,
        visible,
        total,
        current_key.as_deref(),
        |t, _, base, playing| {
            let rating = app.rating_text(&t.rating_key, t.user_rating);
            qc.cells(t, base, playing, &frame.col_w, needle, rating.as_deref())
        },
    );

    let col_w: Vec<Constraint> = frame.col_w.iter().map(|w| Constraint::Length(*w)).collect();
    let mut state = TableState::default();
    if let Some(c) = cursor {
        state.select(Some(c.saturating_sub(offset).min(rows.len().saturating_sub(1))));
    }
    let table = Table::new(rows, col_w).column_spacing(1).row_highlight_style(theme::current());
    f.render_stateful_widget(table, frame.rows, &mut state);
    mark_selected(f, frame.rows, app.visual_range(), cursor, offset);
    if let Some(bar) = frame.bar {
        render_scrollbar(f, bar, total, offset, visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visualizer_share_does_not_starve_queue() {
        assert_eq!(viz_height(50, 28), 14);
        assert_eq!(viz_height(50, 40), 20);
        assert_eq!(viz_height(100, 28), 22);
        assert_eq!(viz_height(80, 10), 4);
        assert_eq!(viz_height(0, 28), 0);
        assert_eq!(viz_height(50, 17), 8);
        assert_eq!(viz_height(50, 14), 8);
        assert_eq!(viz_height(50, 13), 7);
        assert_eq!(viz_height(50, 9), 3);
        assert_eq!(viz_height(50, 8), 0);
        assert_eq!(viz_height(50, 6), 0);
        assert_eq!(viz_height(50, 4), 0);
    }
}
