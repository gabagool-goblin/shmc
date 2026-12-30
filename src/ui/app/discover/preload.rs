use super::{DiscoverLoad, DiscoverView};
use crate::ui::app::App;
use crate::ui::when::now_unix;

/// Seconds until lists nobody has looked at are loaded again instead of shown.
const OLD: i64 = 60 * 60;

/// Discover's lists, asked for before the tab is first opened.
#[derive(Default, PartialEq)]
pub(super) enum Preload {
    /// Not wanted, or the tab has been opened.
    #[default]
    Off,
    Waiting,
    Asked,
    Loaded(i64),
}

impl DiscoverView {
    /// Lets tests age the preloaded lists.
    #[doc(hidden)]
    pub fn age_preload(&mut self, secs: i64) {
        if let Preload::Loaded(at) = &mut self.preload {
            *at -= secs;
        }
    }
}

impl App {
    /// Asks for Discover once the library, the queue and the first cover have loaded.
    pub fn preload_discover(&mut self) {
        self.discover.preload = Preload::Waiting;
    }

    pub(in crate::ui::app) fn send_preload(&mut self) {
        let starting = self.browser.artists.items.is_empty()
            || self.queue_seq.pending()
            || self.art.requested.is_some();
        if self.discover.preload == Preload::Waiting && !starting {
            self.discover.preload = Preload::Asked;
            self.request_discover();
        }
    }

    pub(super) fn end_preload(&mut self) {
        let Preload::Loaded(at) = std::mem::take(&mut self.discover.preload) else { return };
        if now_unix() - at > OLD {
            self.discover.rows.clear();
            self.discover.load = DiscoverLoad::NotLoaded;
        }
    }
}
