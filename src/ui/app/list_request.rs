//! Late replies: the one that may still open the Search tab's list, and those kept back while
//! text is typed.

use super::{App, ListRef, Msg, SearchState, SimilarKind, Tab};
use crate::plex::playlist_edit::{Change, EditReply};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Album,
    Similar(SimilarKind),
    Radio,
    Adventure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    pub key: String,
    pub kind: ListKind,
    pub origin: Tab,
}

impl SearchState {
    pub(super) fn request_list(&mut self, key: String, kind: ListKind, origin: Tab) {
        self.list_request = Some(ListRequest { key, kind, origin });
    }

    pub(super) fn clear_list_request(&mut self) {
        self.list_request = None;
    }

    pub(super) fn take_list_request(
        &mut self,
        key: &str,
        wanted: impl Fn(ListKind) -> bool,
    ) -> Option<ListRequest> {
        self.list_request.take_if(|r| r.key == key && wanted(r.kind))
    }
}

impl App {
    fn typing_text(&self) -> bool {
        self.search.focused || self.filter(self.active_list()).is_some_and(|f| f.typing)
    }

    /// Keeps back a reply that would open a list over text being typed, or close its filter.
    pub(super) fn hold_list(&mut self, msg: Msg) -> Option<Msg> {
        if self.should_quit {
            return Some(msg);
        }
        let opens = matches!(
            msg,
            Msg::SearchAlbumLoaded { .. }
                | Msg::SimilarLoaded { .. }
                | Msg::RadioLoaded { .. }
                | Msg::AdventureBuilt { .. }
        );
        let reloads = match &msg {
            Msg::ArtistsLoaded(_) => true,
            Msg::AlbumsLoaded { artist_key, .. } => {
                self.browser.albums_for.as_ref() == Some(artist_key)
            }
            _ => false,
        };
        if reloads {
            // a held older list must not replace this one
            let kind = std::mem::discriminant(&msg);
            self.search.held.retain(|m| std::mem::discriminant(m) != kind);
        }
        if (opens && self.typing_text()) || self.closes_typed_filter(&msg) {
            self.search.held.push(msg);
            return None;
        }
        Some(msg)
    }

    fn closes_typed_filter(&self, msg: &Msg) -> bool {
        let list = self.active_list();
        if !self.filter(list).is_some_and(|f| f.typing) {
            return false;
        }
        let (artist, album) = (&self.browser.albums_for, &self.browser.tracks_for);
        let playlist = &self.playlists.tracks_for;
        match (list, msg) {
            (ListRef::BAlbums | ListRef::BTracks, Msg::ArtistsLoaded(artists)) => {
                artist.as_ref().is_some_and(|k| !artists.iter().any(|a| a.rating_key == *k))
            }
            (ListRef::BTracks, Msg::AlbumsLoaded { artist_key, albums }) => {
                artist.as_ref() == Some(artist_key)
                    && album.as_ref().is_some_and(|k| !albums.iter().any(|a| a.rating_key == *k))
            }
            (ListRef::PlItems, Msg::PlaylistsLoaded { result: Ok(lists), .. }) => {
                playlist.as_ref().is_some_and(|k| !lists.iter().any(|p| p.rating_key == *k))
            }
            (
                ListRef::PlItems,
                Msg::PlaylistEdited(EditReply::Deleted { id, outcome: Change::Done, .. }),
            ) => playlist.as_ref() == Some(id),
            // `ui.preview_tracks = 0` closes the open playlist
            (ListRef::PlItems, Msg::ConfigRead(_)) => true,
            _ => false,
        }
    }

    pub(super) fn release_lists(&mut self) {
        if self.should_quit || !self.typing_text() {
            for msg in std::mem::take(&mut self.search.held) {
                self.handle_msg(msg);
            }
        }
    }
}
