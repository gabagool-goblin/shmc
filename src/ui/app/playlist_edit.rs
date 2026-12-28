//! Creating and editing Plex playlists: `:save`, the `:add` picker and the replies to changes.

use super::input::has_ctrl_or_alt;
use super::playlist_move::Moves;
use super::playlist_remove::Undo;
use super::{App, ListRef, PlexCmd};
use crate::plex::playlist_edit::{AddOutcome, EditReply, PlaylistEdit};
use crate::plex::{HitKind, Playlist, Track};
use crate::ui::filter;
use crate::ui::filter::ListFilter;
use crate::ui::theme;
use crossterm::event::{KeyCode, KeyEvent};
use std::time::{Duration, Instant};

pub(super) const BUSY: &str = "a playlist change is still running";

#[derive(Default)]
pub(super) struct PlaylistEditor {
    picker: Option<Picker>,
    question: Option<Question>,
    pub(super) busy: bool,
    pub(super) undo: Option<Undo>,
    kept_row: Option<(String, usize, Option<String>)>,
    pub(super) moves: Moves,
    add_epoch: u64,
    adding: Option<PendingAdd>,
}

enum Target {
    Existing { id: String, name: String },
    Create { name: String },
}

struct PendingAdd {
    epoch: u64,
    target: Target,
}

enum Lookup {
    Found { id: String, name: String },
    Missing,
    Refused,
}

pub(super) struct Collection {
    kind: AddKind,
    key: String,
    label: String,
    section: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    Album,
    Artist,
}

impl AddKind {
    fn word(self) -> &'static str {
        match self {
            Self::Album => "album",
            Self::Artist => "artist",
        }
    }
}

/// Row 0 of the picker is the new-playlist row; `cursor` counts it.
struct Picker {
    keys: Vec<String>,
    label: Option<String>,
    reading: Option<(u64, AddKind)>,
    text: String,
    cursor: usize,
    naming: bool,
}

struct Question {
    ask: Ask,
    armed_at: Instant,
}

pub(super) enum Ask {
    Create { name: String, keys: Vec<String> },
    ReadThenCreate { name: String, collection: Collection },
    Delete { id: String, name: String },
}

pub struct PickerRow {
    pub label: String,
    pub count: Option<u32>,
}

pub struct PickerView {
    pub tracks: usize,
    pub label: Option<String>,
    pub text: String,
    pub naming: bool,
    pub rows: Vec<PickerRow>,
    pub cursor: usize,
    pub shown: usize,
    pub total: usize,
    pub error: Option<String>,
}

pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn create_question(name: &str) -> String {
    format!("no playlist named \"{name}\": y creates it · any other key cancels")
}

pub(super) fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

impl App {
    fn track_rows(&self, l: ListRef) -> Option<(&[Track], Option<&ListFilter>)> {
        match l {
            ListRef::Queue => Some((&self.queue.items, Some(&self.queue.filter))),
            ListRef::BTracks => {
                Some((&self.browser.tracks.items, Some(&self.browser.tracks.filter)))
            }
            ListRef::PlItems => {
                Some((&self.playlists.tracks.items, Some(&self.playlists.tracks.filter)))
            }
            ListRef::SearchDetail => self.search.detail.as_ref().map(|d| (&d.tracks[..], None)),
            ListRef::DTracks => Some((self.discover.tracks(), None)),
            _ => None,
        }
    }

    fn tracks_to_add(&mut self) -> Vec<String> {
        let range = self.visual_range();
        let list = self.active_list();
        let ranged = range.and_then(|(lo, hi)| {
            let (items, filter) = self.track_rows(list)?;
            Some(
                (lo..=hi)
                    .filter_map(|fi| items.get(filter.map_or(fi, |f| f.real(fi, items.len()))))
                    .map(|t| t.rating_key.clone())
                    .collect::<Vec<_>>(),
            )
        });
        if let Some(keys) = ranged {
            self.visual = None;
            return keys;
        }
        self.highlighted_track().map(|(key, _, _)| vec![key]).unwrap_or_default()
    }

    pub(super) fn playlists_read_only(&mut self) -> bool {
        if !self.allow_writes {
            self.transient("playlists are read-only: turn on plex.allow_writes".into());
        }
        !self.allow_writes
    }

    pub(super) fn add_reading(&self) -> bool {
        self.playlist_edit.adding.is_some()
    }

    pub(super) fn edit_in_flight(&self) -> bool {
        self.playlist_edit.busy || self.playlist_edit.moves.in_flight.is_some()
    }

    pub(super) fn edit_running(&self) -> bool {
        self.playlist_edit.busy || self.saving
    }

    pub(super) fn edit_blocked(&self) -> bool {
        let m = &self.playlist_edit.moves;
        let waits = m.in_flight.is_some() && m.queued.is_none();
        self.saving || self.add_reading() || (self.playlist_edit.busy && !waits)
    }

    /// Sends a pending move first, so edits reach Plex in order; one edit may wait behind it.
    pub(super) fn edit_busy(&mut self) -> bool {
        self.send_pending_move();
        let busy = self.edit_blocked();
        if busy {
            self.transient_err(BUSY.into());
        }
        busy
    }

    fn picker_matches(&self, text: &str) -> (Vec<&Playlist>, usize) {
        let mut all: Vec<&Playlist> =
            self.playlists.list.items.iter().filter(|p| !p.smart).collect();
        let total = all.len();
        all.retain(|p| filter::matches(&p.title, text));
        all.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        (all, total)
    }

    pub fn playlist_picker(&self) -> Option<PickerView> {
        let p = self.playlist_edit.picker.as_ref()?;
        let (matches, total) = self.picker_matches(&p.text);
        let label = if p.text.trim().is_empty() {
            format!("+ New playlist{}", theme::ellipsis())
        } else {
            format!("+ New playlist \"{}\"", p.text.trim())
        };
        let mut rows = vec![PickerRow { label, count: None }];
        rows.extend(
            matches.iter().map(|m| PickerRow { label: m.title.clone(), count: m.item_count }),
        );
        Some(PickerView {
            tracks: p.keys.len(),
            label: p.label.clone(),
            text: p.text.clone(),
            naming: p.naming,
            cursor: p.cursor.min(rows.len() - 1),
            shown: matches.len(),
            rows,
            total,
            error: (self.status_error && !self.status.is_empty()).then(|| self.status.clone()),
        })
    }

    pub(super) fn has_playlist_question(&self) -> bool {
        self.playlist_edit.question.is_some()
    }

    pub(super) fn add_command(&mut self, name: &str) {
        if self.playlists_read_only() {
            return;
        }
        let keys = self.tracks_to_add();
        if keys.is_empty() {
            match self.highlighted_collection() {
                Some(c) => self.add_collection(c, name),
                None => self.transient_err("no track to add".into()),
            }
            return;
        }
        if self.edit_busy() {
            return;
        }
        if name.is_empty() {
            self.open_picker(keys, None, None);
        } else {
            self.add_by_name(name, keys);
        }
    }

    fn highlighted_collection(&self) -> Option<Collection> {
        let list = self.active_list();
        let real = self.real_at(list)?;
        let (kind, key, label, section) = match list {
            ListRef::BArtists => {
                let a = self.browser.artists.items.get(real)?;
                (AddKind::Artist, a.rating_key.clone(), a.title.clone(), None)
            }
            ListRef::BAlbums => {
                let a = self.browser.albums.items.get(real)?;
                (AddKind::Album, a.rating_key.clone(), a.title.clone(), None)
            }
            ListRef::Search => {
                let hit = self.search.hits.get(real)?;
                let (kind, label) = match hit.kind {
                    HitKind::Album => (AddKind::Album, hit.title.clone()),
                    HitKind::Artist => (AddKind::Artist, hit.artist.clone()),
                    HitKind::Track => return None,
                };
                (kind, hit.rating_key.clone(), label, hit.section.clone())
            }
            ListRef::DItems => {
                let (kind, key, label) = self.highlighted_discover_collection()?;
                (kind, key, label, None)
            }
            _ => return None,
        };
        Some(Collection { kind, key, label, section })
    }

    fn add_collection(&mut self, c: Collection, name: &str) {
        if name.is_empty() {
            if self.edit_busy() {
                return;
            }
            let epoch = self.send_read(c.kind, c.key, c.section);
            self.open_picker(Vec::new(), Some(c.label), Some((epoch, c.kind)));
            return;
        }
        match self.lookup_playlist(name) {
            Lookup::Found { id, name } => {
                if self.edit_busy() {
                    return;
                }
                let epoch = self.send_read(c.kind, c.key, c.section);
                let target = Target::Existing { id, name };
                self.playlist_edit.adding = Some(PendingAdd { epoch, target });
            }
            Lookup::Missing => {
                let ask = Ask::ReadThenCreate { name: name.to_string(), collection: c };
                self.ask(ask, create_question(name));
            }
            Lookup::Refused => {}
        }
    }

    fn send_read(&mut self, kind: AddKind, key: String, section: Option<String>) -> u64 {
        self.playlist_edit.add_epoch += 1;
        let epoch = self.playlist_edit.add_epoch;
        let _ = self.plex.tx.send(PlexCmd::ResolveAddTracks { epoch, key, kind, section });
        self.transient(format!("reading {}{}", kind.word(), theme::ellipsis()));
        epoch
    }

    pub(super) fn add_tracks_resolved(&mut self, epoch: u64, result: Result<Vec<String>, String>) {
        let reading = self.playlist_edit.picker.as_ref().and_then(|p| p.reading);
        if reading.is_some_and(|(e, _)| e == epoch) {
            match result {
                Ok(keys) if !keys.is_empty() => self.picker_mut(|p| {
                    p.keys = keys;
                    p.reading = None;
                }),
                other => {
                    self.playlist_edit.picker = None;
                    self.transient_err(other.err().unwrap_or_else(|| "no track to add".into()));
                }
            }
            return;
        }
        let Some(pending) = self.playlist_edit.adding.take_if(|p| p.epoch == epoch) else { return };
        match result {
            Err(e) => self.transient_err(e),
            Ok(keys) if keys.is_empty() => self.transient_err("no track to add".into()),
            Ok(keys) => {
                if self.playlists_read_only() || self.edit_busy() {
                    return;
                }
                match pending.target {
                    Target::Existing { id, name } => self.send_add(id, name, keys),
                    Target::Create { name } => self.create_playlist(name, keys),
                }
            }
        }
    }

    fn open_picker(
        &mut self,
        keys: Vec<String>,
        label: Option<String>,
        reading: Option<(u64, AddKind)>,
    ) {
        if self.playlists.list.items.is_empty() {
            self.request_playlists();
        }
        self.pending_playlist = None;
        self.pending_clear = None;
        let first = self.first_row("");
        self.playlist_edit.picker = Some(Picker {
            keys,
            label,
            reading,
            text: String::new(),
            cursor: first,
            naming: false,
        });
    }

    fn first_row(&self, text: &str) -> usize {
        usize::from(!self.picker_matches(text).0.is_empty())
    }

    fn lookup_playlist(&mut self, name: &str) -> Lookup {
        let wanted = name.to_lowercase();
        let found: Vec<&Playlist> =
            self.playlists.list.items.iter().filter(|p| p.title.to_lowercase() == wanted).collect();
        match found.as_slice() {
            [] => Lookup::Missing,
            [p] if p.smart => {
                let title = p.title.clone();
                self.smart_refusal(&title);
                Lookup::Refused
            }
            [p] => Lookup::Found { id: p.rating_key.clone(), name: p.title.clone() },
            many => {
                self.transient_err(format!(
                    "{} playlists are named \"{name}\"; :add without a name picks one",
                    many.len()
                ));
                Lookup::Refused
            }
        }
    }

    fn add_by_name(&mut self, name: &str, keys: Vec<String>) {
        match self.lookup_playlist(name) {
            Lookup::Found { id, name } => self.send_add(id, name, keys),
            Lookup::Missing => {
                self.ask(Ask::Create { name: name.to_string(), keys }, create_question(name));
            }
            Lookup::Refused => {}
        }
    }

    pub(super) fn ask(&mut self, ask: Ask, question: String) {
        self.pending_playlist = None;
        self.pending_clear = None;
        self.playlist_edit.question = Some(Question { ask, armed_at: Instant::now() });
        self.transient_secs(question, self.confirm_timeout_secs, false);
    }

    /// `y` answers, anything else cancels; a lapsed question lets the key through.
    pub(super) fn answer_playlist_question(&mut self, key: KeyCode) -> bool {
        let Some(q) = self.playlist_edit.question.take() else { return false };
        if q.armed_at.elapsed() >= Duration::from_secs(self.confirm_timeout_secs) {
            return false;
        }
        match (key, q.ask) {
            (KeyCode::Char('y' | 'Y'), Ask::Create { name, keys }) => {
                self.create_playlist(name, keys);
            }
            (KeyCode::Char('y' | 'Y'), Ask::ReadThenCreate { name, collection: c }) => {
                if self.edit_busy() {
                    return true;
                }
                let epoch = self.send_read(c.kind, c.key, c.section);
                let target = Target::Create { name };
                self.playlist_edit.adding = Some(PendingAdd { epoch, target });
            }
            (KeyCode::Char('y' | 'Y'), Ask::Delete { id, name }) => self.send_delete(id, name),
            _ => self.transient("cancelled".into()),
        }
        true
    }

    pub(super) fn save_queue_as_playlist(&mut self, name: &str) {
        if self.playlists_read_only() {
            return;
        }
        if self.queue.items.is_empty() {
            self.transient_err("the queue is empty".into());
            return;
        }
        if self.refuse_while_loading() {
            return;
        }
        if self.saving {
            self.transient_err("a save is already running".into());
            return;
        }
        if self.add_reading() {
            self.transient_err(BUSY.into());
            return;
        }
        let keys = self.queue.items.iter().map(|t| t.rating_key.clone()).collect();
        self.saving = true;
        let _ = self.plex.tx.send(PlexCmd::SavePlaylist { name: name.to_string(), keys });
        self.transient("saving playlist…".into());
    }

    fn create_playlist(&mut self, name: String, keys: Vec<String>) {
        if self.edit_busy() {
            return;
        }
        self.saving = true;
        let _ = self.plex.tx.send(PlexCmd::SavePlaylist { name, keys });
        self.transient("creating playlist…".into());
    }

    fn send_add(&mut self, id: String, name: String, keys: Vec<String>) {
        self.send_edit(PlaylistEdit::Add { id, name, keys }, "adding…");
    }

    pub(super) fn send_edit(&mut self, edit: PlaylistEdit, msg: &str) {
        if self.playlist_edit.moves.in_flight.is_some() {
            self.playlist_edit.moves.queued = Some(edit);
        } else {
            self.dispatch_edit(edit);
        }
        self.transient(msg.into());
    }

    pub(super) fn dispatch_edit(&mut self, edit: PlaylistEdit) {
        self.playlist_edit.busy = true;
        self.playlists.unsure |= self.playlists.loading;
        let _ = self.plex.tx.send(PlexCmd::EditPlaylist(edit));
    }

    /// True while the picker is open, which takes every key.
    pub(super) fn picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(p) = self.playlist_edit.picker.as_ref() else { return false };
        let rows = 1 + self.picker_matches(&p.text).0.len();
        let naming = p.naming;
        match key.code {
            KeyCode::Esc if naming => {
                self.picker_mut(|p| {
                    p.naming = false;
                    p.text.clear();
                });
                self.picker_reset_cursor();
            }
            KeyCode::Esc => self.playlist_edit.picker = None,
            KeyCode::Enter => self.picker_enter(),
            KeyCode::Backspace => {
                self.picker_mut(|p| {
                    p.text.pop();
                });
                self.picker_reset_cursor();
            }
            KeyCode::Char(c) if !has_ctrl_or_alt(&key) => {
                self.picker_mut(|p| p.text.push(c));
                self.picker_reset_cursor();
            }
            KeyCode::Up if !naming => self.picker_mut(|p| p.cursor = p.cursor.saturating_sub(1)),
            KeyCode::Down if !naming => {
                self.picker_mut(|p| p.cursor = (p.cursor + 1).min(rows - 1));
            }
            KeyCode::PageUp if !naming => {
                self.picker_mut(|p| p.cursor = p.cursor.saturating_sub(5));
            }
            KeyCode::PageDown if !naming => {
                self.picker_mut(|p| p.cursor = (p.cursor + 5).min(rows - 1));
            }
            _ => {}
        }
        true
    }

    pub(super) fn picker_paste(&mut self, text: &str) -> bool {
        if self.playlist_edit.picker.is_none() {
            return false;
        }
        let one_line: String = text.chars().filter(|c| !c.is_control()).collect();
        self.picker_mut(|p| p.text.push_str(&one_line));
        self.picker_reset_cursor();
        true
    }

    fn picker_mut(&mut self, f: impl FnOnce(&mut Picker)) {
        if let Some(p) = self.playlist_edit.picker.as_mut() {
            f(p);
        }
    }

    fn picker_reset_cursor(&mut self) {
        let text = self.playlist_edit.picker.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        let first = self.first_row(&text);
        self.picker_mut(|p| p.cursor = first);
    }

    /// The highlighted playlist's key, so a list reload can keep the cursor on it.
    pub(super) fn picked_playlist(&self) -> Option<String> {
        let p = self.playlist_edit.picker.as_ref().filter(|p| !p.naming && p.cursor > 0)?;
        let (matches, _) = self.picker_matches(&p.text);
        Some(matches.get(p.cursor - 1)?.rating_key.clone())
    }

    /// Moves the cursor to the playlist `picked` named before a reload, else to the first row.
    pub(super) fn repick_playlist(&mut self, picked: Option<String>) {
        let Some(key) = picked else { return };
        let text = self.playlist_edit.picker.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        let row = self.picker_matches(&text).0.iter().position(|m| m.rating_key == key);
        match row {
            Some(i) => self.picker_mut(|p| p.cursor = i + 1),
            None => self.picker_reset_cursor(),
        }
    }

    fn picker_enter(&mut self) {
        let Some(p) = self.playlist_edit.picker.as_ref() else { return };
        if let Some((_, kind)) = p.reading {
            self.transient_err(format!("still reading the {}", kind.word()));
            return;
        }
        let (naming, cursor, text) = (p.naming, p.cursor, p.text.clone());
        let name = text.trim().to_string();
        if naming || cursor == 0 {
            if !name.is_empty() {
                self.picker_finish(|app, keys| app.create_playlist(name, keys));
            } else if naming {
                self.transient_err("type a name".into());
            } else {
                self.picker_mut(|p| p.naming = true);
            }
            return;
        }
        let (matches, _) = self.picker_matches(&text);
        let Some(m) = matches.get(cursor - 1) else { return };
        let (id, title) = (m.rating_key.clone(), m.title.clone());
        self.picker_finish(|app, keys| app.send_add(id, title, keys));
    }

    fn picker_finish(&mut self, act: impl FnOnce(&mut App, Vec<String>)) {
        if self.edit_busy() {
            return;
        }
        if let Some(p) = self.playlist_edit.picker.take() {
            act(self, p.keys);
        }
    }

    pub(super) fn playlist_edited(&mut self, reply: EditReply) {
        self.playlist_edit.busy = false;
        match reply {
            EditReply::Added { id, name, outcome } => self.added(id, name, outcome),
            EditReply::Removed { id, name, outcome } => self.removed(id, name, outcome),
            EditReply::Restored { id, name, outcome } => self.restored(id, name, outcome),
            EditReply::Moved { id, name, outcome } => self.moved(id, name, outcome),
            EditReply::Renamed { id, title, outcome } => self.renamed(id, title, outcome),
            EditReply::Deleted { id, name, outcome } => self.deleted(id, name, outcome),
        }
        if let Some(edit) = self.playlist_edit.moves.queued.take() {
            self.dispatch_edit(edit);
        }
        self.send_pending_move();
    }

    fn added(&mut self, id: String, name: String, outcome: AddOutcome) {
        let (added, unique) = (outcome.added, outcome.unique);
        match outcome.error {
            Some(reason) if added == 0 => {
                self.transient_err(format!("could not add to \"{name}\": {reason}"));
                self.request_playlists();
            }
            Some(reason) => self
                .transient_err(format!("added {added} of {unique} tracks to \"{name}\": {reason}")),
            None if added == 0 => {
                let (these, they) =
                    if unique == 1 { ("this track", "it") } else { ("these tracks", "they") };
                self.transient(format!(
                    "nothing added: \"{name}\" already has {these}, or {they} left the library"
                ));
            }
            None if added < unique => self.transient(format!(
                "added {added} track{} to \"{name}\"; {} already there or gone from the library",
                plural(added),
                unique - added
            )),
            None => self.transient(format!("added {added} track{} to \"{name}\"", plural(added))),
        }
        if added > 0 {
            self.playlist_grew(&id, added);
        }
    }

    pub(super) fn playlist_grew(&mut self, id: &str, added: usize) {
        if let Some(p) = self.playlists.list.items.iter_mut().find(|p| p.rating_key == id) {
            p.item_count = Some(p.item_count.unwrap_or(0) + added as u32);
            p.updated_at = Some(now_secs());
        }
        self.reload_playlists_after_edit();
        self.refresh_playlist_preview(id);
    }

    /// Reloads an open playlist after an edit; the cursor stays on its row.
    pub(super) fn refresh_playlist_preview(&mut self, id: &str) {
        self.reload_open_playlist(id, false);
    }

    /// With `by_item`, the cursor follows the highlighted track's item id when it is still there.
    pub(super) fn reload_open_playlist(&mut self, id: &str, by_item: bool) {
        self.playlists.preview_cache.remove(id);
        if self.playlists.tracks_for.as_deref() == Some(id) {
            let tracks = &self.playlists.tracks;
            let row = tracks.state.selected().unwrap_or(0);
            let item = by_item
                .then(|| {
                    let real = tracks.filter.real(row, tracks.items.len());
                    tracks.items.get(real)?.playlist_item_id.clone()
                })
                .flatten();
            self.playlist_edit.kept_row = Some((id.to_string(), row, item));
            self.load_playlist_preview(id.to_string());
        }
    }

    /// Row 0 for a newly opened playlist; after a reload, the kept item, else the same row.
    pub(super) fn first_track_row(&mut self, key: &str) -> Option<usize> {
        let kept = self.playlist_edit.kept_row.take().filter(|(k, ..)| k == key);
        let visible = self.vis_len(ListRef::PlItems);
        let by_item = kept.as_ref().and_then(|(_, _, item)| {
            let tracks = &self.playlists.tracks;
            let item = item.as_ref()?;
            let real =
                tracks.items.iter().position(|t| t.playlist_item_id.as_ref() == Some(item))?;
            tracks.filter.cursor_of(real)
        });
        (visible > 0)
            .then(|| by_item.unwrap_or_else(|| kept.map_or(0, |(_, row, _)| row.min(visible - 1))))
    }
}
