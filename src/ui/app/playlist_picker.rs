//! The `:add` picker: a list of playlists to add tracks to, with a row for a new one.

use super::input::has_ctrl_or_alt;
use super::playlist_edit::AddKind;
use super::App;
use crate::plex::Playlist;
use crate::ui::filter;
use crate::ui::theme;
use crossterm::event::{KeyCode, KeyEvent};

/// Row 0 of the picker is the new-playlist row; `cursor` counts it.
pub(super) struct Picker {
    pub(super) keys: Vec<String>,
    pub(super) label: Option<String>,
    pub(super) reading: Option<(u64, AddKind)>,
    pub(super) text: String,
    pub(super) cursor: usize,
    pub(super) naming: bool,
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

impl App {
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

    pub(super) fn playlist_picker_open(&self) -> bool {
        self.playlist_edit.picker.is_some()
    }

    pub(super) fn open_picker(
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

    pub(super) fn picker_mut(&mut self, f: impl FnOnce(&mut Picker)) {
        if let Some(p) = self.playlist_edit.picker.as_mut() {
            f(p);
        }
    }

    /// The first playlists arrived while the picker had only its `New playlist` row.
    pub(super) fn picker_first_list(&mut self) {
        if self.playlist_edit.picker.as_ref().is_some_and(|p| !p.naming) {
            self.picker_reset_cursor();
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
            if !naming && self.playlists.loading && self.playlists.list.items.is_empty() {
                self.transient_err("still loading the playlists".into());
            } else if !name.is_empty() {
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
}
