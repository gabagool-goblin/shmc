use super::SelState;
use crate::ui::filter::ListFilter;
use ratatui::widgets::ListState;

/// A list's rows with its cursor and filter.
pub struct FilteredList<T, S = ListState> {
    pub items: Vec<T>,
    pub state: S,
    pub filter: ListFilter,
}

/// A list's cursor and selected key across a reload.
pub struct Kept {
    cursor: Option<usize>,
    key: Option<String>,
}

impl<T, S: Default> Default for FilteredList<T, S> {
    fn default() -> Self {
        Self { items: Vec::new(), state: S::default(), filter: ListFilter::default() }
    }
}

impl<T, S: SelState> FilteredList<T, S> {
    /// Sets the rows, selects nothing and clears the filter.
    pub fn replace(&mut self, items: Vec<T>) {
        self.items = items;
        self.state.select(None);
        self.filter.clear();
    }

    pub fn clear(&mut self) {
        self.replace(Vec::new());
    }

    /// The cursor and the selected row's key, taken before a reload.
    pub fn keep(&self, key: impl Fn(&T) -> &str) -> Kept {
        let cursor = self.state.selected();
        let total = self.items.len();
        let key = cursor
            .filter(|_| total > 0)
            .and_then(|c| self.items.get(self.filter.real(c, total)))
            .map(|t| key(t).to_string());
        Kept { cursor, key }
    }

    /// Like `keep`, for a key chosen by the caller.
    pub fn keep_key(&self, key: Option<String>) -> Kept {
        Kept { cursor: self.state.selected(), key }
    }

    /// After the rows are replaced and refiltered: the cursor goes to the kept row, else
    /// stays on its row clamped to the list, else on row 0.
    pub fn settle(&mut self, kept: Kept, key: impl Fn(&T) -> &str) {
        let visible = self.filter.len(self.items.len());
        let at_key = kept.key.and_then(|k| {
            let real = self.items.iter().position(|t| key(t) == k)?;
            self.filter.cursor_of(real)
        });
        let clamped = kept.cursor.unwrap_or(0).min(visible.saturating_sub(1));
        self.state.select(at_key.or(Some(clamped)).filter(|_| visible > 0));
    }
}
