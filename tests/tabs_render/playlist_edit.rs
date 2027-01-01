use super::*;
use shmc::plex::playlist_edit::{
    AddOutcome, EditReply, PlaylistEdit, RemoveOutcome, RestoreOutcome,
};
use shmc::ui::app::{AddKind, BrowserCol};

pub(super) type Plex = tokio::sync::mpsc::UnboundedReceiver<PlexCmd>;

pub(super) async fn writable_app() -> (TestApp, Plex) {
    let (mut app, plex) = new_app_with_plex().await;
    app.allow_writes = true;
    (app, plex)
}

pub(super) fn edits(plex: &mut Plex) -> Vec<PlaylistEdit> {
    sent(plex)
        .into_iter()
        .filter_map(|c| match c {
            PlexCmd::EditPlaylist(e) => Some(e),
            _ => None,
        })
        .collect()
}

pub(super) fn with_playlists(app: &mut App) {
    app.playlists.list.items = vec![
        listed_playlist("p1", "Road Trip", 3),
        listed_playlist("p2", "Night Drive", 5),
        Playlist { smart: true, ..listed_playlist("p3", "Road Mix", 40) },
    ];
}

pub(super) fn queue_with_cursor(app: &mut App, n: usize, at: usize) {
    app.tab = Tab::Queue;
    app.queue.items = (0..n).map(track).collect();
    app.queue.state.select(Some(at));
}

#[tokio::test]
async fn without_allow_writes_no_playlist_change_reaches_plex() {
    let (mut app, mut plex) = new_app_with_plex().await;
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "save Road trip");
    run_cmd(&mut app, "add");
    assert!(app.playlist_picker().is_none());
    open_playlist(&mut app, false, 3);
    keys(&mut app, "dJKu");
    run_cmd(&mut app, "rename Night");
    run_cmd(&mut app, "delete");
    assert!(app.status.contains("read-only"), "{}", app.status);
    app.handle_msg(key('y'));
    assert_eq!(playlist_keys(&app), ["t0", "t1", "t2"]);
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn add_by_name_matches_any_case() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add night DRIVE");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), keys.as_slice()), ("p2", &["t1".to_string()][..]));
}

#[tokio::test]
async fn add_acts_on_the_track_highlighted_when_the_command_began() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    app.current = Some(1);
    app.stopped = false;
    keys(&mut app, ":add Night Drive");
    app.handle_msg(playlist_pos(2));
    assert_eq!(app.queue.state.selected(), Some(2), "the Queue follows");
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(keys[..], ["t1"]);
}

#[tokio::test]
async fn add_acts_on_the_album_highlighted_when_the_command_began() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    app.tab = Tab::Browser;
    app.browser.focus = shmc::ui::app::BrowserCol::Albums;
    app.browser.albums_for = Some("a1".into());
    let album = |k| super::discover::album(k, k, "x", 2001);
    app.browser.albums.items = vec![album("b0"), album("b1")];
    app.browser.albums.state.select(Some(0));
    keys(&mut app, ":add Night Drive");
    app.handle_msg(Msg::AlbumsLoaded { artist_key: "a1".into(), albums: vec![album("b1")] });
    app.handle_msg(enter());
    let read = last_sent(&mut plex, |c| match c {
        PlexCmd::ResolveAddTracks { key, .. } => Some(key),
        _ => None,
    });
    assert_eq!(read.as_deref(), Some("b0"));
}

#[tokio::test]
async fn add_begun_before_the_tracks_loaded_says_why_nothing_happened() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    app.tab = Tab::Browser;
    app.browser.focus = shmc::ui::app::BrowserCol::Tracks;
    app.browser.tracks_for = Some("b1".into());
    keys(&mut app, ":add Night Drive");
    app.handle_msg(Msg::TracksLoaded { album_key: "b1".into(), tracks: vec![track(0)] });
    app.handle_msg(enter());
    assert!(app.status_error && app.status.contains("nothing was highlighted"), "{}", app.status);
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn a_refused_add_keeps_the_selection() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    app.playlists.list.items.push(Playlist { smart: true, ..listed_playlist("s", "Smart", 4) });
    queue_with_cursor(&mut app, 3, 0);
    keys(&mut app, "vj");
    run_cmd(&mut app, "add Smart");
    assert!(app.visual.is_some());
    run_cmd(&mut app, "add Night Drive");
    assert!(app.visual.is_none());
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Add { keys, .. }] if keys[..] == ["t0", "t1"]));

    keys(&mut app, "v");
    run_cmd(&mut app, "add Night Drive");
    assert!(app.status.contains("still running"), "{}", app.status);
    assert!(app.visual.is_some());
}

#[tokio::test]
async fn a_cancelled_add_keeps_the_selection() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 0);
    keys(&mut app, "vj");
    run_cmd(&mut app, "add");
    app.handle_msg(key_code(KeyCode::Esc));
    assert_eq!(app.visual_range(), Some((0, 1)), "the picker");
    run_cmd(&mut app, "add Brand New");
    app.handle_msg(key('n'));
    assert_eq!(app.visual_range(), Some((0, 1)), "the question");
    assert!(sent(&mut plex).is_empty());

    run_cmd(&mut app, "add Brand New");
    app.handle_msg(key('y'));
    assert!(app.visual.is_none());
}

#[tokio::test]
async fn add_by_unknown_name_creates_it_after_y() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add Brand New");
    assert!(sent(&mut plex).is_empty(), "created without asking");
    app.handle_msg(key('y'));
    let created = last_sent(&mut plex, |c| match c {
        PlexCmd::SavePlaylist { name, keys } => Some((name, keys)),
        _ => None,
    });
    assert_eq!(created, Some(("Brand New".to_string(), vec!["t1".to_string()])));
}

#[tokio::test]
async fn add_by_unknown_name_cancels_on_another_key() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add Brand New");
    app.handle_msg(key('n'));
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn add_by_the_name_of_a_smart_playlist_sends_nothing() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add road mix");
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.contains("smart playlist"), "{}", app.status);
}

#[tokio::test]
async fn a_second_change_waits_for_the_first() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add Road Trip");
    run_cmd(&mut app, "add Night Drive");
    assert_eq!(edits(&mut plex).len(), 1);
    assert!(app.status.contains("still running"), "{}", app.status);
    let outcome = AddOutcome { added: 1, unique: 1, error: None };
    app.handle_msg(Msg::PlaylistEdited(EditReply::Added {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome,
    }));
    run_cmd(&mut app, "add Night Drive");
    assert_eq!(edits(&mut plex).len(), 1);
}

#[tokio::test]
async fn added_tracks_update_the_count_the_order_and_the_open_preview() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    app.playlists.preview_cache.insert("p2".into(), vec![track(0)]);
    app.playlists.tracks_for = Some("p2".into());
    let outcome = AddOutcome { added: 2, unique: 3, error: None };
    app.handle_msg(Msg::PlaylistEdited(EditReply::Added {
        id: "p2".into(),
        name: "Night Drive".into(),
        outcome,
    }));
    assert_eq!(app.playlists.list.items[1].item_count, Some(7));
    assert!(app.playlists.list.items[1].updated_at.is_some());
    assert!(app.status.contains("added 2 tracks") && app.status.contains("1 already there"));
    assert!(!app.playlists.preview_cache.contains_key("p2"));
    let reloaded = last_sent(&mut plex, |c| match c {
        PlexCmd::LoadPlaylistPreview { key, .. } => Some(key),
        _ => None,
    });
    assert_eq!(reloaded.as_deref(), Some("p2"));
}

pub(super) fn open_playlist(app: &mut App, smart: bool, n: usize) {
    app.tab = Tab::Playlists;
    app.playlists.list.items =
        vec![Playlist { smart, ..listed_playlist("p1", "Road Trip", n as u32) }];
    app.playlists.list.state.select(Some(0));
    app.playlists.focus = PlaylistsCol::Items;
    app.playlists.tracks_for = Some("p1".into());
    app.playlists.tracks_total = Some(n);
    app.playlists.tracks.items =
        (0..n).map(|i| Track { playlist_item_id: Some(format!("i{i}")), ..track(i) }).collect();
    app.playlists.tracks.state.select(Some(0));
}

pub(super) fn removed(ids: &[&str], error: Option<&str>) -> Msg {
    Msg::PlaylistEdited(EditReply::Removed {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RemoveOutcome {
            removed: ids.iter().map(|i| i.to_string()).collect(),
            error: error.map(String::from),
        },
    })
}

pub(super) fn playlist_keys(app: &App) -> Vec<String> {
    app.playlists.tracks.items.iter().map(|t| t.rating_key.clone()).collect()
}

#[tokio::test]
async fn reloading_the_open_playlist_after_an_edit_keeps_the_cursor() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    app.playlists.tracks.state.select(Some(3));
    app.handle_msg(removed(&["i1"], None));
    app.handle_msg(Msg::PlaylistEdited(EditReply::Restored {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RestoreOutcome { restored: 1, left_at_end: 0, error: None },
    }));
    let tracks: Vec<Track> = ["i0", "n1", "i2", "i3", "i4"]
        .iter()
        .enumerate()
        .map(|(i, id)| Track { playlist_item_id: Some(id.to_string()), ..track(i) })
        .collect();
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks: tracks.clone() });
    assert_eq!(app.playlists.tracks.state.selected(), Some(3));
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks });
    app.handle_msg(Msg::PreviewFailed { key: "p1".into() });
    assert_eq!(app.playlists.tracks_for.as_deref(), Some("p1"));
    assert_eq!(app.playlists.tracks.state.selected(), Some(3), "a second reload moved it");
}

pub(super) fn on_album(app: &mut App, key: &str, title: &str) {
    app.tab = Tab::Browser;
    app.browser.focus = BrowserCol::Albums;
    app.browser.albums.items = vec![super::discover::album(key, title, "Artist", 2001)];
    app.browser.albums.state.select(Some(0));
}

pub(super) fn resolved(epoch: u64, keys: &[&str]) -> Msg {
    Msg::AddTracksResolved { epoch, result: Ok(keys.iter().map(|k| k.to_string()).collect()) }
}

pub(super) fn resolve_requests(plex: &mut Plex) -> Vec<(u64, String, AddKind, Option<String>)> {
    sent(plex)
        .into_iter()
        .filter_map(|c| match c {
            PlexCmd::ResolveAddTracks { epoch, key, kind, section } => {
                Some((epoch, key, kind, section))
            }
            _ => None,
        })
        .collect()
}

fn on_artist_hit(app: &mut App, section: Option<&str>) {
    app.tab = Tab::Search;
    app.search.hits = vec![shmc::plex::models::SearchHit {
        kind: shmc::plex::models::HitKind::Artist,
        rating_key: "ar4".into(),
        title: String::new(),
        artist: "Northwind Sounds".into(),
        subtitle: String::new(),
        duration_ms: None,
        album_key: None,
        artist_key: None,
        user_rating: None,
        section: section.map(Into::into),
    }];
    app.search.state.select(Some(0));
}

#[tokio::test]
async fn add_by_name_on_an_artist_hit_adds_without_opening_anything() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    on_artist_hit(&mut app, Some("4"));
    run_cmd(&mut app, "add road trip");
    let asked = resolve_requests(&mut plex);
    let [(epoch, key, kind, section)] = &asked[..] else { panic!("{asked:?}") };
    assert_eq!((key.as_str(), *kind), ("ar4", AddKind::Artist));
    assert_eq!(section.as_deref(), Some("4"));
    assert!(edits(&mut plex).is_empty());
    app.search.focused = true;
    keys(&mut app, "zz");
    app.handle_msg(resolved(*epoch, &["t1", "t2"]));
    assert!(app.playlist_picker().is_none());
    assert_eq!(app.search.input, "zz");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), keys.as_slice()), ("p1", &["t1", "t2"].map(String::from)[..]));
}

#[tokio::test]
async fn add_by_an_unknown_name_asks_before_reading_then_creates() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    on_artist_hit(&mut app, None);
    run_cmd(&mut app, "add Brand New");
    assert!(sent(&mut plex).is_empty(), "read before the question was answered");
    app.handle_msg(key('y'));
    let asked = resolve_requests(&mut plex);
    let [(epoch, ..)] = &asked[..] else { panic!("{asked:?}") };
    app.handle_msg(resolved(*epoch, &["t4", "t5"]));
    let created = last_sent(&mut plex, |c| match c {
        PlexCmd::SavePlaylist { name, keys } => Some((name, keys)),
        _ => None,
    });
    assert_eq!(created, Some(("Brand New".to_string(), vec!["t4".to_string(), "t5".to_string()])));
}

#[tokio::test]
async fn a_named_read_holds_other_playlist_changes_and_still_lands() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    app.queue.items = (0..2).map(track).collect();
    on_album(&mut app, "al7", "Evening Satellite");
    run_cmd(&mut app, "add road trip");
    let epoch = resolve_requests(&mut plex)[0].0;
    run_cmd(&mut app, "add");
    run_cmd(&mut app, "save Later");
    assert!(app.playlist_picker().is_none());
    assert!(sent(&mut plex).is_empty());
    app.handle_msg(resolved(epoch, &["t1"]));
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), keys.as_slice()), ("p1", &["t1".to_string()][..]));
}

#[tokio::test]
async fn quitting_during_a_named_read_still_adds_the_tracks() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    on_album(&mut app, "al7", "Evening Satellite");
    run_cmd(&mut app, "add road trip");
    let epoch = resolve_requests(&mut plex)[0].0;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(resolved(epoch, &["t1"])).unwrap();
    app.finish_playlist_edits(&mut rx, std::time::Duration::from_millis(300));
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Add { .. }]), "{sent:?}");
}

pub(super) fn list_reply(app: &App, list: Vec<Playlist>) -> Msg {
    Msg::PlaylistsLoaded { epoch: app.playlists.list_epoch, result: Ok(list) }
}

#[tokio::test]
async fn a_list_read_while_an_add_runs_is_requested_again_after_the_add() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 0);
    app.request_playlists();
    run_cmd(&mut app, "add Road Trip");
    assert_eq!(edits(&mut plex).len(), 1);
    let reply = list_reply(&app, vec![listed_playlist("p1", "Road Trip", 6)]);
    app.handle_msg(reply);
    app.handle_msg(Msg::PlaylistEdited(EditReply::Added {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: AddOutcome { added: 3, unique: 3, error: None },
    }));
    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadPlaylists { .. })));
}

#[tokio::test]
async fn a_failed_save_reloads_the_playlists() {
    let (mut app, mut plex) = writable_app().await;
    let reason = "request failed; check Plex, it may have been created".into();
    app.handle_msg(Msg::PlaylistSaved(shmc::plex::SaveOutcome::Failed { reason }));
    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadPlaylists { .. })));
    let epoch = app.playlists.list_epoch;
    app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Err("loading playlists: down".into()) });
    assert!(app.status.contains("may have been created"), "{}", app.status);
}
