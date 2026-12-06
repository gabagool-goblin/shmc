//! Renaming and deleting a playlist from the Playlists tab.

use super::playlist_edit::{plural, Ask};
use super::{App, ListRef, PlaylistsCol, PlexCmd, Tab};
use crate::plex::playlist_edit::{Change, PlaylistEdit};

struct Target {
    id: String,
    title: String,
    count: Option<u32>,
}

impl App {
    /// The highlighted playlist with focus on the list, the open one with focus on its tracks.
    fn playlist_target(&mut self, command: &str) -> Option<Target> {
        if self.tab != Tab::Playlists {
            self.transient_err(format!(":{command} works in the Playlists tab"));
            return None;
        }
        let id = match self.playlists.focus {
            PlaylistsCol::List => self.selected_playlist_key(),
            PlaylistsCol::Items => self.playlists.tracks_for.clone(),
        }?;
        let p = self.playlists.list.items.iter().find(|p| p.rating_key == id)?;
        Some(Target { id, title: p.title.clone(), count: p.item_count })
    }

    pub(super) fn rename_command(&mut self, name: &str) {
        if self.playlists_read_only() {
            return;
        }
        let Some(target) = self.playlist_target("rename") else { return };
        let wanted = name.to_lowercase();
        let taken = self
            .playlists
            .list
            .items
            .iter()
            .any(|p| p.rating_key != target.id && p.title.to_lowercase() == wanted);
        if taken {
            self.transient_err(format!(
                "a playlist named \"{name}\" already exists; choose another name"
            ));
            return;
        }
        if self.edit_busy() {
            return;
        }
        let edit = PlaylistEdit::Rename { id: target.id, title: name.to_string() };
        self.send_edit(edit, "renaming…");
    }

    pub(super) fn delete_command(&mut self) {
        if self.playlists_read_only() {
            return;
        }
        let Some(target) = self.playlist_target("delete") else { return };
        let size = match target.count {
            Some(n) => format!(" ({n} track{})", plural(n as usize)),
            None => String::new(),
        };
        let question = format!(
            "delete playlist \"{}\"{size}? y deletes · any other key cancels",
            target.title
        );
        self.ask(Ask::Delete { id: target.id, name: target.title }, question);
    }

    pub(super) fn send_delete(&mut self, id: String, name: String) {
        if self.edit_busy() {
            return;
        }
        self.send_edit(PlaylistEdit::Delete { id, name }, "deleting…");
    }

    fn playlist_gone(&mut self, name: &str) {
        self.transient_err(format!("\"{name}\" is no longer on the server"));
        let _ = self.plex.tx.send(PlexCmd::LoadPlaylists);
    }

    fn settle_playlist_list(&mut self, keep: Option<String>) {
        let cursor = self.playlists.list.state.selected();
        self.playlists.list.items.sort_by_key(|p| p.title.to_lowercase());
        self.refilter(ListRef::PlList);
        let real =
            keep.and_then(|k| self.playlists.list.items.iter().position(|p| p.rating_key == k));
        let visible = self.vis_len(ListRef::PlList);
        let clamped = cursor.map(|c| c.min(visible.saturating_sub(1)));
        let at = real.and_then(|r| self.playlists.list.filter.cursor_of(r)).or(clamped);
        self.playlists.list.state.select(at.filter(|_| visible > 0));
    }

    pub(super) fn renamed(&mut self, id: String, title: String, outcome: Change) {
        let old = self.playlists.list.items.iter().find(|p| p.rating_key == id);
        let old = old.map_or_else(|| title.clone(), |p| p.title.clone());
        match outcome {
            Change::Done => {
                let keep = self.selected_playlist_key();
                if let Some(p) = self.playlists.list.items.iter_mut().find(|p| p.rating_key == id) {
                    p.title = title.clone();
                }
                self.settle_playlist_list(keep);
                self.transient(format!("renamed to \"{title}\""));
            }
            Change::Missing => self.playlist_gone(&old),
            Change::Failed(reason) => {
                self.transient_err(format!("could not rename \"{old}\": {reason}"));
            }
        }
    }

    pub(super) fn deleted(&mut self, id: String, name: String, outcome: Change) {
        match outcome {
            Change::Done => {}
            Change::Missing => return self.playlist_gone(&name),
            Change::Failed(reason) => {
                self.transient_err(format!("could not delete \"{name}\": {reason}"));
                return;
            }
        }
        let keep = self.selected_playlist_key().filter(|k| *k != id);
        self.playlists.list.items.retain(|p| p.rating_key != id);
        self.playlists.preview_cache.remove(&id);
        self.forget_undo_of(&id);
        if self.playlists.tracks_for.as_deref() == Some(id.as_str()) {
            self.playlists.tracks_for = None;
            self.playlists.tracks_total = None;
            self.playlists.tracks.clear();
            self.drop_visual(ListRef::PlItems);
            self.playlists.focus = PlaylistsCol::List;
        }
        self.settle_playlist_list(keep);
        self.transient(format!("deleted \"{name}\""));
    }
}
