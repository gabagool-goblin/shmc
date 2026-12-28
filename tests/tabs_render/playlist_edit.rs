use super::*;
use ratatui::backend::TestBackend;
use shmc::plex::playlist_edit::{
    AddOutcome, After, Change, EditReply, PlaylistEdit, RemoveOutcome, RestoreItem, RestoreOutcome,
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

fn with_playlists(app: &mut App) {
    app.playlists.list.items = vec![
        listed_playlist("p1", "Road Trip", 3),
        listed_playlist("p2", "Night Drive", 5),
        Playlist { smart: true, ..listed_playlist("p3", "Road Mix", 40) },
    ];
}

fn queue_with_cursor(app: &mut App, n: usize, at: usize) {
    app.tab = Tab::Queue;
    app.queue.items = (0..n).map(track).collect();
    app.queue.state.select(Some(at));
}

fn labels(app: &App) -> Vec<String> {
    app.playlist_picker().unwrap().rows.into_iter().map(|r| r.label).collect()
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
async fn picker_adds_the_visual_range_to_the_chosen_playlist() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 6, 1);
    keys(&mut app, "vjj");
    run_cmd(&mut app, "add");
    keys(&mut app, "ro");
    assert_eq!(labels(&app)[1..], ["Road Trip"], "a smart playlist was offered");
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, name, keys }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), name.as_str()), ("p1", "Road Trip"));
    assert_eq!(keys, &["t1", "t2", "t3"]);
    assert!(app.playlist_picker().is_none());
    assert!(app.visual.is_none());
}

#[tokio::test]
async fn picker_lists_recently_changed_playlists_first() {
    let (mut app, _plex) = writable_app().await;
    with_playlists(&mut app);
    app.playlists.list.items[0].updated_at = Some(100);
    app.playlists.list.items[1].updated_at = Some(200);
    app.playlists.list.items.push(listed_playlist("p4", "Alpha", 1));
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "add");
    assert_eq!(labels(&app)[1..], ["Night Drive", "Road Trip", "Alpha"]);
}

#[tokio::test]
async fn picker_row_zero_creates_a_playlist_named_by_what_was_typed() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 2);
    run_cmd(&mut app, "add");
    keys(&mut app, "Fresh");
    app.handle_msg(key_code(KeyCode::Up));
    app.handle_msg(key_code(KeyCode::Up));
    app.handle_msg(enter());
    let created = last_sent(&mut plex, |c| match c {
        PlexCmd::SavePlaylist { name, keys } => Some((name, keys)),
        _ => None,
    });
    assert_eq!(created, Some(("Fresh".to_string(), vec!["t2".to_string()])));
}

#[tokio::test]
async fn picker_asks_for_a_name_when_none_was_typed() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "add");
    app.handle_msg(key_code(KeyCode::Up));
    app.handle_msg(enter());
    assert!(sent(&mut plex).is_empty(), "created without a name");
    assert!(app.playlist_picker().unwrap().naming);
    keys(&mut app, "Late");
    app.handle_msg(enter());
    let created = last_sent(&mut plex, |c| match c {
        PlexCmd::SavePlaylist { name, .. } => Some(name),
        _ => None,
    });
    assert_eq!(created.as_deref(), Some("Late"));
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

fn picker_frame(app: &mut App, w: u16, h: u16) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| views::draw(f, app)).unwrap();
    terminal
}

#[tokio::test]
async fn picker_beside_the_cover_is_whole_and_leaves_the_art_alone() {
    for (w, h) in [(80, 30), (60, 24), (40, 50), (120, 40)] {
        let (mut app, _) = app_with_cover().await;
        app.allow_writes = true;
        with_playlists(&mut app);
        queue_with_cursor(&mut app, 3, 1);
        run_cmd(&mut app, "add");
        let mut terminal = picker_frame(&mut app, w, h);
        let shown = app.art.shown_rect.expect("the picker cleared the cover");
        terminal.draw(|f| views::draw(f, &mut app)).unwrap();
        assert_eq!(app.art.shown_rect, Some(shown), "{w}x{h}: the cover was repainted");
        let (x, y) =
            locate(&terminal, "Add track to").unwrap_or_else(|| panic!("{w}x{h}: no title"));
        assert!(x - 2 >= shown.x + shown.width, "{w}x{h}: the box reaches the art pane");
        assert!(locate(&terminal, "Road Trip").is_some(), "{w}x{h}: no row");
        let (cx, cy) = locate(&terminal, " 2/2 ").unwrap_or_else(|| panic!("{w}x{h}: no counter"));
        assert!(cy > y && cx > x, "{w}x{h}: the counter is off the box's bottom edge");
        assert!(locate(&terminal, "Night Drive").is_some(), "{w}x{h}: a row is clipped");
    }
}

#[tokio::test]
async fn picker_on_another_tab_sits_in_the_bottom_right_corner() {
    let (mut app, _plex) = writable_app().await;
    with_playlists(&mut app);
    app.tab = Tab::Browser;
    app.browser.focus = BrowserCol::Tracks;
    app.browser.tracks.items = (0..4).map(track).collect();
    app.browser.tracks.state.select(Some(0));
    run_cmd(&mut app, "add");
    let terminal = picker_frame(&mut app, 80, 30);
    let (x, y) = locate(&terminal, "Add track to").expect("no title");
    let (cx, cy) = locate(&terminal, " 2/2 ").expect("no counter");
    assert!(cy > y && cx > x);
    assert!(cx + 5 < 80 && cy < 29, "the box covers the bottom bar or the edge");
    assert!(locate(&terminal, "Night Drive").is_some());
}

#[tokio::test]
async fn picker_shows_its_own_errors_in_the_prompt_line() {
    for (w, h) in [(80, 30), (40, 24)] {
        let (mut app, _plex) = writable_app().await;
        with_playlists(&mut app);
        queue_with_cursor(&mut app, 3, 0);
        run_cmd(&mut app, "add");
        app.handle_msg(key_code(KeyCode::Up));
        app.handle_msg(enter());
        app.handle_msg(enter());
        let screen = render(&mut app, w, h);
        assert!(screen.contains("new playlist:"), "{w}x{h}: the prompt is gone");
        assert!(screen.contains("type a name"), "{w}x{h}: the error is hidden\n{screen}");
    }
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
async fn d_removes_the_selected_rows_of_a_filtered_list_by_item_id() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 30);
    let titles: Vec<String> = app.playlists.tracks.items.iter().map(|t| t.title.clone()).collect();
    app.playlists.tracks.filter.text = "Starfall! 2".into();
    app.playlists.tracks.filter.apply(titles.len(), |i| titles[i].contains("Starfall! 2"));
    keys(&mut app, "vjd");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Remove { id, item_ids, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(
        (id.as_str(), item_ids.as_slice()),
        ("p1", &["i2".to_string(), "i20".to_string()][..])
    );
    assert!(app.visual.is_none());
}

#[tokio::test]
async fn d_on_one_row_removes_that_row() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "jjd");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Remove { item_ids, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(item_ids, &["i2"]);
}

#[tokio::test]
async fn d_is_refused_on_a_smart_playlist() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, true, 5);
    keys(&mut app, "d");
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn d_is_refused_while_a_playlist_loads_into_the_queue() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 0);
    app.handle_msg(enter());
    let seq = resolve_seqs(&mut plex).pop().expect("a playlist request");
    app.handle_msg(reply(
        seq,
        QueueOutcome::Streaming {
            tracks: (0..3).map(track).collect(),
            confirm: Confirm::Playlist { name: "x".into() },
            load_id: seq,
            total: 500,
        },
    ));
    open_playlist(&mut app, false, 5);
    keys(&mut app, "d");
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn u_is_refused_while_a_playlist_loads_into_the_queue() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 0);
    app.handle_msg(enter());
    let seq = resolve_seqs(&mut plex).pop().expect("a playlist request");
    app.handle_msg(reply(
        seq,
        QueueOutcome::Streaming {
            tracks: (0..3).map(track).collect(),
            confirm: Confirm::Playlist { name: "x".into() },
            load_id: seq,
            total: 500,
        },
    ));
    open_playlist(&mut app, false, 5);
    app.handle_msg(removed(&["i1"], None));
    keys(&mut app, "u");
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn d_is_refused_while_another_change_runs() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "dd");
    assert_eq!(edits(&mut plex).len(), 1);
}

#[tokio::test]
async fn removal_reply_drops_the_rows_and_fixes_the_counts() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 7);
    app.playlists.tracks.state.select(Some(4));
    app.handle_msg(removed(&["i1", "i2", "i4"], None));
    assert_eq!(playlist_keys(&app), ["t0", "t3", "t5", "t6"]);
    assert_eq!(app.playlists.tracks_total, Some(4));
    assert_eq!(app.playlists.list.items[0].item_count, Some(4));
    assert_eq!(app.playlists.tracks.state.selected(), Some(3));
}

#[tokio::test]
async fn partial_removal_drops_only_what_went() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    app.handle_msg(removed(&["i1"], Some("Plex returned HTTP 500")));
    assert_eq!(playlist_keys(&app), ["t0", "t2", "t3"]);
    assert!(app.status_error && app.status.contains("500"), "{}", app.status);
}

#[tokio::test]
async fn u_puts_the_last_removal_back_where_it_was() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 7);
    app.handle_msg(removed(&["i1", "i2", "i4"], None));
    keys(&mut app, "u");
    let item = |key: &str, after| RestoreItem { key: key.into(), after };
    let sent = edits(&mut plex);
    let [PlaylistEdit::Restore { id, items, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p1");
    assert_eq!(
        items,
        &[
            item("t1", After::Item("i0".into())),
            item("t2", After::Previous),
            item("t4", After::Item("i3".into())),
        ]
    );
}

#[tokio::test]
async fn u_at_the_top_anchors_to_the_top() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.handle_msg(removed(&["i0"], None));
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Restore { items, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(items, &[RestoreItem { key: "t0".into(), after: After::Top }]);
}

#[tokio::test]
async fn u_undoes_one_removal_once() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "u");
    assert!(sent(&mut plex).is_empty(), "nothing was removed");
    app.handle_msg(removed(&["i1"], None));
    app.handle_msg(removed(&["i2"], None));
    keys(&mut app, "u");
    let sent_edits = edits(&mut plex);
    let [PlaylistEdit::Restore { items, .. }] = &sent_edits[..] else { panic!("{sent_edits:?}") };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].key, "t2", "only the last removal comes back");
    app.handle_msg(Msg::PlaylistEdited(EditReply::Restored {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RestoreOutcome { restored: 1, left_at_end: 0, error: None },
    }));
    keys(&mut app, "u");
    assert!(edits(&mut plex).is_empty(), "the record was used up");
}

#[tokio::test]
async fn put_back_refreshes_the_open_playlist() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    app.handle_msg(removed(&["i1"], None));
    app.handle_msg(Msg::PlaylistEdited(EditReply::Restored {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RestoreOutcome { restored: 1, left_at_end: 1, error: None },
    }));
    assert_eq!(app.playlists.list.items[0].item_count, Some(5));
    assert!(app.status.contains("1 at the end"), "{}", app.status);
    let reloaded = last_sent(&mut plex, |c| match c {
        PlexCmd::LoadPlaylistPreview { key, .. } => Some(key),
        _ => None,
    });
    assert_eq!(reloaded.as_deref(), Some("p1"));
}

#[tokio::test]
async fn a_put_back_that_changed_nothing_can_be_tried_again() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    app.handle_msg(removed(&["i1"], None));
    keys(&mut app, "u");
    assert_eq!(edits(&mut plex).len(), 1);
    app.handle_msg(Msg::PlaylistEdited(EditReply::Restored {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RestoreOutcome {
            restored: 0,
            left_at_end: 0,
            error: Some("Plex returned HTTP 500".into()),
        },
    }));
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Restore { .. }]), "{sent:?}");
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

fn renamed_reply(id: &str, title: &str, outcome: Change) -> Msg {
    Msg::PlaylistEdited(EditReply::Renamed { id: id.into(), title: title.into(), outcome })
}

fn deleted_reply(id: &str, name: &str, outcome: Change) -> Msg {
    Msg::PlaylistEdited(EditReply::Deleted { id: id.into(), name: name.into(), outcome })
}

#[tokio::test]
async fn rename_sends_the_highlighted_playlist_and_the_new_name() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 1);
    run_cmd(&mut app, "rename Late  Drive");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Rename { id, title, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), title.as_str()), ("p1", "Late  Drive"));
}

#[tokio::test]
async fn rename_to_another_playlists_name_sends_nothing() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 1);
    run_cmd(&mut app, "rename night MIX 02");
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.contains("already exists"), "{}", app.status);
}

#[tokio::test]
async fn rename_and_delete_only_work_in_the_playlists_tab() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 1);
    app.tab = Tab::Browser;
    run_cmd(&mut app, "rename x");
    run_cmd(&mut app, "delete");
    app.handle_msg(key('y'));
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn rename_reply_sorts_the_list_and_keeps_the_cursor_on_the_playlist() {
    let (mut app, _plex) = writable_app().await;
    app.tab = Tab::Playlists;
    app.playlists.list.items = vec![
        listed_playlist("a", "Alpha", 1),
        listed_playlist("m", "Mid", 1),
        listed_playlist("z", "Zed", 1),
    ];
    app.playlists.list.state.select(Some(1));
    app.handle_msg(renamed_reply("m", "Zulu", Change::Done));
    let titles: Vec<&str> = app.playlists.list.items.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(titles, ["Alpha", "Zed", "Zulu"]);
    assert_eq!(app.playlists.list.state.selected(), Some(2));
}

#[tokio::test]
async fn rename_that_hides_the_playlist_from_the_filter_keeps_a_selection() {
    let (mut app, _plex) = writable_app().await;
    app.tab = Tab::Playlists;
    app.playlists.list.items = vec![
        listed_playlist("a", "Road Mix", 1),
        listed_playlist("m", "Road Trip", 1),
        listed_playlist("z", "Zed", 1),
    ];
    let titles: Vec<String> = app.playlists.list.items.iter().map(|p| p.title.clone()).collect();
    app.playlists.list.filter.text = "road".into();
    app.playlists.list.filter.apply(titles.len(), |i| titles[i].to_lowercase().contains("road"));
    app.playlists.list.state.select(Some(1));
    app.handle_msg(renamed_reply("m", "Night", Change::Done));
    assert_eq!(app.playlists.list.state.selected(), Some(0));
}

#[tokio::test]
async fn delete_asks_first_and_deletes_after_y() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 2);
    run_cmd(&mut app, "delete");
    assert!(sent(&mut plex).is_empty(), "deleted without asking");
    app.handle_msg(key('y'));
    let sent = edits(&mut plex);
    let [PlaylistEdit::Delete { id, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p2");
}

#[tokio::test]
async fn delete_is_cancelled_by_another_key() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 2);
    run_cmd(&mut app, "delete");
    app.handle_msg(key('n'));
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn delete_reply_drops_the_row_and_clears_the_open_tracks() {
    let (mut app, _plex) = writable_app().await;
    on_playlist(&mut app, 2);
    app.playlists.tracks_for = Some("p2".into());
    app.playlists.tracks.items = (0..3).map(track).collect();
    app.playlists.preview_cache.insert("p2".into(), vec![track(0)]);
    app.handle_msg(deleted_reply("p2", "Night Mix 02", Change::Done));
    assert_eq!(app.playlists.list.items.len(), 2);
    assert_eq!(app.playlists.list.state.selected(), Some(1));
    assert!(app.playlists.tracks.items.is_empty());
    assert_ne!(app.playlists.tracks_for.as_deref(), Some("p2"));
    assert!(app.playlists.preview_cache.is_empty());
}

#[tokio::test]
async fn deleting_a_playlist_drops_its_undo() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    app.handle_msg(removed(&["i1"], None));
    app.handle_msg(deleted_reply("p1", "Road Trip", Change::Done));
    app.tab = Tab::Playlists;
    keys(&mut app, "u");
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn a_playlist_gone_from_the_server_reloads_the_list() {
    let (mut app, mut plex) = writable_app().await;
    on_playlist(&mut app, 1);
    app.handle_msg(renamed_reply("p1", "New", Change::Missing));
    assert!(app.status.contains("no longer on the server"), "{}", app.status);
    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadPlaylists { .. })));
    assert_eq!(app.playlists.list.items[1].title, "Night Mix 01");
}

fn on_album(app: &mut App, key: &str, title: &str) {
    app.tab = Tab::Browser;
    app.browser.focus = BrowserCol::Albums;
    app.browser.albums.items = vec![super::discover::album(key, title, "Artist", 2001)];
    app.browser.albums.state.select(Some(0));
}

fn resolved(epoch: u64, keys: &[&str]) -> Msg {
    Msg::AddTracksResolved { epoch, result: Ok(keys.iter().map(|k| k.to_string()).collect()) }
}

fn resolve_requests(plex: &mut Plex) -> Vec<(u64, String, AddKind, Option<String>)> {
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
async fn add_on_an_album_row_opens_the_picker_and_waits_for_the_tracks() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    on_album(&mut app, "al7", "Evening Satellite");
    run_cmd(&mut app, "add");
    let asked = resolve_requests(&mut plex);
    let [(epoch, key, kind, section)] = &asked[..] else { panic!("{asked:?}") };
    assert_eq!((key.as_str(), *kind, section), ("al7", AddKind::Album, &None));
    assert!(app.playlist_picker().is_some(), "the picker waited for the tracks");
    keys(&mut app, "night");
    app.handle_msg(enter());
    assert!(edits(&mut plex).is_empty(), "added before the tracks were known");
    assert!(app.status.contains("still reading the album"), "{}", app.status);
    assert!(app.playlist_picker().is_some());
    app.handle_msg(resolved(*epoch, &["t9", "t3", "t5"]));
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), keys.as_slice()), ("p2", &["t9", "t3", "t5"].map(String::from)[..]));
}

#[tokio::test]
async fn closing_the_picker_during_the_read_drops_the_reply() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    on_album(&mut app, "al7", "Evening Satellite");
    run_cmd(&mut app, "add");
    let epoch = resolve_requests(&mut plex)[0].0;
    app.handle_msg(key_code(KeyCode::Esc));
    app.handle_msg(resolved(epoch, &["t1"]));
    assert!(app.playlist_picker().is_none());
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn a_failed_read_closes_the_picker() {
    let (mut app, _plex) = writable_app().await;
    with_playlists(&mut app);
    on_album(&mut app, "al7", "Evening Satellite");
    run_cmd(&mut app, "add");
    app.handle_msg(Msg::AddTracksResolved { epoch: 1, result: Err("reading album: down".into()) });
    assert!(app.playlist_picker().is_none());
    assert!(app.status.contains("reading album: down"), "{}", app.status);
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

#[tokio::test]
async fn picker_title_names_the_album_and_shortens_it_to_fit() {
    for (w, h, name, whole) in [
        (80, 30, "Evening Satellite", true),
        (80, 30, "An Extremely Long Album Title That Cannot Fit The Box", false),
        (30, 50, "Evening Satellite", false),
    ] {
        let (mut app, _plex) = writable_app().await;
        with_playlists(&mut app);
        on_album(&mut app, "al7", name);
        run_cmd(&mut app, "add");
        let terminal = picker_frame(&mut app, w, h);
        let (x, y) = locate(&terminal, " Add ").unwrap_or_else(|| panic!("{w}x{h}: no title"));
        let screen = flatten(&terminal);
        let line = screen.lines().nth(y as usize).unwrap();
        let title: String = line
            .chars()
            .skip(x as usize)
            .take_while(|&c| !['─', '╮', '┐', '╗'].contains(&c))
            .collect();
        assert!(title.ends_with(" to "), "{w}x{h}: {title:?} lost its ending");
        assert_eq!(title.contains(name), whole, "{w}x{h}: {title:?}");
        if !whole {
            assert!(title.contains('…'), "{w}x{h}: {title:?} was cut without an ellipsis");
        }
        let after: String = line.chars().skip(x as usize).collect();
        assert!(after.contains(['╮', '┐', '╗']), "{w}x{h}: the title runs past the corner");
    }
}

fn list_reply(app: &App, list: Vec<Playlist>) -> Msg {
    Msg::PlaylistsLoaded { epoch: app.playlists.list_epoch, result: Ok(list) }
}

#[tokio::test]
async fn a_list_reload_keeps_the_picker_on_the_same_playlist() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "add");
    app.handle_msg(key_code(KeyCode::Down));
    app.handle_msg(key_code(KeyCode::Down));
    assert_eq!(labels(&app)[2], "Road Trip");
    app.request_playlists();
    let reply = list_reply(
        &app,
        vec![
            listed_playlist("p1", "Road Trip", 3),
            listed_playlist("p2", "Night Drive", 5),
            listed_playlist("p4", "Alpha", 1),
        ],
    );
    app.handle_msg(reply);
    assert_eq!(labels(&app)[1..], ["Alpha", "Night Drive", "Road Trip"]);
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p1");
}

#[tokio::test]
async fn a_list_reload_without_the_picked_playlist_moves_the_picker_to_the_first_row() {
    let (mut app, mut plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "add");
    app.handle_msg(key_code(KeyCode::Down));
    app.handle_msg(key_code(KeyCode::Down));
    app.request_playlists();
    let reply = list_reply(&app, vec![listed_playlist("p2", "Night Drive", 5)]);
    app.handle_msg(reply);
    assert_eq!(app.playlist_picker().unwrap().cursor, 1);
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p2");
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

fn restored(n: usize, left_at_end: usize, error: Option<&str>) -> Msg {
    Msg::PlaylistEdited(EditReply::Restored {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: RestoreOutcome { restored: n, left_at_end, error: error.map(String::from) },
    })
}

#[tokio::test]
async fn a_put_back_that_stopped_partway_can_be_tried_again() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 7);
    app.handle_msg(removed(&["i1", "i2", "i4"], None));
    keys(&mut app, "u");
    assert_eq!(edits(&mut plex).len(), 1);
    app.handle_msg(restored(2, 2, Some("Plex returned HTTP 500")));
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Restore { items, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(items.last().unwrap().key, "t4");
}

#[tokio::test]
async fn the_cursor_stays_on_its_track_when_rows_above_are_removed() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 8);
    keys(&mut app, "djjjj");
    assert_eq!(edits(&mut plex).len(), 1);
    app.handle_msg(removed(&["i0"], None));
    keys(&mut app, "d");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Remove { item_ids, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(item_ids, &["i4"]);
}

#[tokio::test]
async fn a_range_started_during_a_removal_is_dropped() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 8);
    keys(&mut app, "djjjjv");
    app.handle_msg(removed(&["i0"], None));
    assert!(app.visual.is_none());
}

#[tokio::test]
async fn the_cursor_moved_during_a_reload_stays_where_it_is() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 8);
    let tracks = app.playlists.tracks.items.clone();
    app.handle_msg(restored(1, 0, None));
    keys(&mut app, "jjjjj");
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks });
    assert_eq!(app.playlists.tracks.state.selected(), Some(5));
}

#[tokio::test]
async fn a_reload_during_a_removal_keeps_every_removed_track_for_undo() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 6);
    let rows = app.playlists.tracks.items.clone();
    keys(&mut app, "jvjjd");
    assert_eq!(edits(&mut plex).len(), 1);
    let half = rows.iter().filter(|t| t.rating_key != "t1").cloned().collect();
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks: half });
    app.handle_msg(removed(&["i1", "i2", "i3"], None));
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Restore { items, .. }] = &sent[..] else { panic!("{sent:?}") };
    let back: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(back, ["t1", "t2", "t3"]);
}

#[tokio::test]
async fn the_picker_stays_on_its_playlist_when_a_move_is_saved() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    app.playlists
        .list
        .items
        .push(Playlist { updated_at: Some(50), ..listed_playlist("p2", "Night Drive", 5) });
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    run_cmd(&mut app, "add");
    assert_eq!(labels(&app)[1], "Night Drive");
    app.handle_msg(Msg::PlaylistEdited(EditReply::Moved {
        id: "p1".into(),
        name: "Road Trip".into(),
        outcome: Change::Done,
    }));
    edits(&mut plex);
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p2");
}

#[tokio::test]
async fn an_undo_tried_again_reads_the_counts_from_plex() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 7);
    app.handle_msg(removed(&["i1", "i2"], None));
    keys(&mut app, "u");
    app.handle_msg(restored(0, 0, Some("Plex returned HTTP 500")));
    keys(&mut app, "u");
    sent(&mut plex);
    app.handle_msg(restored(2, 0, None));
    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadPlaylists { .. })));
}

#[tokio::test]
async fn a_move_waits_for_a_running_undo() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 7);
    app.handle_msg(removed(&["i1", "i2"], None));
    keys(&mut app, "u");
    let before = playlist_keys(&app);
    keys(&mut app, "J");
    assert_eq!(playlist_keys(&app), before);
    app.handle_msg(restored(1, 1, Some("Plex returned HTTP 500")));
    edits(&mut plex);
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Restore { again: true, .. }]), "{sent:?}");
}

#[tokio::test]
async fn the_reload_after_a_refused_removal_keeps_its_error() {
    let (mut app, _plex) = writable_app().await;
    app.ui.preview_tracks = 4;
    open_playlist(&mut app, false, 8);
    app.playlists.tracks.items.truncate(4);
    let tracks = app.playlists.tracks.items.clone();
    keys(&mut app, "d");
    app.handle_msg(removed(&[], Some("Plex returned HTTP 403")));
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks });
    assert!(app.status_error && app.status.contains("403"), "{}", app.status);
    app.handle_msg(Msg::PreviewFailed { key: "p1".into() });
    assert!(app.status.contains("403"), "{}", app.status);
}

#[tokio::test]
async fn the_picker_border_is_whole_over_wide_text() {
    let (mut app, _plex) = writable_app().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 1, 0);
    run_cmd(&mut app, "add");
    app.tab = Tab::Browser;
    app.browser.tracks.items =
        (0..40).map(|i| Track { title: "天空の花の都".repeat(20), ..track(i) }).collect();
    for w in 200..204 {
        let terminal = picker_frame(&mut app, w, 30);
        let b = terminal.backend().buffer();
        let at = |x: u16, y: u16| b[(x, y)].symbol();
        let titled = |y: &u16| (0..w - 1).any(|x| at(x, *y) == "A" && at(x + 1, *y) == "d");
        let top = (0..30).find(titled).unwrap();
        let right = (0..w).rfind(|&x| at(x, top) == "┐").unwrap();
        let left: String = (top..top + 5).map(|y| at(right - 43, y)).collect();
        assert_eq!(left, "┌│││└", "{w} wide");
    }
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
