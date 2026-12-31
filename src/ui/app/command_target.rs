//! What a `:` command acts on: the rows highlighted when `:` was pressed. A reply or a track
//! change can move the cursor while the command is typed.

use super::playlist_edit::Collection;
use super::{App, PlaylistsCol, Tab};

#[derive(Debug, Default)]
pub(super) struct CommandTarget {
    pub(super) tracks: Vec<String>,
    pub(super) collection: Option<Collection>,
    pub(super) in_playlists: bool,
    pub(super) playlist: Option<PlaylistTarget>,
}

#[derive(Debug)]
pub(super) struct PlaylistTarget {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) count: Option<u32>,
}

impl App {
    pub(super) fn command_target(&self) -> CommandTarget {
        CommandTarget {
            tracks: self.tracks_to_add(),
            collection: self.highlighted_collection(),
            in_playlists: self.tab == Tab::Playlists,
            playlist: self.playlist_target(),
        }
    }

    fn playlist_target(&self) -> Option<PlaylistTarget> {
        if self.tab != Tab::Playlists {
            return None;
        }
        let id = match self.playlists.focus {
            PlaylistsCol::List => self.selected_playlist_key(),
            PlaylistsCol::Items => self.playlists.tracks_for.clone(),
        }?;
        let p = self.playlists.list.items.iter().find(|p| p.rating_key == id)?;
        Some(PlaylistTarget { id, title: p.title.clone(), count: p.item_count })
    }
}
