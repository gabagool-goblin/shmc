//! Reordering tracks in a playlist; a move is saved once the presses stop.

use super::playlist_edit::{now_secs, BUSY};
use super::{App, ListRef, Msg, PlaylistsCol};
use crate::playback::MpvCmd;
use crate::plex::playlist_edit::{Change, PlaylistEdit};
use crate::plex::Track;
use std::collections::HashSet;
use tokio::sync::mpsc::{error::TryRecvError, UnboundedReceiver};

const MOVE_DELAY_MS: u64 = 500;

pub(super) struct PendingMove {
    id: String,
    name: String,
    item: String,
    after: Option<String>,
    before: Vec<Track>,
}

#[derive(Default)]
pub(super) struct Moves {
    pending: Option<PendingMove>,
    epoch: u64,
    /// The playlist whose move Plex has not answered yet.
    pub(super) in_flight: Option<String>,
    /// An edit made while a move was in flight; sent after its reply.
    pub(super) queued: Option<PlaylistEdit>,
    reload: Option<String>,
    /// The rows before the move in flight, put back if it fails.
    before: Vec<Track>,
}

impl App {
    pub(super) fn move_playlist_track(&mut self, dir: i32) {
        if self.playlists.focus == PlaylistsCol::List {
            return;
        }
        let Some(id) = self.playlists.tracks_for.clone() else { return };
        let playlist = self.playlists.list.items.iter().find(|p| p.rating_key == id);
        let Some((name, smart)) = playlist.map(|p| (p.title.clone(), p.smart)) else { return };
        if smart {
            self.smart_refusal(&name);
            return;
        }
        if self.refuse_while_loading() {
            return;
        }
        if self.playlists.tracks.filter.is_active() {
            self.transient_err("clear the filter to reorder".into());
            return;
        }
        if self.removing_or_undoing(&id) {
            self.transient_err(BUSY.into());
            return;
        }
        let Some(from) = self.real_at(ListRef::PlItems) else { return };
        let rows = &self.playlists.tracks.items;
        let item = rows[from].playlist_item_id.clone();
        let other = |p: &PendingMove| p.id != id || Some(&p.item) != item.as_ref();
        if self.playlist_edit.moves.pending.as_ref().is_some_and(other) {
            if self.edit_running() {
                self.transient_err(BUSY.into());
                return;
            }
            self.send_pending_move();
        }
        let rows = &self.playlists.tracks.items;
        let to = if dir < 0 {
            let Some(to) = from.checked_sub(1) else { return };
            to
        } else if from + 1 < rows.len() {
            from + 1
        } else {
            if self.playlists.tracks_total.is_some_and(|t| t > rows.len()) {
                self.transient_err(format!("only the first {} tracks are shown", rows.len()));
            }
            return;
        };
        let above = if dir < 0 { to.checked_sub(1) } else { Some(to) };
        let after = match above {
            None => Some(None),
            Some(a) => rows[a].playlist_item_id.clone().map(Some),
        };
        let (Some(item), Some(after)) = (item, after) else {
            self.transient_err("Plex gave no item id for this track".into());
            return;
        };
        let before = match self.playlist_edit.moves.pending.take() {
            Some(p) => p.before,
            None => self.playlists.tracks.items.clone(),
        };
        self.playlists.tracks.items.swap(from, to);
        if let Some(cached) = self.playlists.preview_cache.get_mut(&id) {
            if from.max(to) < cached.len() {
                cached.swap(from, to);
            }
        }
        self.playlists.tracks.state.select(Some(to));
        self.forget_undo_of(&id);
        self.playlist_edit.moves.pending = Some(PendingMove { id, name, item, after, before });
        self.playlist_edit.moves.epoch = self.playlist_edit.moves.epoch.wrapping_add(1);
        let (tx, epoch) = (self.msg_tx.clone(), self.playlist_edit.moves.epoch);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(MOVE_DELAY_MS));
            let _ = tx.send(Msg::PlaylistMoveDue { epoch });
        });
    }

    pub(super) fn forget_move_in(&mut self, id: &str) {
        self.playlist_edit.moves.pending.take_if(|p| p.id == id);
    }

    /// Keeps a pending move clear of tracks removed before it is sent.
    pub(super) fn trim_pending_move(&mut self, id: &str, gone: &HashSet<&str>) {
        let pending = &mut self.playlist_edit.moves.pending;
        let Some(p) = pending.as_mut().filter(|p| p.id == id) else { return };
        if gone.contains(p.item.as_str()) {
            *pending = None;
            return;
        }
        if p.after.as_deref().is_some_and(|a| gone.contains(a)) {
            // The other tracks keep their order, so the rows from before the move will do
            let others = p.before.iter().filter_map(|t| t.playlist_item_id.as_deref());
            let above =
                others.filter(|i| *i != p.item).take_while(|i| Some(*i) != p.after.as_deref());
            p.after = above.filter(|i| !gone.contains(i)).last().map(String::from);
        }
        p.before.retain(|t| !t.playlist_item_id.as_deref().is_some_and(|i| gone.contains(i)));
    }

    pub(super) fn move_due(&mut self, epoch: u64) {
        if epoch == self.playlist_edit.moves.epoch {
            self.send_pending_move();
        }
    }

    pub(super) fn send_pending_move(&mut self) {
        if self.edit_running() {
            return;
        }
        if let Some(PendingMove { id, name, item, after, before }) =
            self.playlist_edit.moves.pending.take()
        {
            self.playlist_edit.moves.before = before;
            self.playlist_edit.moves.in_flight = Some(id.clone());
            self.dispatch_edit(PlaylistEdit::Move { id, name, item, after });
        }
    }

    /// Rows read before a move reached Plex would undo it on screen; they are read again after.
    pub(super) fn reload_held(&mut self, id: &str) -> bool {
        let m = &mut self.playlist_edit.moves;
        let moving =
            m.in_flight.as_deref() == Some(id) || m.pending.as_ref().is_some_and(|p| p.id == id);
        if moving {
            m.reload = Some(id.to_string());
        }
        moving
    }

    pub(super) fn moved(&mut self, id: String, name: String, outcome: Change) {
        let m = &mut self.playlist_edit.moves;
        m.in_flight = None;
        let before = std::mem::take(&mut m.before);
        let reason = match outcome {
            Change::Done => {
                if let Some(p) = self.playlists.list.items.iter_mut().find(|p| p.rating_key == id) {
                    p.updated_at = Some(now_secs());
                }
                self.reload_playlists_after_edit();
                let m = &mut self.playlist_edit.moves;
                let more = m.pending.as_ref().is_some_and(|p| p.id == id);
                if !more && m.reload.as_deref() == Some(id.as_str()) {
                    m.reload = None;
                    self.refresh_playlist_preview(&id);
                }
                return;
            }
            Change::Missing => format!("a track moved in \"{name}\" is no longer there"),
            Change::Failed(reason) => {
                format!("could not move the track in \"{name}\": {reason}")
            }
        };
        if self.playlist_edit.moves.pending.as_ref().is_some_and(|p| p.id == id) {
            self.playlist_edit.moves.pending = None;
        }
        self.playlist_edit.moves.reload = None;
        self.move_failed_before_removal(&id, &before);
        if self.playlists.tracks_for.as_deref() == Some(id.as_str()) && !before.is_empty() {
            let kept = self.highlighted_playlist_row();
            self.playlists.tracks.items = before;
            self.drop_visual(ListRef::PlItems);
            self.refilter(ListRef::PlItems);
            let row = self.playlist_row_of(kept);
            self.playlists.tracks.state.select(row);
        }
        self.transient_err(reason);
        self.refresh_playlist_preview(&id);
    }

    /// Waits up to `limit` with mpv paused; false if a change failed or got no answer.
    pub fn finish_playlist_edits(
        &mut self,
        rx: &mut UnboundedReceiver<Msg>,
        limit: std::time::Duration,
    ) -> bool {
        self.should_quit = true;
        self.release_lists();
        self.send_pending_move();
        let deadline = std::time::Instant::now() + limit;
        let left = |a: &App| {
            a.edit_running()
                || a.playlist_edit.moves.pending.is_some()
                || a.add_reading()
                || a.rating_running()
        };
        if left(self) {
            let _ = self.mpv.tx.send(MpvCmd::SetPause { paused: true });
        }
        let mut failed = false;
        while left(self) && std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok(
                    msg @ (Msg::PlaylistEdited(_)
                    | Msg::PlaylistSaved(_)
                    | Msg::Rated { .. }
                    | Msg::RatingFailed { .. }
                    | Msg::AddTracksResolved { .. }),
                ) => {
                    let rated = match &msg {
                        Msg::RatingFailed { rating_key, .. } => Some(rating_key.clone()),
                        _ => None,
                    };
                    self.status_error = false;
                    self.handle_msg(msg);
                    let sent_again = rated.is_some_and(|key| self.rating_running_for(&key));
                    failed |= self.status_error && !sent_again;
                }
                Ok(_) => {}
                Err(TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(TryRecvError::Disconnected) => break,
            }
        }
        !failed && !left(self)
    }
}
