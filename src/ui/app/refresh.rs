//! The Browser and Playlists lists as Plex sends them, and `:refresh`.

use super::{App, BrowserCol, ListRef, PlaylistsCol, PlexCmd, Tab};
use crate::plex::{Album, Artist, Playlist, Track};
use std::time::{Duration, Instant};

const PLAYLISTS_STALE: Duration = Duration::from_secs(5 * 60);

impl App {
    pub(super) fn refresh_tab(&mut self) {
        match self.tab {
            Tab::Discover => self.refresh_discover(),
            Tab::Browser => {
                let _ = self.plex.tx.send(PlexCmd::LoadArtists);
                if self.ui.release_types {
                    let _ = self.plex.tx.send(PlexCmd::LoadReleaseTypes);
                }
                if let Some(key) = self.browser.albums_for.clone() {
                    let _ = self.plex.tx.send(PlexCmd::LoadAlbums(key));
                }
                if let Some(key) = self.browser.tracks_for.clone() {
                    let _ = self.plex.tx.send(PlexCmd::LoadTracks(key));
                }
                self.transient("reloading the library…".into());
            }
            Tab::Playlists => {
                if self.edit_busy() {
                    return;
                }
                self.request_playlists();
                self.transient("reloading playlists…".into());
            }
            Tab::Queue | Tab::Search | Tab::Help => {
                self.transient("nothing to refresh on this tab".into());
            }
        }
    }

    /// Every playlist list request goes through here; only the newest epoch's reply applies.
    pub fn request_playlists(&mut self) {
        self.playlists.list_epoch += 1;
        self.playlists.loading = true;
        self.playlists.unsure |= self.edit_in_flight();
        self.playlists.requested_at = Some(Instant::now());
        let _ = self.plex.tx.send(PlexCmd::LoadPlaylists { epoch: self.playlists.list_epoch });
    }

    /// After a confirmed edit: a list read while it ran may count it twice or not at all.
    pub(super) fn reload_playlists_after_edit(&mut self) {
        if self.playlists.loading || self.playlists.unsure {
            self.playlists.unsure = false;
            self.request_playlists();
        }
    }

    pub(super) fn open_playlists(&mut self) {
        let stale = self.playlists.requested_at.is_none_or(|at| at.elapsed() > PLAYLISTS_STALE);
        if stale && !self.edit_blocked() {
            self.request_playlists();
        }
    }

    pub(super) fn artists_loaded(&mut self, artists: Vec<Artist>) {
        let kept = self.browser.artists.keep(|a| &a.rating_key);
        self.browser.artists.items = artists;
        self.refilter(ListRef::BArtists);
        self.browser.artists.settle(kept, |a| &a.rating_key);
        let open = self.browser.albums_for.as_deref();
        if open.is_some_and(|k| !self.browser.artists.items.iter().any(|a| a.rating_key == k)) {
            self.browser.albums.clear();
            self.browser.albums_for = None;
            self.browser.tracks.clear();
            self.browser.tracks_for = None;
            self.drop_visual(ListRef::BTracks);
            self.browser.focus = BrowserCol::Artists;
        }
    }

    pub(super) fn albums_loaded(&mut self, artist_key: String, albums: Vec<Album>) {
        if self.browser.albums_for.as_deref() != Some(artist_key.as_str()) {
            return;
        }
        let kept = self.browser.albums.keep(|a| &a.rating_key);
        self.browser.albums.items = albums;
        self.browser.albums_failed = false;
        self.sort_browser_albums();
        self.refilter(ListRef::BAlbums);
        self.browser.albums.settle(kept, |a| &a.rating_key);
        let open = self.browser.tracks_for.as_deref();
        if open.is_some_and(|k| !self.browser.albums.items.iter().any(|a| a.rating_key == k)) {
            self.browser.tracks.clear();
            self.browser.tracks_for = None;
            self.drop_visual(ListRef::BTracks);
            if self.browser.focus == BrowserCol::Tracks {
                self.browser.focus = BrowserCol::Albums;
            }
        }
        self.continue_goto_artist(&artist_key);
    }

    pub(super) fn tracks_loaded(&mut self, album_key: String, tracks: Vec<Track>) {
        if self.browser.tracks_for.as_deref() != Some(album_key.as_str()) {
            return;
        }
        let kept = self.browser.tracks.keep(|t| &t.rating_key);
        self.browser.tracks.items = tracks;
        self.browser.tracks_failed = false;
        self.drop_visual(ListRef::BTracks);
        self.refilter(ListRef::BTracks);
        self.browser.tracks.settle(kept, |t| &t.rating_key);
        self.continue_goto_album(&album_key);
    }

    pub(super) fn playlists_loaded(&mut self, epoch: u64, result: Result<Vec<Playlist>, String>) {
        if epoch != self.playlists.list_epoch {
            return;
        }
        self.playlists.loading = false;
        self.playlists.unsure |= self.edit_in_flight();
        let list = match result {
            Ok(list) => list,
            Err(e) => {
                tracing::error!(e);
                self.playlists.requested_at = None;
                // The reload may follow a failed change, whose message says more
                if !self.status_error || self.status.is_empty() {
                    self.transient_err(e);
                }
                return;
            }
        };
        let kept = self.playlists.list.keep(|p| &p.rating_key);
        let picked = self.picked_playlist();
        let first_list = self.playlists.list.items.is_empty();
        self.playlists.list.items = list;
        self.playlists.preview_cache.clear();
        self.refilter(ListRef::PlList);
        self.playlists.list.settle(kept, |p| &p.rating_key);
        self.repick_playlist(picked);
        if first_list {
            self.picker_first_list();
        }
        let Some(open) = self.playlists.tracks_for.clone() else { return };
        if let Some(p) = self.playlists.list.items.iter().find(|p| p.rating_key == open) {
            self.playlists.tracks_total = p.item_count.map(|n| n as usize);
            return self.refresh_playlist_preview(&open);
        }
        self.close_open_playlist();
    }

    pub(super) fn close_open_playlist(&mut self) {
        self.playlists.tracks_for = None;
        self.playlists.tracks_total = None;
        self.playlists.tracks.clear();
        self.drop_visual(ListRef::PlItems);
        self.playlists.focus = PlaylistsCol::List;
    }
}
