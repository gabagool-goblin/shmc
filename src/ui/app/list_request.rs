//! The one request whose reply may still open the Search tab's list.

use super::{App, Msg, SearchState, SimilarKind, Tab};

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
    /// The tab the request was made in.
    pub origin: Tab,
}

impl SearchState {
    pub(super) fn request_list(&mut self, key: String, kind: ListKind, origin: Tab) {
        self.list_request = Some(ListRequest { key, kind, origin });
    }

    pub(super) fn clear_list_request(&mut self) {
        self.list_request = None;
    }

    /// Takes the pending request if it is for `key` and of a kind `wanted` accepts.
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

    /// Keeps back a reply that would open a list over text being typed.
    pub(super) fn hold_list(&mut self, msg: Msg) -> Option<Msg> {
        let opens = matches!(
            msg,
            Msg::SearchAlbumLoaded { .. }
                | Msg::SimilarLoaded { .. }
                | Msg::RadioLoaded { .. }
                | Msg::AdventureBuilt { .. }
        );
        if opens && self.typing_text() {
            self.search.held.push(msg);
            return None;
        }
        Some(msg)
    }

    pub(super) fn release_lists(&mut self) {
        if !self.typing_text() {
            for msg in std::mem::take(&mut self.search.held) {
                self.handle_msg(msg);
            }
        }
    }
}
