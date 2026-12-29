//! Removing tracks from a playlist and putting the last removal back.

use super::playlist_edit::{now_secs, plural};
use super::{App, ListRef, PlaylistsCol};
use crate::plex::playlist_edit::{After, PlaylistEdit, RemoveOutcome, RestoreItem, RestoreOutcome};
use crate::plex::Track;
use crate::ui::keymap::{Act, KeyCtx};
use std::collections::HashSet;

pub(super) struct Undo {
    playlist: String,
    name: String,
    items: Vec<RestoreItem>,
    /// An earlier try stopped partway, so some tracks may already be back.
    again: bool,
    running: bool,
}

/// A playlist whose tracks are being removed, with its rows as they were.
pub(super) struct Removing {
    playlist: String,
    rows: Vec<Track>,
}

fn restore_items(rows: &[Track], removed: &HashSet<&str>) -> Option<Vec<RestoreItem>> {
    let gone = |t: &Track| t.playlist_item_id.as_deref().is_some_and(|i| removed.contains(i));
    let mut items = Vec::new();
    for (i, row) in rows.iter().enumerate().filter(|(_, r)| gone(r)) {
        let after = match i.checked_sub(1).map(|p| &rows[p]) {
            None => After::Top,
            Some(prev) if gone(prev) => After::Previous,
            Some(prev) => After::Item(prev.playlist_item_id.clone()?),
        };
        items.push(RestoreItem { key: row.rating_key.clone(), after });
    }
    (!items.is_empty()).then_some(items)
}

impl App {
    pub(super) fn playlist_track_act(&mut self, act: Act) {
        if self.playlists_read_only() {
            return;
        }
        match act {
            Act::UndoRemove => self.put_back_removal(),
            Act::MoveQueueUp => self.move_playlist_track(-1),
            Act::MoveQueueDown => self.move_playlist_track(1),
            _ => self.remove_from_playlist(),
        }
    }

    pub(super) fn forget_undo_of(&mut self, id: &str) {
        if self.playlist_edit.undo.as_ref().is_some_and(|u| u.playlist == id) {
            self.playlist_edit.undo = None;
        }
    }

    pub(super) fn smart_refusal(&mut self, title: &str) {
        self.transient_err(format!("\"{title}\" is a smart playlist; its tracks can't be changed"));
    }

    fn remove_from_playlist(&mut self) {
        if self.playlists.focus == PlaylistsCol::List {
            let key = self.keymap.first_key(KeyCtx::Playlists, &Act::RemoveFromQueue);
            let hint = key.map_or(String::new(), |k| format!("{k} removes tracks; "));
            self.transient(format!("{hint}:delete deletes the playlist"));
            return;
        }
        let Some(id) = self.playlists.tracks_for.clone() else { return };
        let playlist = self.playlists.list.items.iter().find(|p| p.rating_key == id);
        let Some((name, smart)) = playlist.map(|p| (p.title.clone(), p.smart)) else { return };
        if smart {
            self.smart_refusal(&name);
            return;
        }
        if self.refuse_while_loading() || self.edit_busy() {
            return;
        }
        let total = self.playlists.tracks.items.len();
        let filter = &self.playlists.tracks.filter;
        let rows: Vec<usize> = match self.visual_range() {
            Some((lo, hi)) => (lo..=hi).map(|fi| filter.real(fi, total)).collect(),
            None => self.real_at(ListRef::PlItems).into_iter().collect(),
        };
        let item_ids: Option<Vec<String>> = rows
            .iter()
            .filter_map(|&r| self.playlists.tracks.items.get(r))
            .map(|t| t.playlist_item_id.clone())
            .collect();
        let Some(item_ids) = item_ids else {
            self.transient_err("Plex gave no item id for this track".into());
            return;
        };
        if item_ids.is_empty() {
            return;
        }
        self.visual = None;
        let rows = self.playlists.tracks.items.clone();
        self.playlist_edit.removing = Some(Removing { playlist: id.clone(), rows });
        self.send_edit(PlaylistEdit::Remove { id, name, item_ids }, "removing…");
    }

    pub(super) fn removing_or_undoing(&self, id: &str) -> bool {
        self.playlist_edit.removing.as_ref().is_some_and(|r| r.playlist == id)
            || self.playlist_edit.undo.as_ref().is_some_and(|u| u.running && u.playlist == id)
    }

    /// Undo of a removal waiting behind a failed move needs the order Plex kept.
    pub(super) fn move_failed_before_removal(&mut self, id: &str, rows: &[Track]) {
        if let Some(r) = self.playlist_edit.removing.as_mut().filter(|r| r.playlist == id) {
            r.rows = rows.to_vec();
        }
    }

    pub(super) fn removed(&mut self, id: String, name: String, outcome: RemoveOutcome) {
        let before = self.playlist_edit.removing.take().filter(|r| r.playlist == id);
        let n = outcome.removed.len();
        if n == 0 {
            if let Some(reason) = outcome.error {
                self.refresh_playlist_preview(&id);
                self.transient_err(format!("could not remove from \"{name}\": {reason}"));
            }
            return;
        }
        let gone: HashSet<&str> = outcome.removed.iter().map(String::as_str).collect();
        let open = self.playlists.tracks_for.as_deref() == Some(id.as_str());
        let rows = if let Some(before) = &before {
            Some(&before.rows)
        } else if open {
            Some(&self.playlists.tracks.items)
        } else {
            self.playlists.preview_cache.get(&id)
        };
        let items = rows.and_then(|rows| restore_items(rows, &gone));
        let kept = |t: &Track| !t.playlist_item_id.as_deref().is_some_and(|i| gone.contains(i));
        if let Some(cached) = self.playlists.preview_cache.get_mut(&id) {
            cached.retain(kept);
            if cached.is_empty() {
                self.playlists.preview_cache.remove(&id);
            }
        }
        if open {
            let kept_row = self.highlighted_playlist_row();
            self.playlists.tracks.items.retain(kept);
            self.drop_visual(ListRef::PlItems);
            self.playlists.tracks_total = self.playlists.tracks_total.map(|t| t.saturating_sub(n));
            self.refilter(ListRef::PlItems);
            let at = self.playlist_row_of(kept_row);
            self.playlists.tracks.state.select(at);
        }
        self.trim_pending_move(&id, &gone);
        if let Some(p) = self.playlists.list.items.iter_mut().find(|p| p.rating_key == id) {
            p.item_count = p.item_count.map(|c| c.saturating_sub(n as u32));
            p.updated_at = Some(now_secs());
        }
        self.reload_playlists_after_edit();
        if open && self.playlists.tracks.items.is_empty() && self.playlists.tracks_total != Some(0)
        {
            // Only the previewed tracks are gone.
            self.refresh_playlist_preview(&id);
        }
        let can_undo = items.is_some();
        if let Some(items) = items {
            self.playlist_edit.undo = Some(Undo {
                playlist: id.clone(),
                name: name.clone(),
                items,
                again: false,
                running: false,
            });
        } else {
            self.playlist_edit.undo = None;
        }
        if let Some(reason) = outcome.error {
            self.refresh_playlist_preview(&id);
            self.transient_err(format!(
                "removed {n} track{} from \"{name}\"; stopped: {reason}",
                plural(n)
            ));
            return;
        }
        let key = self.keymap.first_key(KeyCtx::Playlists, &Act::UndoRemove);
        let hint = match key.filter(|_| can_undo) {
            Some(k) => format!(" · press {k} to undo"),
            None => String::new(),
        };
        self.transient(format!("removed {n} track{} from \"{name}\"{hint}", plural(n)));
    }

    fn put_back_removal(&mut self) {
        if self.playlist_edit.undo.is_none() {
            self.transient("nothing to undo".into());
            return;
        }
        if self.refuse_while_loading() || self.edit_busy() {
            return;
        }
        if let Some(Undo { playlist, name, items, again, running }) =
            self.playlist_edit.undo.as_mut()
        {
            *running = true;
            let edit = PlaylistEdit::Restore {
                id: playlist.clone(),
                name: name.clone(),
                items: items.clone(),
                again: *again,
            };
            self.send_edit(edit, "putting back…");
        }
    }

    pub(super) fn restored(&mut self, id: String, name: String, outcome: RestoreOutcome) {
        let n = outcome.restored;
        let undo = &mut self.playlist_edit.undo;
        let retried = undo.as_ref().is_some_and(|u| u.again);
        match undo {
            Some(u) if outcome.error.is_some() => (u.again, u.running) = (true, false),
            _ => *undo = None,
        }
        let at_end = match outcome.left_at_end {
            0 => String::new(),
            k => format!("; {k} at the end"),
        };
        match outcome.error {
            Some(reason) if n == 0 => {
                self.transient_err(format!("could not put back tracks in \"{name}\": {reason}"));
            }
            Some(reason) => self.transient_err(format!(
                "put back {n} track{} in \"{name}\"{at_end}; stopped: {reason}",
                plural(n)
            )),
            None if n == 0 => self.transient(format!(
                "nothing put back: \"{name}\" already has the tracks, or they left the library"
            )),
            None => {
                self.transient(format!("put back {n} track{} in \"{name}\"{at_end}", plural(n)));
            }
        }
        if n > 0 {
            self.playlist_grew(&id, n);
        }
        // Both tries can count the same tracks
        if retried {
            self.request_playlists();
        }
    }
}
