use super::{reload, AdventureOutcome, DiscoverMsg, RadioOutcome, SimilarOutcome};
use crate::playback::{MediaKey, MpvEvent};
use crate::plex::{Album, Artist, AudioInfo, ReleaseType, SearchHit, Track};
use crate::ui::queue_seq::QueueOutcome;
use image::DynamicImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub enum Msg {
    Key(crossterm::event::Event),
    /// Bracketed paste: inserted as text, never run as key bindings.
    Paste(String),
    Resize,
    KeyboardLost,
    ArtistsLoaded(Vec<Artist>),
    ReleaseTypesLoaded(HashMap<String, ReleaseType>),
    AlbumsLoaded {
        artist_key: String,
        albums: Vec<Album>,
    },
    TracksLoaded {
        album_key: String,
        tracks: Vec<Track>,
    },
    SearchResults {
        query: String,
        hits: Vec<SearchHit>,
    },
    SearchAlbumLoaded {
        key: String,
        label: String,
        tracks: Vec<Track>,
    },
    SimilarLoaded {
        key: String,
        label: String,
        outcome: SimilarOutcome,
    },
    RadioLoaded {
        key: String,
        label: String,
        outcome: RadioOutcome,
    },
    AdventureProgress {
        key: String,
        leg: usize,
        legs: usize,
    },
    AdventureBuilt {
        key: String,
        outcome: AdventureOutcome,
    },
    Discover(DiscoverMsg),
    PlaylistsLoaded {
        epoch: u64,
        result: Result<Vec<crate::plex::Playlist>, String>,
    },
    PlaylistSaved(crate::plex::SaveOutcome),
    PlaylistEdited(crate::plex::playlist_edit::EditReply),
    AddTracksResolved {
        epoch: u64,
        result: Result<Vec<String>, String>,
    },
    PlaylistItemsLoaded {
        rating_key: String,
        tracks: Vec<Track>,
    },
    /// Names what failed, so only the load serving a Browser jump ends it.
    LoadFailed {
        key: String,
        error: String,
    },
    PreviewFailed {
        key: String,
    },
    PlaylistMoveDue {
        epoch: u64,
    },
    PreviewPlaylist {
        key: String,
        epoch: u64,
    },
    /// Never applied directly: `QueueSeq` releases it in request order.
    QueueReply {
        seq: u64,
        outcome: QueueOutcome,
    },
    /// Not a `QueueReply`: applies at once if that load is still current.
    PlaylistPage {
        load_id: u64,
        tracks: Vec<Track>,
        last: bool,
    },
    PlaylistLoadStopped {
        load_id: u64,
        error: String,
    },
    GotoArtist(Artist),
    ArtReady {
        thumb_path: String,
        img: Arc<DynamicImage>,
        file: Option<PathBuf>,
    },
    ArtDue,
    ConnectionChecked {
        epoch: u64,
        ok: bool,
    },
    ArtFailed {
        thumb_path: String,
    },
    TrackInfo {
        rating_key: String,
        audio: AudioInfo,
        user_rating: Option<u8>,
    },
    TrackInfoFailed {
        rating_key: String,
    },
    Rated {
        rating_key: String,
        rating: Option<u8>,
        title: String,
    },
    RatingFailed {
        rating_key: String,
        error: String,
    },
    Mpv(MpvEvent),
    MediaKey(MediaKey),
    Cava(Vec<u8>),
    /// cava is alive, even while silent.
    CavaReady,
    CavaDead(String),
    /// The epoch tells a stale timer from the current one.
    ClearStatus(u64),
    UpdateAvailable(String),
    SleepTimer {
        epoch: u64,
    },
    Error(String),
    /// A signal: the same as `q`.
    Quit,
    ConfigRead(Box<Result<reload::Reload, String>>),
}
