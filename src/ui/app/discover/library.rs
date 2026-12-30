use super::{DiscoverCmd, DiscoverCol, ItemsPane, Pane, Row, TracksPane, TracksSource};
use crate::plex::discover::{LibraryList, ShelfItems, TopRows, TrackPage};
use crate::plex::{Album, Artist, PlexClient, Track};
use crate::ui::app::{App, ListRef, Msg, PlexCmd};
use crate::ui::period::Period;
use crate::ui::when::now_unix;
use std::collections::HashSet;
use tokio::sync::mpsc::UnboundedSender;

const PREFETCH: usize = 20;
/// Seconds until a list is read again on the next visit.
const STALE: i64 = 5 * 60;

#[derive(Debug)]
pub enum LibraryOutcome {
    Tracks(TrackPage),
    Albums(Vec<Album>),
    Artists(Vec<Artist>),
    Failed(String),
}

impl From<TopRows> for LibraryOutcome {
    fn from(rows: TopRows) -> Self {
        match rows {
            TopRows::Tracks(page) => Self::Tracks(page),
            TopRows::Albums(albums) => Self::Albums(albums),
            TopRows::Artists(artists) => Self::Artists(artists),
        }
    }
}

#[derive(Default, PartialEq)]
enum Fetch {
    #[default]
    Idle,
    Loading,
    Failed(String),
}

#[derive(Default)]
struct ListData {
    /// Bumped on every reset, so a reply to an earlier load is dropped.
    generation: u64,
    loaded: bool,
    fetch: Fetch,
    asked_at: i64,
    /// A key was pressed since a further page failed, which asks for it again.
    retry: bool,
    /// Read again from the start; the rows stay until the reply.
    renewing: bool,
    span: Option<(i64, i64)>,
    tracks: Vec<Track>,
    albums: Vec<Album>,
    artists: Vec<Artist>,
    /// Server rows read so far: the next page's start.
    fetched: usize,
    total: usize,
    /// Plex lists a recording on each compilation it is on.
    seen: HashSet<(String, String, Option<u64>)>,
}

#[derive(Default)]
pub struct Library {
    lists: [ListData; 6],
    pub period: Period,
}

impl ListData {
    fn reset(&mut self) {
        *self = Self { generation: self.generation + 1, ..Default::default() };
    }

    fn stale(&self, now: i64) -> bool {
        self.loaded && self.fetch != Fetch::Loading && now - self.asked_at > STALE
    }
}

impl Library {
    pub fn reset(&mut self) {
        self.lists.iter_mut().for_each(ListData::reset);
    }

    pub fn reset_list(&mut self, list: LibraryList) {
        self.lists[list.index()].reset();
    }

    /// Lets tests age a list.
    #[doc(hidden)]
    pub fn age(&mut self, list: LibraryList, secs: i64) {
        self.lists[list.index()].asked_at -= secs;
    }

    pub fn loading(&self, list: LibraryList) -> bool {
        self.lists[list.index()].fetch == Fetch::Loading
    }

    pub fn message(&self, list: LibraryList) -> String {
        match &self.lists[list.index()].fetch {
            Fetch::Failed(msg) => msg.clone(),
            _ if self.lists[list.index()].loaded => "nothing found".into(),
            _ => format!("loading {}…", list.title().to_lowercase()),
        }
    }
}

pub(super) async fn load(
    client: &PlexClient,
    section: &str,
    tx: &UnboundedSender<Msg>,
    list: LibraryList,
    generation: u64,
    start: usize,
    span: Option<(i64, i64)>,
) {
    let result = match list {
        LibraryList::NeverPlayed => client.never_played(section).await.map(LibraryOutcome::Albums),
        _ if list.is_top() => client.top_list(section, list, span).await.map(Into::into),
        _ => client.library_tracks(section, list, start).await.map(LibraryOutcome::Tracks),
    };
    let outcome = result.unwrap_or_else(|e| {
        LibraryOutcome::Failed(format!("loading {}: {e:#}", list.title().to_lowercase()))
    });
    let msg = super::DiscoverMsg::Library { list, generation, start, outcome };
    let _ = tx.send(Msg::Discover(msg));
}

impl App {
    pub(super) fn follow_library(&mut self, list: LibraryList, now: i64) {
        let data = &mut self.discover.library.lists[list.index()];
        if matches!(data.fetch, Fetch::Failed(_)) {
            data.fetch = Fetch::Idle;
        }
        self.renew_top(list, now);
        self.renew_stale(list, now);
        let data = &self.discover.library.lists[list.index()];
        if !data.loaded && data.fetch == Fetch::Idle {
            self.request_library(list, 0, now);
        }
        self.show_library(list);
    }

    /// Fetches a Top list again once its period has rolled over.
    pub(super) fn renew_top(&mut self, list: LibraryList, now: i64) {
        let lib = &self.discover.library;
        let data = &lib.lists[list.index()];
        let asked = data.loaded || data.fetch == Fetch::Loading;
        if !list.is_top() || !asked || lib.period.span(now) == Ok(data.span) {
            return;
        }
        self.discover.library.reset_list(list);
        self.drop_visual(ListRef::DTracks);
        self.request_library(list, 0, now);
        self.show_library(list);
        self.settle_focus();
    }

    fn renew_stale(&mut self, list: LibraryList, now: i64) {
        let data = &mut self.discover.library.lists[list.index()];
        // Never played is a random pick: a second read brings other albums.
        if list != LibraryList::NeverPlayed && data.stale(now) {
            data.generation += 1;
            data.renewing = true;
            self.request_library(list, 0, now);
        }
    }

    /// On opening the tab; a list being browsed, or behind an opened album, stays.
    pub(super) fn renew_followed(&mut self) {
        if self.discover.pending.is_some() || !self.discover.back.is_empty() {
            return;
        }
        if let (Some(Row::Library(list)), DiscoverCol::Sections) =
            (self.discover.followed, self.discover.focus)
        {
            let now = now_unix();
            self.renew_top(list, now);
            self.renew_stale(list, now);
        }
    }

    pub(in crate::ui::app) fn retry_page(&mut self) {
        if let Some(Row::Library(list)) = self.discover.followed {
            self.discover.library.lists[list.index()].retry = true;
        }
    }

    fn request_library(&mut self, list: LibraryList, start: usize, now: i64) {
        let lib = &mut self.discover.library;
        let span = if list.is_top() { lib.period.span(now) } else { Ok(None) };
        let data = &mut lib.lists[list.index()];
        let span = match span {
            Ok(span) => span,
            Err(why) => {
                let title = list.title().to_lowercase();
                data.fetch = Fetch::Failed(format!("loading {title}: {why}"));
                return;
            }
        };
        if start == 0 {
            data.asked_at = now;
            data.span = span;
        }
        data.fetch = Fetch::Loading;
        let cmd = DiscoverCmd::LoadLibrary { list, generation: data.generation, start, span };
        let _ = self.plex.tx.send(PlexCmd::Discover(cmd));
    }

    fn show_library(&mut self, list: LibraryList) {
        let lib = &self.discover.library;
        let data = &lib.lists[list.index()];
        if !data.loaded {
            self.discover.pane = Pane::Empty;
            return;
        }
        let title = if list.is_top() {
            format!("{} · {}", list.title(), lib.period.label(now_unix()))
        } else {
            list.title().into()
        };
        let items = match list {
            LibraryList::NeverPlayed | LibraryList::TopAlbums => {
                Some(ShelfItems::Albums(data.albums.clone()))
            }
            LibraryList::TopArtists => Some(ShelfItems::Artists(data.artists.clone())),
            _ => None,
        };
        self.discover.pane = if let Some(items) = items {
            let plays = list.is_top();
            let mut pane = ItemsPane {
                shelf: title,
                name: String::new(),
                items,
                state: Default::default(),
                plays,
                counted: list.is_top(),
            };
            pane.state.select((!pane.items.is_empty()).then_some(0));
            Pane::Items(pane)
        } else {
            let mut pane = TracksPane {
                shelf: String::new(),
                name: title,
                tracks: data.tracks.clone(),
                total: data.total,
                state: Default::default(),
                source: TracksSource::Library(list),
            };
            pane.state.select((!pane.tracks.is_empty()).then_some(0));
            Pane::Tracks(pane)
        };
    }

    pub(super) fn page_library(&mut self) {
        let Some(Row::Library(list)) = self.discover.followed else { return };
        if !list.paged() {
            return;
        }
        let Pane::Tracks(pane) = &self.discover.pane else { return };
        if pane.source != TracksSource::Library(list) {
            return;
        }
        let Some(cursor) = pane.state.selected() else { return };
        let data = &self.discover.library.lists[list.index()];
        let idle = match data.fetch {
            Fetch::Idle => true,
            Fetch::Loading => false,
            Fetch::Failed(_) => data.retry,
        };
        if !idle || data.fetched >= data.total || cursor + PREFETCH < pane.tracks.len() {
            return;
        }
        let start = data.fetched;
        self.request_library(list, start, now_unix());
    }

    pub(super) fn library_loaded(
        &mut self,
        list: LibraryList,
        generation: u64,
        start: usize,
        outcome: LibraryOutcome,
    ) {
        let data = &mut self.discover.library.lists[list.index()];
        let expected = if list.paged() && !data.renewing { data.fetched } else { 0 };
        if generation != data.generation || start != expected || data.fetch != Fetch::Loading {
            return;
        }
        data.fetch = Fetch::Idle;
        let renewed = std::mem::take(&mut data.renewing);
        if renewed {
            if let LibraryOutcome::Failed(msg) = outcome {
                // The next visit asks again.
                data.asked_at = 0;
                return self.transient_err(msg);
            }
            let followed = self.discover.followed == Some(Row::Library(list));
            if let (LibraryOutcome::Tracks(page), true) = (&outcome, list.paged() && followed) {
                let pane = self.discover.back.first().unwrap_or(&self.discover.pane);
                let more = page.total.is_some_and(|total| total > page.rows);
                // The cursor's track may be on a later page.
                if let (Some((1.., Some(key))), true) = (pane.cursor(), more) {
                    if page.tracks.iter().all(|t| t.rating_key != key) {
                        data.asked_at = 0;
                        return;
                    }
                }
            }
            let (generation, asked_at, span) = (data.generation, data.asked_at, data.span);
            *data = ListData { generation, asked_at, span, ..Default::default() };
        }
        let mut kept = Vec::new();
        match outcome {
            LibraryOutcome::Failed(msg) => {
                data.fetch = Fetch::Failed(msg.clone());
                data.retry = false;
                if start > 0 {
                    self.transient_err(msg);
                }
                return self.settle_focus();
            }
            LibraryOutcome::Albums(albums) => data.albums = albums,
            LibraryOutcome::Artists(artists) => data.artists = artists,
            LibraryOutcome::Tracks(page) => {
                data.fetched = start + page.rows;
                data.total =
                    if page.rows == 0 { data.fetched } else { page.total.unwrap_or(data.fetched) };
                for t in page.tracks {
                    let key = (t.title.to_lowercase(), t.artist.clone(), t.duration_ms);
                    if data.seen.insert(key) {
                        kept.push(t);
                    }
                }
                data.tracks.extend(kept.iter().cloned());
                if !list.paged() {
                    data.total = data.tracks.len();
                }
            }
        }
        data.loaded = true;
        let total = data.total;
        if self.discover.followed != Some(Row::Library(list)) {
            return;
        }
        match &mut self.discover.pane {
            // An album opened from the old rows stays open; Esc shows the new ones.
            opened if renewed && !self.discover.back.is_empty() => {
                let opened = std::mem::take(opened);
                let at = self.discover.back[0].cursor();
                self.show_library(list);
                self.discover.pane.restore_cursor(at);
                self.discover.back[0] = std::mem::replace(&mut self.discover.pane, opened);
            }
            Pane::Tracks(pane) if pane.source == TracksSource::Library(list) && !renewed => {
                pane.tracks.extend(kept);
                pane.total = total;
            }
            old => {
                let at = old.cursor();
                self.show_library(list);
                if renewed {
                    self.drop_visual(ListRef::DTracks);
                    self.discover.pane.restore_cursor(at);
                }
                self.settle_focus();
            }
        }
    }
}
