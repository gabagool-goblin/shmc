use super::{
    track_count, App, Confirm, ListRef, PendingClear, QueueAction, ShuffleSnapshot, Tab, Visual,
    MAX_UNDO,
};
use crate::playback::{LoadItem, MpvCmd};
use crate::plex::{AudioInfo, Track};
use crate::ui::keymap::{Act, KeyCtx};
use crate::ui::queue_seq::QueueOutcome;
use crate::ui::scroll::ScrollId;
use std::time::{Duration, Instant};

pub(super) struct PosGuard {
    pub(super) expected: usize,
    pub(super) ignores: u32,
    /// Consume leaves at most two stale events; a reorder is bounded only by `until`.
    pub(super) max_ignores: Option<u32>,
    pub(super) until: Instant,
}

const POS_GUARD_TTL: Duration = Duration::from_secs(2);

impl PosGuard {
    pub(super) fn consume(expected: usize) -> Self {
        Self { expected, ignores: 0, max_ignores: Some(2), until: Instant::now() + POS_GUARD_TTL }
    }

    pub(super) fn reorder(expected: usize) -> Self {
        Self { expected, ignores: 0, max_ignores: None, until: Instant::now() + POS_GUARD_TTL }
    }

    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
}

impl App {
    pub(super) fn apply_queue_outcome(&mut self, outcome: QueueOutcome) {
        match outcome {
            QueueOutcome::Tracks { tracks, confirm, action } => match action {
                QueueAction::Append => self.add_tracks(tracks, confirm),
                QueueAction::Replace => {
                    self.playlist_load = None;
                    self.replace_queue_and_play(tracks, confirm);
                }
                QueueAction::PlayNext => self.play_next_tracks(tracks, confirm),
            },
            QueueOutcome::Streaming { tracks, confirm, load_id, total } => {
                let n = tracks.len();
                if self.start_queue(tracks, confirm, total) {
                    if let Some(l) = self.playlist_load.as_mut().filter(|l| l.id == load_id) {
                        l.landed = true;
                        l.landed_epoch = self.status_epoch;
                        l.loaded = n;
                        l.total = total.max(n);
                    }
                } else {
                    self.cancel_playlist_load();
                }
            }
            QueueOutcome::Radio { tracks, confirm, name, queue } => {
                self.playlist_load = None;
                let random = std::mem::replace(&mut self.random, false);
                if self.replace_queue_and_play(tracks, confirm) {
                    self.begin_radio(name, queue);
                } else {
                    self.random = random;
                }
            }
            QueueOutcome::RadioMore { id, result } => self.apply_radio_more(&id, result),
            QueueOutcome::Restored { tracks, saved } => self.apply_restore(tracks, saved),
            QueueOutcome::Failed(e) => {
                tracing::error!(e);
                self.transient_err(e);
            }
            QueueOutcome::StartMissing => {
                let mut msg = String::from("that track is no longer in the playlist");
                if let Some(key) = self.keymap.first_key(KeyCtx::Playlists, &Act::Activate) {
                    msg.push_str(&format!(
                        "; press {key} on the playlist to play it from the start"
                    ));
                }
                self.transient_err(msg);
            }
        }
    }

    /// Takes a request number, so the tracks land after earlier requests still loading.
    pub(super) fn queue_local(
        &mut self,
        tracks: Vec<Track>,
        confirm: Confirm,
        action: QueueAction,
    ) {
        let outcome = QueueOutcome::Tracks { tracks, confirm, action };
        self.queue_outcome_local(action == QueueAction::Replace, outcome);
    }

    pub(super) fn queue_outcome_local(&mut self, replaces: bool, outcome: QueueOutcome) {
        let id = self.issue_seq(replaces);
        let due = self.queue_seq.deliver(id, outcome);
        if due.is_empty() {
            self.transient("queued after the request that is still loading".into());
            return;
        }
        for o in due {
            self.apply_queue_outcome(o);
        }
    }

    pub fn add_tracks(&mut self, tracks: Vec<Track>, confirm: Confirm) {
        match self.append_playable(tracks) {
            0 => self.transient_err("no playable media for selection".into()),
            n => self.transient(confirm.added(n)),
        }
    }

    pub(super) fn playable(&self, tracks: Vec<Track>) -> (Vec<Track>, Vec<LoadItem>) {
        tracks
            .into_iter()
            .filter_map(|t| {
                let item = self.load_item(&t)?;
                Some((t, item))
            })
            .unzip()
    }

    pub(super) fn load_item(&self, t: &Track) -> Option<LoadItem> {
        Some(LoadItem {
            url: t.stream_url(&self.server, &self.token)?,
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
        })
    }

    fn extend_shuffle_snapshot(&mut self, tracks: &[Track]) {
        if !self.random {
            return;
        }
        match self.shuffle_snapshot.as_mut() {
            Some(snapshot) => snapshot.order.extend_from_slice(tracks),
            None => self.shuffle_snapshot = Some(ShuffleSnapshot { order: tracks.to_vec() }),
        }
    }

    pub(super) fn append_playable(&mut self, tracks: Vec<Track>) -> usize {
        let (playable, items) = self.playable(tracks);
        let n = playable.len();
        if n == 0 {
            return 0;
        }
        self.extend_shuffle_snapshot(&playable);
        self.queue.items.extend(playable);
        self.removed.clear();
        let _ = self.mpv.tx.send(MpvCmd::Append(items));
        self.refilter(ListRef::Queue);
        if self.queue.state.selected().is_none() && self.vis_len(ListRef::Queue) > 0 {
            self.queue.state.select(Some(0));
        }
        n
    }

    pub(super) fn apply_playlist_page(&mut self, load_id: u64, tracks: Vec<Track>, last: bool) {
        let Some(l) = self.playlist_load.as_mut().filter(|l| l.id == load_id && l.landed) else {
            tracing::debug!(load_id, "dropping a page of a superseded playlist load");
            return;
        };
        l.loaded += tracks.len();
        l.total = l.total.max(l.loaded);
        let progress = l.progress();
        let on_screen = l.status_epoch == self.status_epoch;
        let landing = l.landed_epoch == self.status_epoch;
        self.append_playable(tracks);
        if last {
            self.playlist_load = None;
            if on_screen {
                self.dismiss_status();
            }
        } else if on_screen || landing || self.status.is_empty() {
            self.loading_message(format!("loading playlist {progress}"));
        }
    }

    fn loading_message(&mut self, msg: String) {
        self.transient(msg);
        if let Some(l) = &mut self.playlist_load {
            l.status_epoch = self.status_epoch;
        }
    }

    fn cancel_playlist_load(&mut self) {
        if let Some(l) = self.playlist_load.take() {
            l.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub(super) fn issue_seq(&mut self, replaces: bool) -> u64 {
        if replaces {
            self.cancel_playlist_load();
        }
        self.queue_seq.issue(replaces)
    }

    pub(super) fn supersede_queue(&mut self) {
        self.cancel_playlist_load();
        self.queue_seq.supersede();
    }

    pub(super) fn refuse_while_loading(&mut self) -> bool {
        let Some(l) = &self.playlist_load else { return false };
        let msg = if l.landed {
            format!("playlist still loading ({})", l.progress())
        } else {
            "playlist still loading".into()
        };
        self.loading_message(msg);
        true
    }

    pub fn replace_queue_and_play(&mut self, tracks: Vec<Track>, confirm: Confirm) -> bool {
        self.start_queue(tracks, confirm, 0)
    }

    /// `total` is the count to announce when more tracks are still to come.
    fn start_queue(&mut self, tracks: Vec<Track>, confirm: Confirm, total: usize) -> bool {
        let (mut playable, _) = self.playable(tracks);
        let n = playable.len();
        if n == 0 {
            self.transient_err("no playable media for selection".into());
            return false;
        }
        self.radio = None;
        self.restore.seek = None;
        self.restore.unapplied = false;
        self.cancel_resume();
        self.shuffle_new_queue(&mut playable);
        let (playable, items) = self.playable(playable);
        self.queue.items = playable;
        self.removed.clear();
        self.drop_visual(ListRef::Queue);
        self.unpause();
        let _ = self.mpv.tx.send(MpvCmd::Play(items));
        self.awaits_start = true;
        self.current = Some(0);
        self.expect_pos = None;
        self.stopped = false;
        self.position = 0.0;
        self.failed_at = None;
        self.err_streak = 0;
        self.reset_queue_view();
        self.fetch_art_for_current();
        self.fetch_audio_for_current();
        self.transient(confirm.playing(total.max(n)));
        self.follow_queue();
        true
    }

    /// A filter line still being typed stays open, or its next letters would run as keys.
    pub(super) fn reset_queue_view(&mut self) {
        if !self.queue.filter.typing {
            self.queue.filter.clear();
        }
        self.refilter(ListRef::Queue);
        let first = (self.vis_len(ListRef::Queue) > 0).then_some(0);
        self.queue.state.select(first);
    }

    pub fn play_next_tracks(&mut self, tracks: Vec<Track>, confirm: Confirm) {
        let (playable, items) = self.playable(tracks);
        let n = playable.len();
        if n == 0 {
            self.transient_err("no playable media for selection".into());
            return;
        }
        if self.queue.items.is_empty() && self.current.is_none() {
            self.replace_queue_and_play(playable, confirm);
            return;
        }
        // `current` can be one past the end after a consume, before mpv corrects it
        let index = self.current.map_or(0, |c| (c + 1).min(self.queue.items.len()));
        let append_at = self.queue.items.len();
        self.expect_pos = None;
        self.extend_shuffle_snapshot(&playable);
        let on_screen = (self.tab == Tab::Queue).then(|| self.real_at(ListRef::Queue)).flatten();
        let _ = self.mpv.tx.send(MpvCmd::Insert { index, append_at, items });
        self.queue.items.splice(index..index, playable);
        self.removed.clear();
        self.failed_at = None;
        self.refilter(ListRef::Queue);
        match on_screen {
            Some(cursor) => self.keep_rows_over_insert(cursor, index, n),
            None => {
                self.drop_visual(ListRef::Queue);
                self.select_queue_row(index);
            }
        }
        self.transient(format!("queued next: {}", track_count(n)));
    }

    /// A selection with the new tracks inside it ends, or `d` would remove them too.
    fn keep_rows_over_insert(&mut self, cursor: usize, index: usize, n: usize) {
        let shifted = |i: usize| if i >= index { i + n } else { i };
        self.visual = self.visual.and_then(|v| {
            if v.list != ListRef::Queue {
                return Some(v);
            }
            let split = (v.anchor >= index) != (cursor >= index);
            let shown = (index..index + n).any(|i| self.queue.filter.cursor_of(i).is_some());
            (!(split && shown)).then(|| Visual { anchor: shifted(v.anchor), ..v })
        });
        self.select_queue_row(shifted(cursor));
    }

    /// The cursor counts filtered rows, so a hidden row keeps the old cursor, clamped.
    fn select_queue_row(&mut self, real: usize) {
        let vis = self.vis_len(ListRef::Queue);
        if vis == 0 {
            self.queue.state.select(None);
            return;
        }
        let sel = self
            .queue
            .filter
            .cursor_of(real)
            .unwrap_or_else(|| self.queue.state.selected().unwrap_or(0));
        self.queue.state.select(Some(sel.min(vis - 1)));
    }

    pub fn play_queue_index(&mut self, idx: usize) {
        if idx >= self.queue.items.len() {
            return;
        }
        self.unpause();
        self.start_queue_index(idx);
    }

    fn unpause(&mut self) {
        let _ = self.mpv.tx.send(MpvCmd::SetPause { paused: false });
        self.paused = false;
    }

    pub(super) fn start_queue_index(&mut self, idx: usize) {
        if idx >= self.queue.items.len() {
            return;
        }
        self.cancel_resume();
        let _ = self.mpv.tx.send(MpvCmd::PlayIndex(idx));
        self.awaits_start = true;
        self.position = 0.0;
        self.current = Some(idx);
        self.expect_pos = None;
        self.stopped = false;
        self.failed_at = None;
        self.err_streak = 0;
        if !self.selecting_in_queue() {
            self.select_queue_row(idx);
        }
        self.fetch_art_for_current();
        self.fetch_audio_for_current();
        self.follow_queue();
    }

    fn shifted(i: usize, from: usize, to: usize) -> usize {
        if i == from {
            to
        } else if from < i && to >= i {
            i - 1
        } else if from > i && to <= i {
            i + 1
        } else {
            i
        }
    }

    pub(super) fn move_queue(&mut self, dir: i32) {
        if self.random {
            self.transient("turn shuffle off to reorder".into());
            return;
        }
        if self.queue.filter.is_active() {
            self.transient("clear the queue filter to reorder".into());
            return;
        }
        let Some(from) = self.real_at(ListRef::Queue) else { return };
        let to = if dir < 0 { from.checked_sub(1) } else { Some(from + 1) };
        let Some(to) = to.filter(|t| *t < self.queue.items.len()) else {
            self.put_back_paused_notice();
            return;
        };
        self.pause_queue_follow();
        let item = self.queue.items.remove(from);
        self.queue.items.insert(to, item);
        self.removed.clear();
        self.drop_visual(ListRef::Queue);
        self.expect_pos = None;
        let _ = self.mpv.tx.send(MpvCmd::Move { from, to });
        if let Some(c) = self.current {
            self.current = Some(Self::shifted(c, from, to));
        }
        if let Some(f) = self.failed_at {
            self.failed_at = Some(Self::shifted(f, from, to));
        }
        self.refilter(ListRef::Queue);
        self.queue.state.select(Some(to.min(self.vis_len(ListRef::Queue).saturating_sub(1))));
    }

    pub(super) fn start_visual(&mut self) {
        let l = self.active_list();
        if !matches!(
            l,
            ListRef::Queue
                | ListRef::BTracks
                | ListRef::PlItems
                | ListRef::SearchDetail
                | ListRef::DTracks
        ) {
            self.transient("visual mode works in track lists".into());
            return;
        }
        if self.cursor_of(l).is_none() {
            return;
        }
        let Some(anchor) = self.real_at(l) else { return };
        self.visual = Some(Visual { list: l, anchor });
        let ctx = self.key_ctx();
        let acts: &[(&Act, &str)] = if l == ListRef::Queue {
            &[(&Act::RemoveFromQueue, "remove")]
        } else if l == ListRef::PlItems {
            &[
                (&Act::AddToQueue, "add"),
                (&Act::PlayNext, "insert"),
                (&Act::Activate, "play"),
                (&Act::RemoveFromQueue, "remove"),
            ]
        } else {
            &[(&Act::AddToQueue, "add"), (&Act::PlayNext, "insert"), (&Act::Activate, "play")]
        };
        let mut hint = String::from("visual: move to select");
        for (act, label) in acts {
            if let Some(key) = self.keymap.first_key(ctx, act) {
                hint.push_str(&format!(" · {key} {label}"));
            }
        }
        hint.push_str(" · Esc cancel");
        self.transient(hint);
    }

    pub(super) fn selecting_in_queue(&self) -> bool {
        self.visual.is_some_and(|v| v.list == ListRef::Queue)
    }

    pub(super) fn drop_visual(&mut self, l: ListRef) {
        if self.visual.is_some_and(|v| v.list == l) {
            self.visual = None;
        }
    }

    /// Inclusive visible rows; None while the anchor is filtered out or in another list.
    pub fn visual_range(&self) -> Option<(usize, usize)> {
        let v = self.visual?;
        if v.list != self.active_list() {
            return None;
        }
        let a = match self.filter(v.list) {
            Some(f) => f.cursor_of(v.anchor)?,
            None => (v.anchor < self.total_len(v.list)).then_some(v.anchor)?,
        };
        let c = self.cursor_of(v.list)?;
        Some((a.min(c), a.max(c)))
    }

    pub(super) fn remove_visual_range(&mut self) {
        let Some((lo, hi)) = self.visual_range() else {
            self.visual = None;
            return;
        };
        let len = self.queue.items.len();
        let indices: Vec<usize> = (lo..=hi).map(|fi| self.queue.filter.real(fi, len)).collect();
        self.remove_indices(&indices);
    }

    pub(super) fn queue_visual_range(&mut self, action: QueueAction) {
        if action != QueueAction::Replace && self.refuse_while_loading() {
            return;
        }
        let Some((lo, hi)) = self.visual_range() else {
            self.visual = None;
            return;
        };
        let Some(l) = self.visual.map(|v| v.list) else { return };
        let (items, filter) = match (l, self.search.detail.as_ref()) {
            (ListRef::BTracks, _) => {
                (&self.browser.tracks.items, Some(&self.browser.tracks.filter))
            }
            (ListRef::PlItems, _) => {
                (&self.playlists.tracks.items, Some(&self.playlists.tracks.filter))
            }
            (ListRef::SearchDetail, Some(d)) => (&d.tracks, None),
            (ListRef::DTracks, _) => (self.discover.tracks(), None),
            _ => return,
        };
        let tracks: Vec<Track> = (lo..=hi)
            .map(|fi| items[filter.map_or(fi, |f| f.real(fi, items.len()))].clone())
            .collect();
        self.visual = None;
        let confirm = match tracks.as_slice() {
            [t] => Confirm::Track { title: t.title.clone() },
            _ => Confirm::Tracks,
        };
        self.queue_local(tracks, confirm, action);
    }

    pub fn remove_from_queue(&mut self, idx: usize) {
        self.remove_indices(&[idx]);
    }

    /// `indices`: ascending, unique, real queue indices.
    fn remove_indices(&mut self, indices: &[usize]) {
        if indices.is_empty() || indices.last().is_some_and(|&i| i >= self.queue.items.len()) {
            return;
        }
        self.drop_visual(ListRef::Queue);
        if self.removed.len() == MAX_UNDO {
            self.removed.remove(0);
        }
        let mut next = indices.iter().peekable();
        let (batch, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.queue.items)
            .into_iter()
            .enumerate()
            .partition(|(i, _)| next.next_if_eq(&i).is_some());
        self.queue.items = kept.into_iter().map(|(_, t)| t).collect();
        self.removed.push(batch);
        // descending: each index is still valid when mpv gets to it
        for &i in indices.iter().rev() {
            let _ = self.mpv.tx.send(MpvCmd::Remove(i));
        }
        self.failed_at = None;
        self.expect_pos = None;
        let first_row = indices
            .first()
            .and_then(|&i| self.queue.filter.cursor_of(i))
            .or(self.queue.state.selected())
            .unwrap_or(0);
        let mut resume = None;
        if let Some(c) = self.current {
            let below = indices.iter().filter(|&&i| i < c).count();
            if indices.binary_search(&c).is_ok() {
                // mpv stops when its playing entry goes; hand over to the one now in the slot
                self.current = None;
                resume = Some(c - below);
            } else {
                self.current = Some(c - below);
                if below >= 2 {
                    self.expect_pos = Some(PosGuard::reorder(c - below));
                }
            }
        }
        self.refilter(ListRef::Queue);
        let vis = self.vis_len(ListRef::Queue);
        if vis == 0 {
            self.queue.state.select(None);
        } else {
            self.queue.state.select(Some(first_row.min(vis - 1)));
        }
        if let Some(idx) = resume {
            if idx < self.queue.items.len() {
                let _ = self.mpv.tx.send(MpvCmd::PlayIndex(idx));
                self.awaits_start = true;
                self.current = Some(idx);
                self.stopped = false;
                self.failed_at = None;
                self.err_streak = 0;
                self.fetch_art_for_current();
                self.fetch_audio_for_current();
                self.follow_queue();
            } else {
                self.position = 0.0;
                self.duration = 0.0;
                self.stopped = true;
                self.audio = AudioInfo::default();
            }
        }
    }

    pub fn undo_remove(&mut self) {
        let Some(batch) = self.removed.last() else {
            self.transient("nothing to undo".into());
            return;
        };
        let Some(items) = batch.iter().map(|(_, t)| self.load_item(t)).collect::<Option<Vec<_>>>()
        else {
            self.transient_err("cannot restore: no playable media".into());
            return;
        };
        let Some(batch) = self.removed.pop() else { return };
        self.drop_visual(ListRef::Queue);
        self.expect_pos = None;
        self.failed_at = None;
        let old_current = self.current;
        let first_index = batch[0].0.min(self.queue.items.len());
        let mut start = 0;
        while start < batch.len() {
            let mut end = start + 1;
            while end < batch.len() && batch[end].0 == batch[end - 1].0 + 1 {
                end += 1;
            }
            let len = self.queue.items.len();
            let index = batch[start].0.min(len);
            let _ = self.mpv.tx.send(MpvCmd::Insert {
                index,
                append_at: len,
                items: items[start..end].to_vec(),
            });
            self.queue.items.splice(index..index, batch[start..end].iter().map(|(_, t)| t.clone()));
            if let Some(c) = self.current {
                if index <= c {
                    self.current = Some(c + (end - start));
                }
            }
            start = end;
        }
        if let (Some(old), Some(new)) = (old_current, self.current) {
            if new - old >= 2 {
                self.expect_pos = Some(PosGuard::reorder(new));
            }
        }
        self.refilter(ListRef::Queue);
        self.select_queue_row(first_index);
        if batch.len() == 1 {
            self.transient(format!("restored: {}", batch[0].1.title));
        } else {
            self.transient(format!("restored {} tracks", batch.len()));
        }
    }

    pub(super) fn consume_finished(&mut self, idx: usize) {
        if idx >= self.queue.items.len() {
            return;
        }
        self.removed.clear();
        let selection = self.visual.filter(|v| v.list == ListRef::Queue).and_then(|v| {
            let rows = (self.queue.filter.cursor_of(v.anchor)?, self.queue.state.selected()?);
            Some((rows, self.queue.filter.cursor_of(idx)))
        });
        let sel_real = self.real_at(ListRef::Queue);
        self.queue.items.remove(idx);
        self.failed_at = None;
        let _ = self.mpv.tx.send(MpvCmd::Remove(idx));

        self.refilter(ListRef::Queue);
        if let Some(r) = sel_real.filter(|&r| r != idx) {
            let moved = if r > idx { r - 1 } else { r };
            if let Some(c) = self.queue.filter.cursor_of(moved) {
                self.queue.state.select(Some(c));
            }
        }
        if self.selecting_in_queue() {
            self.visual = None;
            if let Some((rows, finished)) = selection {
                self.reselect_without(rows, finished);
            }
        }

        let next = if idx < self.queue.items.len() {
            Some(idx)
        } else if self.loop_playlist && !self.queue.items.is_empty() {
            Some(0)
        } else {
            None
        };
        self.expect_pos = next.map(PosGuard::consume);
        match next {
            Some(i) => {
                self.current = Some(i);
                self.stopped = false;
                self.position = 0.0;
                self.duration = 0.0;
                self.fetch_art_for_current();
                self.fetch_audio_for_current();
                self.follow_queue();
            }
            None => {
                self.current = None;
                self.stopped = true;
                self.position = 0.0;
                self.duration = 0.0;
                self.audio = AudioInfo::default();
            }
        }

        let vis = self.vis_len(ListRef::Queue);
        if vis == 0 {
            self.queue.state.select(None);
        } else {
            let sel = self.queue.state.selected().unwrap_or(0).min(vis - 1);
            self.queue.state.select(Some(sel));
        }
    }

    /// Selects what is left of the visible rows `anchor` to `cursor` after row `gone` went.
    fn reselect_without(&mut self, (anchor, cursor): (usize, usize), gone: Option<usize>) {
        if gone == Some(anchor) && anchor == cursor {
            return;
        }
        let lower = anchor.max(cursor);
        let moved = |row: usize| match gone {
            Some(g) if row > g || (row == g && row == lower) => row - 1,
            _ => row,
        };
        let anchor = self.queue.filter.real(moved(anchor), self.queue.items.len());
        self.visual = Some(Visual { list: ListRef::Queue, anchor });
        self.queue.state.select(Some(moved(cursor)));
    }

    pub(super) fn is_clear_key(&self, id: &str) -> bool {
        self.keymap.is_context_key(KeyCtx::Queue, id)
            && self.keymap.lookup(KeyCtx::Queue, id) == Some(&Act::ClearQueue)
    }

    /// Terminals can send a held key as separate presses.
    pub(super) fn clear_key_held(&mut self, id: &str) -> bool {
        let clear_key = self.is_clear_key(id);
        let lapses = Duration::from_secs(self.confirm_timeout_secs);
        let Some(p) = self.pending_clear.as_mut().filter(|p| p.asked_at.elapsed() < lapses) else {
            return false;
        };
        clear_key
            && std::mem::replace(&mut p.key_at, Instant::now()).elapsed() < self.clear_key_rest
    }

    pub(super) fn ask_clear_queue(&mut self) {
        if self.queue.items.is_empty() {
            // nothing to lose, but a replace still loading must go
            self.supersede_queue();
            self.clear_queue();
            return;
        }
        self.pending_playlist = None;
        let now = Instant::now();
        self.pending_clear = Some(PendingClear { asked_at: now, key_at: now });
        self.show_question(self.clear_question());
    }

    pub(super) fn clear_question(&self) -> String {
        let key = self
            .keymap
            .first_key(KeyCtx::Queue, &Act::ClearQueue)
            .unwrap_or_else(|| ":clear".into());
        let size = match self.queue.items.len() {
            0 => "now empty".into(),
            n => track_count(n),
        };
        format!(
            "clear the queue ({size})? press y, or {key} again after 2 seconds · any other key cancels"
        )
    }

    pub fn clear_queue(&mut self) {
        self.radio = None;
        self.restore.unapplied = false;
        self.cancel_resume();
        self.queue.items.clear();
        self.shuffle_snapshot = None;
        self.removed.clear();
        self.drop_visual(ListRef::Queue);
        self.expect_pos = None;
        self.scroll.clear_top(ScrollId::Queue);
        self.current = None;
        self.stopped = true;
        self.position = 0.0;
        self.duration = 0.0;
        self.queue.state.select(None);
        self.refilter(ListRef::Queue);
        // a bare `playlist-clear` leaves mpv playing the loaded entry
        let _ = self.mpv.tx.send(MpvCmd::Stop);
        let _ = self.mpv.tx.send(MpvCmd::Clear);
        self.art.clear();
        self.audio = AudioInfo::default();
        self.cava_frame = vec![0; crate::playback::cava::BARS];
        self.failed_at = None;
        self.err_streak = 0;
        self.transient("queue cleared".into());
    }
}
