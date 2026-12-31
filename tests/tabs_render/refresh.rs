use super::discover::album;
use super::playlist_edit::{open_playlist, playlist_keys, writable_app, Plex};
use super::*;
use shmc::plex::playlist_edit::{Change, EditReply};
use shmc::plex::Artist;
use shmc::ui::app::BrowserCol;
use std::time::{Duration, Instant};

pub(super) fn artist(key: &str) -> Artist {
    Artist { rating_key: key.into(), title: format!("Artist {key}"), thumb: None, plays: None }
}

fn selected_key(app: &TestApp) -> (String, String, String) {
    let b = &app.browser;
    (
        b.artists.items[b.artists.state.selected().unwrap()].rating_key.clone(),
        b.albums.items[b.albums.state.selected().unwrap()].rating_key.clone(),
        b.tracks.items[b.tracks.state.selected().unwrap()].rating_key.clone(),
    )
}

async fn open_browser() -> (TestApp, Plex) {
    let (mut app, plex) = new_app_with_plex().await;
    app.tab = Tab::Browser;
    app.browser.artists.items = vec![artist("a0"), artist("a1"), artist("a2")];
    app.browser.artists.state.select(Some(1));
    app.browser.albums_for = Some("a1".into());
    app.browser.albums.items =
        vec![album("b0", "Alpha", "x", 2001), album("b1", "Beta", "x", 2002)];
    app.browser.albums.state.select(Some(1));
    app.browser.tracks_for = Some("b1".into());
    app.browser.tracks.items = (0..4).map(track).collect();
    app.browser.tracks.state.select(Some(2));
    app.browser.focus = BrowserCol::Tracks;
    (app, plex)
}

fn stale_playlists(app: &mut TestApp) {
    app.playlists.requested_at = Instant::now().checked_sub(Duration::from_secs(6 * 60));
}

fn playlists_reply(epoch: u64, keys: &[&str]) -> Msg {
    let list = keys.iter().map(|k| listed_playlist(k, &format!("List {k}"), 6)).collect();
    Msg::PlaylistsLoaded { epoch, result: Ok(list) }
}

fn load_playlists(app: &mut TestApp, keys: &[&str]) {
    let epoch = app.playlists.list_epoch;
    app.handle_msg(playlists_reply(epoch, keys));
}

fn tracks_with_items(ids: &[usize]) -> Vec<Track> {
    ids.iter().map(|&i| Track { playlist_item_id: Some(format!("i{i}")), ..track(i) }).collect()
}

#[tokio::test]
async fn refresh_in_browser_reloads_every_open_list_and_keeps_the_cursors() {
    let (mut app, mut plex) = open_browser().await;
    run_cmd(&mut app, "refresh");
    let cmds = sent(&mut plex);
    assert!(
        matches!(&cmds[..], [
        PlexCmd::LoadArtists,
        PlexCmd::LoadReleaseTypes,
        PlexCmd::LoadAlbums(a),
        PlexCmd::LoadTracks(t),
    ] if a == "a1" && t == "b1"),
        "{cmds:?}"
    );
    assert_eq!(app.browser.tracks.items.len(), 4, "the lists stay while reloading");

    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a9"), artist("a0"), artist("a1")]));
    app.handle_msg(Msg::AlbumsLoaded {
        artist_key: "a1".into(),
        albums: vec![
            album("b1", "Beta", "x", 2002),
            album("b5", "Gamma", "x", 2005),
            album("b0", "Alpha", "x", 2001),
        ],
    });
    app.handle_msg(Msg::TracksLoaded {
        album_key: "b1".into(),
        tracks: vec![track(7), track(2), track(0), track(1), track(3)],
    });
    assert_eq!(selected_key(&app), ("a1".to_string(), "b1".to_string(), "t2".to_string()));
}

#[tokio::test]
async fn a_reloaded_album_list_without_the_open_album_clears_the_tracks() {
    let (mut app, _plex) = open_browser().await;
    app.handle_msg(Msg::AlbumsLoaded {
        artist_key: "a1".into(),
        albums: vec![album("b0", "Alpha", "x", 2001)],
    });
    assert!(app.browser.tracks.items.is_empty());
    assert_eq!(app.browser.tracks_for, None);
    assert_eq!(app.browser.albums.state.selected(), Some(0));
    assert_eq!(app.browser.focus, BrowserCol::Albums);
}

#[tokio::test]
async fn a_reloaded_artist_list_without_the_open_artist_clears_its_albums_and_tracks() {
    let (mut app, _plex) = open_browser().await;
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0"), artist("a2")]));
    assert!(app.browser.albums.items.is_empty());
    assert!(app.browser.tracks.items.is_empty());
    assert_eq!(
        (app.browser.albums_for.as_deref(), app.browser.tracks_for.as_deref()),
        (None, None)
    );
    assert_eq!(app.browser.focus, BrowserCol::Artists);
}

#[tokio::test]
async fn refresh_in_playlists_reloads_the_list_and_the_open_playlist_keeping_rows() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    app.playlists.tracks.state.select(Some(3));
    run_cmd(&mut app, "refresh");
    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadPlaylists { .. })));

    load_playlists(&mut app, &["p8", "p9", "p1"]);
    let key = |app: &TestApp| {
        app.playlists.list.items[app.playlists.list.state.selected().unwrap()].rating_key.clone()
    };
    assert_eq!(key(&app), "p1");
    assert_eq!(app.playlists.tracks_total, Some(6));
    let previews = sent(&mut plex);
    assert!(
        previews
            .iter()
            .any(|c| matches!(c, PlexCmd::LoadPlaylistPreview { key, .. } if key == "p1")),
        "{previews:?}"
    );
    let tracks = (0..6).map(|i| Track { playlist_item_id: Some(format!("i{i}")), ..track(i) });
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks: tracks.collect() });
    assert_eq!(app.playlists.tracks.state.selected(), Some(3));
    assert_eq!(playlist_keys(&app).len(), 6);
}

#[tokio::test]
async fn a_reloaded_playlist_list_without_the_open_playlist_closes_it() {
    let (mut app, _plex) = new_app_with_plex().await;
    open_playlist(&mut app, false, 3);
    load_playlists(&mut app, &["p8", "p9"]);
    assert!(app.playlists.tracks.items.is_empty());
    assert_ne!(app.playlists.tracks_for.as_deref(), Some("p1"));
    assert_eq!(app.playlists.focus, PlaylistsCol::List);
    assert_eq!(app.playlists.list.state.selected(), Some(0));
}

#[tokio::test]
async fn refresh_in_playlists_is_refused_while_a_change_runs() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.playlists.focus = PlaylistsCol::List;
    run_cmd(&mut app, "rename Night");
    sent(&mut plex);
    run_cmd(&mut app, "refresh");
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.contains("still running"), "{}", app.status);
}

#[tokio::test]
async fn refresh_in_the_queue_sends_nothing() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.tab = Tab::Queue;
    run_cmd(&mut app, "refresh");
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.contains("nothing to refresh"), "{}", app.status);
    assert!(!app.status_error);
}

#[tokio::test]
async fn opening_playlists_reloads_a_list_older_than_five_minutes() {
    let (mut app, mut plex) = new_app_with_plex().await;
    stale_playlists(&mut app);
    app.handle_msg(key('4'));
    assert!(matches!(&sent(&mut plex)[..], [PlexCmd::LoadPlaylists { .. }]));
    assert!(app.status.is_empty(), "{}", app.status);

    app.handle_msg(key('1'));
    app.handle_msg(key('4'));
    assert!(sent(&mut plex).is_empty(), "the request just made counts");
}

#[tokio::test]
async fn opening_playlists_while_a_change_runs_sends_nothing_and_says_nothing() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.playlists.focus = PlaylistsCol::List;
    run_cmd(&mut app, "rename Night");
    app.handle_msg(key('1'));
    sent(&mut plex);
    app.status.clear();
    stale_playlists(&mut app);
    app.handle_msg(key('4'));
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.is_empty(), "{}", app.status);
}

#[tokio::test]
async fn a_reply_from_an_older_playlist_request_is_dropped() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.request_playlists();
    app.request_playlists();
    let epochs: Vec<u64> = sent(&mut plex)
        .into_iter()
        .filter_map(|c| match c {
            PlexCmd::LoadPlaylists { epoch } => Some(epoch),
            _ => None,
        })
        .collect();
    assert_eq!(epochs.len(), 2);

    app.handle_msg(playlists_reply(epochs[0], &["old"]));
    assert!(app.playlists.list.items.is_empty());
    app.handle_msg(playlists_reply(epochs[1], &["new"]));
    assert_eq!(app.playlists.list.items[0].rating_key, "new");
}

#[tokio::test]
async fn a_rename_confirmed_while_the_list_loads_asks_again_and_the_old_reply_is_dropped() {
    let (mut app, mut plex) = writable_app().await;
    app.playlists.list.items = vec![listed_playlist("p1", "Road Trip", 3)];
    app.playlists.list.state.select(Some(0));
    app.request_playlists();
    let stale = app.playlists.list_epoch;
    sent(&mut plex);

    app.handle_msg(Msg::PlaylistEdited(EditReply::Renamed {
        id: "p1".into(),
        name: "Old name".into(),
        title: "Night".into(),
        outcome: Change::Done,
    }));
    assert!(matches!(&sent(&mut plex)[..], [PlexCmd::LoadPlaylists { epoch }] if *epoch > stale));

    app.handle_msg(playlists_reply(stale, &["p1"]));
    assert_eq!(app.playlists.list.items[0].title, "Night");
}

#[tokio::test]
async fn a_delete_confirmed_while_the_list_loads_asks_again() {
    let (mut app, mut plex) = writable_app().await;
    app.playlists.list.items = vec![listed_playlist("p1", "Road Trip", 3)];
    app.request_playlists();
    let stale = app.playlists.list_epoch;
    sent(&mut plex);

    app.handle_msg(Msg::PlaylistEdited(EditReply::Deleted {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: Change::Done,
    }));
    assert!(matches!(&sent(&mut plex)[..], [PlexCmd::LoadPlaylists { .. }]));
    app.handle_msg(playlists_reply(stale, &["p1"]));
    assert!(app.playlists.list.items.is_empty());
}

#[tokio::test]
async fn a_failed_playlist_load_shows_the_error_and_opening_the_tab_asks_again() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.request_playlists();
    sent(&mut plex);
    let epoch = app.playlists.list_epoch;
    app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Err("loading playlists: down".into()) });
    assert!(app.status.contains("down") && app.status_error, "{}", app.status);

    app.handle_msg(key('4'));
    assert!(matches!(&sent(&mut plex)[..], [PlexCmd::LoadPlaylists { .. }]));
}

#[tokio::test]
async fn a_playlist_reload_keeps_the_cursor_on_the_same_track_when_rows_shift() {
    let (mut app, _plex) = new_app_with_plex().await;
    open_playlist(&mut app, false, 5);
    app.playlists.tracks.state.select(Some(3));
    app.request_playlists();
    load_playlists(&mut app, &["p1"]);

    app.handle_msg(Msg::PlaylistItemsLoaded {
        rating_key: "p1".into(),
        tracks: tracks_with_items(&[8, 9, 0, 1, 2, 3, 4]),
    });
    assert_eq!(app.playlists.tracks.state.selected(), Some(5));
}

#[tokio::test]
async fn pressing_4_on_playlists_does_not_reload_a_stale_list() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.tab = Tab::Playlists;
    stale_playlists(&mut app);
    app.handle_msg(key('4'));
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn a_playlist_reload_with_focus_on_the_list_keeps_the_preview_row() {
    let (mut app, _plex) = new_app_with_plex().await;
    open_playlist(&mut app, false, 5);
    app.playlists.focus = PlaylistsCol::List;
    app.request_playlists();
    load_playlists(&mut app, &["p1"]);

    app.handle_msg(Msg::PlaylistItemsLoaded {
        rating_key: "p1".into(),
        tracks: tracks_with_items(&[8, 9, 0, 1, 2, 3, 4]),
    });
    assert_eq!(app.playlists.tracks.state.selected(), Some(0));
}

fn is_typing(app: &TestApp, text: &str) -> bool {
    app.filter_typing().is_some_and(|(typed, ..)| typed == text)
}

#[tokio::test]
async fn a_browser_reload_waits_for_the_filter_being_typed() {
    let without_the_artist = || Msg::ArtistsLoaded(vec![artist("a0")]);
    let without_the_album = || Msg::AlbumsLoaded {
        artist_key: "a1".into(),
        albums: vec![album("b0", "Alpha", "x", 2001)],
    };
    let cases = [
        (BrowserCol::Tracks, without_the_artist(), BrowserCol::Artists),
        (BrowserCol::Albums, without_the_artist(), BrowserCol::Artists),
        (BrowserCol::Tracks, without_the_album(), BrowserCol::Albums),
    ];
    for (column, reply, after) in cases {
        let (mut app, _plex) = open_browser().await;
        app.browser.focus = column;
        keys(&mut app, "/a");
        app.handle_msg(reply);
        keys(&mut app, "ia");
        assert!(is_typing(&app, "aia"));
        assert!(app.queue.items.is_empty(), "a typed letter must not add a track");
        app.handle_msg(enter());
        assert_eq!(app.browser.focus, after);
        assert!(app.browser.tracks.items.is_empty());
    }
}

#[tokio::test]
async fn a_newer_artist_list_replaces_one_kept_back() {
    let (mut app, _plex) = open_browser().await;
    keys(&mut app, "/a");
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0")]));
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0"), artist("a1")]));
    app.handle_msg(enter());
    assert_eq!(app.browser.artists.items.len(), 2);
    assert_eq!(app.browser.focus, BrowserCol::Tracks);
}

#[tokio::test]
async fn a_closing_playlist_waits_for_the_filter_being_typed() {
    for deleted_here in [false, true] {
        let (mut app, _plex) = writable_app().await;
        open_playlist(&mut app, false, 5);
        let id = app.playlists.tracks_for.clone().expect("an open playlist");
        let closed = id.clone();
        keys(&mut app, "/a");
        if deleted_here {
            app.handle_msg(Msg::PlaylistEdited(EditReply::Deleted {
                id,
                name: "x".into(),
                outcome: Change::Done,
            }));
        } else {
            load_playlists(&mut app, &["other"]);
        }
        keys(&mut app, "ia");
        assert!(is_typing(&app, "aia"));
        app.handle_msg(key_code(KeyCode::Esc));
        assert_ne!(app.playlists.tracks_for, Some(closed));
        assert_eq!(app.playlists.focus, shmc::ui::app::PlaylistsCol::List);
    }
}

#[tokio::test]
async fn quitting_while_typing_applies_a_delete_that_was_kept_back() {
    let deleted = || {
        Msg::PlaylistEdited(EditReply::Deleted {
            id: "p1".into(),
            name: "Road Trip".into(),
            outcome: Change::Done,
        })
    };
    for before_the_quit in [true, false] {
        let (mut app, _plex) = writable_app().await;
        open_playlist(&mut app, false, 5);
        run_cmd(&mut app, "delete");
        keys(&mut app, "y/a");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        if before_the_quit {
            app.handle_msg(deleted());
        } else {
            tx.send(deleted()).unwrap();
        }
        app.handle_msg(Msg::Quit);
        assert!(app.finish_playlist_edits(&mut rx, Duration::from_millis(100)));
        assert!(app.playlists.list.items.is_empty());
    }
}
