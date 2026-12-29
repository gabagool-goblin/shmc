use crate::plex::discover::{LibraryList, ShelfItems};
use crate::plex::radio::RadioQueue;
use crate::plex::Track;
use ratatui::widgets::TableState;

#[derive(PartialEq, Eq)]
pub enum TracksSource {
    Station(RadioQueue),
    Library(LibraryList),
    Album,
    Playlist { key: String },
}

pub struct TracksPane {
    pub shelf: String,
    pub name: String,
    pub tracks: Vec<Track>,
    /// The server's count; a playlist pane holds only its first page.
    pub total: usize,
    pub state: TableState,
    pub source: TracksSource,
}

pub struct ItemsPane {
    pub shelf: String,
    pub name: String,
    pub items: ShelfItems,
    pub state: TableState,
    pub plays: bool,
    pub counted: bool,
}

#[derive(Default)]
pub enum Pane {
    #[default]
    Empty,
    Tracks(TracksPane),
    Items(ItemsPane),
}

pub fn trail(shelf: &str, name: &str) -> String {
    match (shelf.is_empty(), name.is_empty()) {
        (_, true) => shelf.to_string(),
        (true, false) => name.to_string(),
        (false, false) => format!("{shelf} ▸ {name}"),
    }
}

impl TracksPane {
    pub fn label(&self) -> String {
        trail(&self.shelf, &self.name)
    }
}

impl ItemsPane {
    pub fn label(&self) -> String {
        trail(&self.shelf, &self.name)
    }
}

impl Pane {
    fn keys(&self) -> Vec<&str> {
        match self {
            Pane::Tracks(p) => p.tracks.iter().map(|t| t.rating_key.as_str()).collect(),
            Pane::Items(p) => match &p.items {
                ShelfItems::Albums(v) => v.iter().map(|a| a.rating_key.as_str()).collect(),
                ShelfItems::Artists(v) => v.iter().map(|a| a.rating_key.as_str()).collect(),
                ShelfItems::Playlists(v) => v.iter().map(|p| p.rating_key.as_str()).collect(),
                ShelfItems::BestOf(_) => Vec::new(),
            },
            Pane::Empty => Vec::new(),
        }
    }

    pub(super) fn selected_key(&self) -> Option<String> {
        let at = match self {
            Pane::Tracks(p) => p.state.selected(),
            Pane::Items(p) => p.state.selected(),
            Pane::Empty => None,
        };
        at.and_then(|at| self.keys().get(at).map(|k| k.to_string()))
    }

    /// Leaves the cursor alone when no row has the key.
    pub(super) fn select_key(&mut self, key: Option<&str>) {
        let Some(at) = key.and_then(|key| self.keys().iter().position(|k| *k == key)) else {
            return;
        };
        match self {
            Pane::Tracks(p) => p.state.select(Some(at)),
            Pane::Items(p) => p.state.select(Some(at)),
            Pane::Empty => {}
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Pane::Empty => true,
            Pane::Tracks(p) => p.tracks.is_empty(),
            Pane::Items(p) => p.items.is_empty(),
        }
    }
}
