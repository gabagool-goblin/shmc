pub mod app;
pub mod config_screen;
pub mod filter;
pub mod icons;
pub mod keymap;
pub mod period;
pub mod playlist_load;
pub mod queue_seq;
pub mod scroll;
pub mod scrollbar;
pub mod term;
pub mod text_input;
pub mod theme;
pub mod themes;
pub mod views;
pub mod when;

pub use app::{App, Msg};

use ratatui_image::picker::{Picker, ProtocolType};

/// The terminal's cell size when it is in tty pixels; `CSI 16 t` can answer in logical points.
pub fn image_picker() -> Option<Picker> {
    let queried = Picker::from_query_stdio().ok();
    let window = TtyWindow::measure();
    match (queried, window) {
        // `Picker` skips its environment hints when the terminal reports no cell size.
        (Some(queried), Some(window)) if queried.capabilities().is_empty() => {
            window.cell().map(picker_from_cell).or(Some(queried))
        }
        (Some(queried), Some(window)) if !window.fits(picker_cell(&queried)) => {
            let Some(cell) = window.cell() else { return Some(queried) };
            tracing::info!(
                queried = ?queried.font_size(),
                physical = ?cell,
                "cell-size query disagrees with tty pixels; using tty pixels"
            );
            Some(picker_with(cell, queried.protocol_type()))
        }
        (Some(queried), _) => Some(queried),
        (None, window) => window.and_then(TtyWindow::cell).map(picker_from_cell),
    }
}

fn picker_with(cell: (u16, u16), protocol: ProtocolType) -> Picker {
    let mut picker = picker_from_cell(cell);
    picker.set_protocol_type(protocol);
    picker
}

// Deprecated without a replacement: no other constructor takes a cell size.
#[allow(deprecated)]
fn picker_from_cell(cell: (u16, u16)) -> Picker {
    Picker::from_fontsize(cell.into())
}

pub fn picker_cell(picker: &Picker) -> (u16, u16) {
    let size = picker.font_size();
    (size.width, size.height)
}

/// `None` while `old`'s cell size still fits the window.
pub(crate) fn picker_for_window(old: &Picker, window: Option<TtyWindow>) -> Option<Picker> {
    let window = window.filter(|w| !w.fits(picker_cell(old)))?;
    Some(picker_with(window.cell()?, old.protocol_type()))
}

/// The terminal's size from `TIOCGWINSZ`; the pixels can include the window's padding.
#[derive(Clone, Copy)]
pub(crate) struct TtyWindow {
    cols: u16,
    rows: u16,
    width: u16,
    height: u16,
}

impl TtyWindow {
    pub(crate) fn measure() -> Option<Self> {
        let ws = crossterm::terminal::window_size().ok()?;
        Some(Self { cols: ws.columns, rows: ws.rows, width: ws.width, height: ws.height })
    }

    fn cell(self) -> Option<(u16, u16)> {
        if self.cols == 0 || self.rows == 0 {
            return None;
        }
        let cell = (self.width / self.cols, self.height / self.rows);
        (cell.0 > 0 && cell.1 > 0).then_some(cell)
    }

    /// True when `cell`'s grid leaves less than two cells of padding on each axis.
    fn fits(self, cell: (u16, u16)) -> bool {
        let axis = |n: u16, px: u16, c: u16| {
            let (grid, px, c) = (u32::from(n) * u32::from(c), u32::from(px), u32::from(c));
            c > 0 && grid <= px && px - grid < 2 * c
        };
        axis(self.cols, self.width, cell.0) && axis(self.rows, self.height, cell.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(cols: u16, rows: u16, width: u16, height: u16) -> TtyWindow {
        TtyWindow { cols, rows, width, height }
    }

    #[test]
    fn padding_does_not_override_the_terminals_cell_size() {
        let padded = window(80, 30, 80 * 22 + 5, 30 * 49 + 34);
        assert_eq!(padded.cell(), Some((22, 50)));
        assert!(padded.fits((22, 49)));
        assert!(picker_for_window(&picker_from_cell((22, 49)), Some(padded)).is_none());
    }

    #[test]
    fn logical_points_do_not_fit_the_tty_pixels() {
        let retina = window(80, 25, 1760, 1150);
        assert!(!retina.fits((11, 23)));
        assert_eq!(retina.cell(), Some((22, 46)));
    }

    #[test]
    fn a_new_cell_size_rebuilds_the_picker_with_its_protocol() {
        let mut old = picker_from_cell((22, 49));
        old.set_protocol_type(ProtocolType::Iterm2);

        let resized = window(100, 40, 100 * 22 + 5, 40 * 49 + 30);
        assert!(picker_for_window(&old, Some(resized)).is_none(), "same cells");
        assert!(picker_for_window(&old, None).is_none(), "nothing measured");
        let zoomed = window(80, 30, 80 * 26 + 5, 30 * 58 + 20);
        let new = picker_for_window(&old, Some(zoomed)).expect("zoomed");
        assert_eq!(picker_cell(&new), (26, 58));
        assert_eq!(new.protocol_type(), ProtocolType::Iterm2);
    }

    #[test]
    fn cell_size_needs_real_geometry() {
        assert_eq!(window(0, 25, 1760, 1150).cell(), None);
        assert_eq!(window(80, 0, 1760, 1150).cell(), None);
        assert_eq!(window(80, 25, 0, 1150).cell(), None);
        assert_eq!(window(80, 25, 1760, 0).cell(), None);
        assert_eq!(window(100, 25, 80, 1150).cell(), None);
    }
}
