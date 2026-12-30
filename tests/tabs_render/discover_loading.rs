//! Discover lists and previews that load, fail, go stale or arrive late.

use super::discover::*;
use super::reload::{saved, AppearanceGuard};
use super::*;
use shmc::plex::discover::LibraryList;
use shmc::ui::app::{
    DiscoverCmd, DiscoverCol, DiscoverMsg, LibraryOutcome, OpenKind, Pane, Preview,
};
use shmc::ui::when::now_unix;

fn failed_page(start: usize) -> Msg {
    Msg::Discover(DiscoverMsg::Library {
        list: LibraryList::RecentlyPlayed,
        generation: 0,
        start,
        outcome: LibraryOutcome::Failed("no answer".into()),
    })
}

#[tokio::test]
async fn a_failed_page_is_asked_for_again_on_the_next_key() {
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(LibraryList::RecentlyPlayed, 0, 0, numbered(0..100), 250));
    app.handle_msg(key('l'));
    app.handle_msg(key('G'));
    sent(&mut plex);
    app.handle_msg(failed_page(100));
    app.handle_msg(Msg::Cava(Vec::new()));
    assert!(library_requests(&mut plex).is_empty(), "asked again on its own");
    app.handle_msg(key('G'));
    assert_eq!(library_requests(&mut plex), [(LibraryList::RecentlyPlayed, 0, 100)]);
}

#[tokio::test]
async fn an_old_library_list_is_read_again_on_the_next_visit() {
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(LibraryList::RecentlyPlayed, 0, 0, numbered(0..5), 5));
    for (later, asked) in [(60, false), (600, true)] {
        app.discover.sections_state.select(Some(8));
        app.follow_discover_at(now_unix());
        app.discover.sections_state.select(Some(7));
        sent(&mut plex);
        app.follow_discover_at(now_unix() + later);
        let lists: Vec<_> = library_requests(&mut plex).into_iter().map(|r| r.0).collect();
        assert_eq!(lists.contains(&LibraryList::RecentlyPlayed), asked, "after {later} s");
    }
}

#[tokio::test]
async fn changing_the_period_keeps_the_cursor_in_the_list() {
    const TOP_TRACKS: usize = 5;
    let (mut app, mut plex) = on_library(TOP_TRACKS).await;
    app.handle_msg(page_of(LibraryList::TopTracks, 0, 0, numbered(0..5), 5));
    app.handle_msg(key('l'));
    let section = app.discover.sections_state.selected();
    sent(&mut plex);
    app.handle_msg(key('{'));
    app.handle_msg(key('j'));
    assert_eq!(app.discover.sections_state.selected(), section, "j moved the sections");
    let generation = library_requests(&mut plex)[0].1;
    app.handle_msg(page_of(LibraryList::TopTracks, generation, 0, numbered(10..15), 5));
    app.handle_msg(key('j'));
    let Pane::Tracks(pane) = &app.discover.pane else { panic!("no tracks") };
    assert_eq!((app.discover.focus, pane.state.selected()), (DiscoverCol::Right, Some(1)));

    app.handle_msg(key('{'));
    let generation = library_requests(&mut plex)[0].1;
    app.handle_msg(page_of(LibraryList::TopTracks, generation, 0, Vec::new(), 0));
    assert_eq!(app.discover.focus, DiscoverCol::Sections, "an empty list has no cursor");
}

#[tokio::test]
async fn an_opened_album_leaves_the_focus_where_it_went() {
    let (mut app, _plex) = on_shelves().await;
    app.handle_msg(key('l'));
    app.handle_msg(enter());
    app.handle_msg(key('h'));
    let outcome = album_tracks(4);
    app.handle_msg(Msg::Discover(DiscoverMsg::Opened { key: "a1".into(), outcome }));
    assert_eq!(app.discover.focus, DiscoverCol::Sections);
}

#[tokio::test]
async fn a_playlist_opens_whole_pages_with_previews_off() {
    let (mut app, mut plex) = on_shelves().await;
    app.ui.preview_tracks = 0;
    app.handle_msg(key('j'));
    app.handle_msg(key('j'));
    app.handle_msg(key('l'));
    app.handle_msg(enter());
    let size = last_sent(&mut plex, |c| match c {
        PlexCmd::Discover(DiscoverCmd::Open { what: OpenKind::Playlist { size }, .. }) => {
            Some(size)
        }
        _ => None,
    });
    assert_eq!(size, Some(500));
}

#[tokio::test]
async fn enter_on_a_failed_station_asks_for_it_again() {
    let (mut app, mut plex) = on_discover().await;
    app.handle_msg(Msg::Discover(DiscoverMsg::StationPreview {
        key: station_key(1),
        preview: Preview::Failed("the station returned no tracks".into()),
    }));
    sent(&mut plex);
    app.handle_msg(enter());
    assert_eq!(previews_asked(&mut plex), [station_key(1)]);
}

#[tokio::test]
async fn turning_writes_on_previews_the_highlighted_station() {
    let (mut app, mut plex) = new_app_with_plex().await;
    let _appearance = AppearanceGuard::new();
    app.ui.preview_debounce_ms = 0;
    app.handle_msg(key('2'));
    app.handle_msg(loaded());
    sent(&mut plex);
    let text = "[plex]\nallow_writes = true\n[ui]\npreview_debounce_ms = 0\n";
    app.handle_msg(saved(text, &[]));
    assert_eq!(previews_asked(&mut plex), [station_key(1)]);
}

#[tokio::test]
async fn passing_stations_quickly_previews_only_the_last() {
    let (mut app, mut plex) = on_discover().await;
    app.ui.preview_debounce_ms = 60_000;
    for _ in 0..3 {
        app.handle_msg(key('j'));
    }
    // The first station came before; one timer is from an earlier pass over the last.
    for (k, epoch) in [(8, 2), (2, 3), (3, 1)] {
        app.handle_msg(Msg::Discover(DiscoverMsg::StationDue { key: station_key(k), epoch }));
    }
    assert!(previews_asked(&mut plex).is_empty());
    app.handle_msg(Msg::Discover(DiscoverMsg::StationDue { key: station_key(3), epoch: 4 }));
    assert_eq!(previews_asked(&mut plex), [station_key(3)]);
}

#[tokio::test]
async fn an_old_list_is_read_again_when_the_tab_opens_and_stays_until_the_reply() {
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(LibraryList::RecentlyPlayed, 0, 0, numbered(0..5), 5));
    app.handle_msg(key('1'));
    app.discover.library.age(LibraryList::RecentlyPlayed, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    let generation = match library_requests(&mut plex)[..] {
        [(LibraryList::RecentlyPlayed, generation, 0)] => generation,
        ref other => panic!("{other:?}"),
    };
    assert_eq!(app.discover.tracks().len(), 5, "the old rows went before the reply");
    let failed = LibraryOutcome::Failed("no answer".into());
    let list = LibraryList::RecentlyPlayed;
    app.handle_msg(Msg::Discover(DiscoverMsg::Library {
        list,
        generation,
        start: 0,
        outcome: failed,
    }));
    assert_eq!(app.discover.tracks().len(), 5, "a failed reload lost the rows");

    app.handle_msg(key('1'));
    app.handle_msg(key('2'));
    let generation = library_requests(&mut plex)[0].1;
    app.handle_msg(page_of(list, generation, 0, numbered(20..23), 3));
    let keys: Vec<_> = app.discover.tracks().iter().map(|t| t.rating_key.as_str()).collect();
    assert_eq!(keys, ["t20", "t21", "t22"]);
}

#[tokio::test]
async fn enter_on_a_station_does_not_wait_for_the_preview_delay() {
    let (mut app, mut plex) = on_discover().await;
    app.ui.preview_debounce_ms = 60_000;
    app.handle_msg(key('j'));
    app.handle_msg(enter());
    assert_eq!(previews_asked(&mut plex), [station_key(8)]);
}

#[tokio::test]
async fn a_list_read_again_keeps_the_cursor_on_its_track() {
    let list = LibraryList::RecentlyPlayed;
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(list, 0, 0, numbered(0..20), 20));
    app.discover.library.age(list, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    let generation = library_requests(&mut plex)[0].1;
    app.handle_msg(key('l'));
    keys(&mut app, "jjjv");
    let newer = numbered(30..32).into_iter().chain(numbered(0..20)).collect();
    app.handle_msg(page_of(list, generation, 0, newer, 22));
    let Pane::Tracks(pane) = &app.discover.pane else { panic!("no tracks") };
    let at = pane.state.selected().unwrap();
    assert_eq!(pane.tracks[at].rating_key, "t3");
    assert!(app.visual.is_none(), "the selection covers other tracks");
}

#[tokio::test]
async fn a_failed_read_never_shows_the_last_period_as_the_new_one() {
    const TOP_TRACKS: usize = 5;
    let (mut app, mut plex) = on_library(TOP_TRACKS).await;
    let month = 32 * 24 * 60 * 60;
    app.discover.sections_state.select(Some(7));
    app.follow_discover_at(now_unix() - month);
    app.discover.sections_state.select(Some(7 + TOP_TRACKS));
    app.discover.library.reset_list(LibraryList::TopTracks);
    sent(&mut plex);
    app.follow_discover_at(now_unix() - month);
    let generation = library_requests(&mut plex)[0].1;
    app.tab = Tab::Queue;
    app.handle_msg(page_of(LibraryList::TopTracks, generation, 0, numbered(0..5), 5));
    assert_eq!(app.discover.tracks().len(), 5);
    app.handle_msg(key('2'));
    assert!(app.discover.tracks().is_empty(), "last month's tracks under this month's title");
}

#[tokio::test]
async fn a_list_read_again_keeps_a_cursor_below_its_first_page() {
    let list = LibraryList::RecentlyPlayed;
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(list, 0, 0, numbered(0..100), 200));
    keys(&mut app, "lG");
    app.handle_msg(page_of(list, 0, 100, numbered(100..200), 200));
    keys(&mut app, "Gkkh");
    app.handle_msg(key('1'));
    app.discover.library.age(list, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    let generation = library_requests(&mut plex)[0].1;
    app.handle_msg(page_of(list, generation, 0, numbered(0..100), 200));
    let Pane::Tracks(pane) = &app.discover.pane else { panic!("no tracks") };
    assert_eq!(pane.tracks[pane.state.selected().unwrap()].rating_key, "t197");
}

#[tokio::test]
async fn a_list_read_again_stays_while_its_first_page_lacks_the_cursors_track() {
    let list = LibraryList::RecentlyPlayed;
    let (mut app, mut plex) = on_library(0).await;
    app.handle_msg(page_of(list, 0, 0, numbered(0..100), 200));
    keys(&mut app, "lG");
    app.handle_msg(page_of(list, 0, 100, numbered(100..200), 200));
    let Pane::Tracks(pane) = &mut app.discover.pane else { panic!("no tracks") };
    pane.state.select(Some(98));
    keys(&mut app, "h1");
    app.discover.library.age(list, 600);
    // Three new plays push the cursor's track off the first page.
    let newer = |generation| {
        let rows = numbered(300..303).into_iter().chain(numbered(0..97)).collect();
        page_of(list, generation, 0, rows, 203)
    };
    sent(&mut plex);
    app.handle_msg(key('2'));
    app.handle_msg(newer(library_requests(&mut plex)[0].1));
    let Pane::Tracks(pane) = &app.discover.pane else { panic!("no tracks") };
    assert_eq!(pane.tracks[pane.state.selected().unwrap()].rating_key, "t98");

    keys(&mut app, "jk");
    app.follow_discover_at(now_unix());
    let asked = library_requests(&mut plex).into_iter().find(|r| r.0 == list);
    app.handle_msg(newer(asked.expect("not asked for again on the next visit").1));
    assert_eq!(app.discover.tracks()[0].rating_key, "t300");
}

#[tokio::test]
async fn never_played_keeps_its_random_albums() {
    const NEVER_PLAYED: usize = 2;
    let list = LibraryList::NeverPlayed;
    let (mut app, mut plex) = on_library(NEVER_PLAYED).await;
    let outcome = LibraryOutcome::Albums(vec![album("a1", "Blue", "Mira", 2020)]);
    app.handle_msg(Msg::Discover(DiscoverMsg::Library { list, generation: 0, start: 0, outcome }));
    app.handle_msg(key('1'));
    app.discover.library.age(list, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    assert!(library_requests(&mut plex).is_empty(), "other albums would replace these");
}

#[tokio::test]
async fn an_opened_album_keeps_the_list_behind_it() {
    const TOP_ALBUMS: usize = 6;
    let list = LibraryList::TopAlbums;
    let (mut app, mut plex) = on_library(TOP_ALBUMS).await;
    app.handle_msg(Msg::Discover(DiscoverMsg::Library {
        list,
        generation: 0,
        start: 0,
        outcome: LibraryOutcome::Albums(vec![album("a1", "Paper Lanterns", "Mira", 2020)]),
    }));
    app.handle_msg(key('l'));
    app.handle_msg(enter());
    app.handle_msg(Msg::Discover(DiscoverMsg::Opened {
        key: "a1".into(),
        outcome: album_tracks(4),
    }));
    app.handle_msg(key('h'));
    app.handle_msg(key('1'));
    app.discover.library.age(list, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    assert_eq!(app.discover.tracks().len(), 4);
    assert!(library_requests(&mut plex).is_empty(), "read again behind the album");
}

#[tokio::test]
async fn going_back_from_an_album_shows_the_list_that_arrived_meanwhile() {
    // The opened album, now with one above it; or no longer listed.
    let above = [("a9", "Slow Harbour"), ("a1", "Blue"), ("a2", "Paper Lanterns")];
    let gone = [("a9", "Slow Harbour"), ("a1", "Blue")];
    for (newer, cursor) in [(&above[..], 2), (&gone[..], 1)] {
        back_to_a_newer_list(newer, cursor).await;
    }
}

async fn back_to_a_newer_list(newer: &[(&str, &str)], cursor: usize) {
    const TOP_ALBUMS: usize = 6;
    let list = LibraryList::TopAlbums;
    let reply = |generation, titles: &[(&str, &str)]| {
        let albums = titles.iter().map(|(id, title)| album(id, title, "Mira", 2020)).collect();
        let outcome = LibraryOutcome::Albums(albums);
        Msg::Discover(DiscoverMsg::Library { list, generation, start: 0, outcome })
    };
    let (mut app, mut plex) = on_library(TOP_ALBUMS).await;
    app.handle_msg(reply(0, &[("a1", "Blue"), ("a2", "Paper Lanterns")]));
    app.handle_msg(key('1'));
    app.discover.library.age(list, 600);
    sent(&mut plex);
    app.handle_msg(key('2'));
    let generation = library_requests(&mut plex)[0].1;
    keys(&mut app, "lj");
    app.handle_msg(enter());
    let outcome = album_tracks(4);
    app.handle_msg(Msg::Discover(DiscoverMsg::Opened { key: "a2".into(), outcome }));
    app.handle_msg(reply(generation, newer));
    assert_eq!(app.discover.tracks().len(), 4, "the album stays open");
    app.handle_msg(key_code(KeyCode::Esc));
    let Pane::Items(pane) = &app.discover.pane else { panic!("no albums") };
    assert_eq!((pane.items.len(), pane.state.selected()), (newer.len(), Some(cursor)));
}
