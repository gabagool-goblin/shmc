//! Renaming and deleting a playlist from the Playlists tab.

use super::command_target::{CommandTarget, PlaylistTarget};
use super::playlist_edit::{plural, Ask};
use super::{App, ListRef, PlaylistsCol};
use crate::plex::playlist_edit::{Change, PlaylistEdit};

fn delete_question(name: &str, count: Option<u32>) -> String {
    let size = match count {
        Some(n) => format!(" ({n} track{})", plural(n as usize)),
        None => String::new(),
    };
    format!("delete playlist \"{name}\"{size}? y deletes · any other key cancels")
}

impl App {
    fn playlist_named(&mut self, target: CommandTarget, command: &str) -> Option<PlaylistTarget> {
        let Some(mut playlist) = target.playlist else {
            self.transient_err(if target.in_playlists {
                format!("no playlist was highlighted for :{command}")
            } else {
                format!(":{command} works in the Playlists tab")
            });
            return None;
        };
        // `check_name` refuses a change that names an old title
        if let Some(p) = self.playlists.list.items.iter().find(|p| p.rating_key == playlist.id) {
            playlist.title.clone_from(&p.title);
            playlist.count = p.item_count;
        }
        Some(playlist)
    }

    pub(super) fn rename_command(&mut self, name: &str, target: CommandTarget) {
        if self.playlists_read_only() {
            return;
        }
        let Some(target) = self.playlist_named(target, "rename") else { return };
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
        let edit =
            PlaylistEdit::Rename { id: target.id, name: target.title, title: name.to_string() };
        self.send_edit(edit, "renaming…");
    }

    pub(super) fn delete_command(&mut self, target: CommandTarget) {
        if self.playlists_read_only() {
            return;
        }
        let Some(target) = self.playlist_named(target, "delete") else { return };
        let question = delete_question(&target.title, target.count);
        self.ask(Ask::Delete { id: target.id, name: target.title }, question);
    }

    /// Follows a rename, as `check_name` refuses an answer that names the old title.
    pub(super) fn open_delete_question(&mut self) -> Option<String> {
        let Ask::Delete { id, name } = &mut self.playlist_edit.question.as_mut()?.ask else {
            return None;
        };
        let p = self.playlists.list.items.iter().find(|p| p.rating_key == *id)?;
        name.clone_from(&p.title);
        Some(delete_question(&p.title, p.item_count))
    }

    pub(super) fn send_delete(&mut self, id: String, name: String) {
        if self.edit_busy() {
            return;
        }
        self.send_edit(PlaylistEdit::Delete { id, name }, "deleting…");
    }

    fn playlist_gone(&mut self, name: &str) {
        self.transient_err(format!("\"{name}\" is no longer on the server"));
        self.request_playlists();
    }

    fn settle_playlist_list(&mut self, key: Option<String>) {
        let kept = self.playlists.list.keep_key(key);
        self.playlists.list.items.sort_by_key(|p| p.title.to_lowercase());
        self.refilter(ListRef::PlList);
        self.playlists.list.settle(kept, |p| &p.rating_key);
    }

    pub(super) fn renamed(&mut self, id: String, name: String, title: String, outcome: Change) {
        match outcome {
            Change::Done => {
                let keep = self.selected_playlist_key();
                if let Some(p) = self.playlists.list.items.iter_mut().find(|p| p.rating_key == id) {
                    p.title = title.clone();
                }
                self.settle_playlist_list(keep);
                self.reload_playlists_after_edit();
                self.transient(format!("renamed to \"{title}\""));
            }
            Change::Missing => self.playlist_gone(&name),
            Change::Failed(reason) => {
                self.transient_err(format!("could not rename \"{name}\": {reason}"));
                self.request_playlists();
            }
        }
    }

    pub(super) fn deleted(&mut self, id: String, name: String, outcome: Change) {
        match outcome {
            Change::Done => {}
            Change::Missing => return self.playlist_gone(&name),
            Change::Failed(reason) => {
                self.transient_err(format!("could not delete \"{name}\": {reason}"));
                self.request_playlists();
                return;
            }
        }
        let keep = self.selected_playlist_key().filter(|k| *k != id);
        self.playlists.list.items.retain(|p| p.rating_key != id);
        self.playlists.preview_cache.remove(&id);
        self.forget_undo_of(&id);
        self.forget_move_in(&id);
        if self.playlists.tracks_for.as_deref() == Some(id.as_str()) {
            self.playlists.tracks_for = None;
            self.playlists.tracks_total = None;
            self.playlists.tracks.clear();
            self.drop_visual(ListRef::PlItems);
            self.playlists.focus = PlaylistsCol::List;
        }
        self.settle_playlist_list(keep);
        self.reload_playlists_after_edit();
        self.transient(format!("deleted \"{name}\""));
    }
}
