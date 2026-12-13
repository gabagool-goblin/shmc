//! The Browser's albums grouped under release type headings.

use super::{App, ListRef, Msg};
use crate::plex::{PlexClient, ReleaseType};
use std::collections::HashMap;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumRow {
    Heading(&'static str),
    Blank,
    /// An index into the filtered albums.
    Album(usize),
}

fn heading(group: ReleaseType) -> &'static str {
    match group {
        ReleaseType::Album => "Albums",
        ReleaseType::SingleOrEp => "Singles & EPs",
        ReleaseType::Compilation => "Compilations",
        ReleaseType::Live => "Live",
        ReleaseType::Soundtrack => "Soundtracks",
        ReleaseType::Remix => "Remixes",
        ReleaseType::DjMix => "DJ Mixes",
        ReleaseType::Demo => "Demos",
        ReleaseType::Mixtape => "Mixtapes",
    }
}

/// `groups`: each visible album's group in display order; a single group gets no headings.
pub fn album_rows(groups: &[ReleaseType]) -> Vec<AlbumRow> {
    let headed = groups.windows(2).any(|w| w[0] != w[1]);
    let mut rows = Vec::with_capacity(groups.len() * 2);
    let mut last = None;
    for (i, group) in groups.iter().enumerate() {
        if headed && last != Some(*group) {
            if last.is_some() {
                rows.push(AlbumRow::Blank);
            }
            rows.push(AlbumRow::Heading(heading(*group)));
        }
        last = Some(*group);
        rows.push(AlbumRow::Album(i));
    }
    rows
}

fn group_of(map: &HashMap<String, ReleaseType>, key: &str) -> ReleaseType {
    map.get(key).copied().unwrap_or(ReleaseType::Album)
}

pub(super) async fn load_release_types(
    client: &PlexClient,
    section: &str,
    tx: &UnboundedSender<Msg>,
) {
    match client.release_types(section).await {
        Ok(map) => {
            let _ = tx.send(Msg::ReleaseTypesLoaded(map));
        }
        Err(e) => tracing::warn!("loading release types: {e:#}"),
    }
}

impl App {
    pub(super) fn sort_browser_albums(&mut self) {
        super::sort_albums(&mut self.browser.albums.items, &self.ui.album_sort);
        if let Some(map) = self.browser.release_types.as_ref().filter(|_| self.ui.release_types) {
            self.browser.albums.items.sort_by_key(|a| group_of(map, &a.rating_key));
        }
    }

    pub(super) fn regroup_browser_albums(&mut self) {
        let kept = self.browser.albums.keep(|a| &a.rating_key);
        self.sort_browser_albums();
        self.refilter(ListRef::BAlbums);
        self.browser.albums.settle(kept, |a| &a.rating_key);
    }

    pub(super) fn release_types_loaded(&mut self, map: HashMap<String, ReleaseType>) {
        self.browser.release_types = Some(map);
        self.regroup_browser_albums();
    }

    pub fn browser_album_rows(&self) -> Vec<AlbumRow> {
        let list = &self.browser.albums;
        let raw = list.items.len();
        let shown = list.filter.len(raw);
        let grouped = self.ui.release_types;
        let groups: Vec<ReleaseType> = (0..shown)
            .map(|fi| {
                let album = &list.items[list.filter.real(fi, raw)];
                match &self.browser.release_types {
                    Some(map) if grouped => group_of(map, &album.rating_key),
                    _ => ReleaseType::Album,
                }
            })
            .collect();
        album_rows(&groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ReleaseType::{Album, Compilation, Live};

    #[test]
    fn one_group_gets_no_headings() {
        assert_eq!(album_rows(&[Live, Live]), [AlbumRow::Album(0), AlbumRow::Album(1)]);
    }

    #[test]
    fn groups_get_headings_with_a_blank_between() {
        assert_eq!(
            album_rows(&[Album, Album, Compilation, Live]),
            [
                AlbumRow::Heading("Albums"),
                AlbumRow::Album(0),
                AlbumRow::Album(1),
                AlbumRow::Blank,
                AlbumRow::Heading("Compilations"),
                AlbumRow::Album(2),
                AlbumRow::Blank,
                AlbumRow::Heading("Live"),
                AlbumRow::Album(3),
            ]
        );
    }
}
