use super::playlist_edit::{edits, open_playlist, playlist_keys, removed, writable_app};
use super::*;
use shmc::plex::playlist_edit::{After, EditReply, PlaylistEdit, RestoreItem, RestoreOutcome};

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
async fn removing_every_previewed_track_loads_the_rest() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.playlists.tracks_total = Some(5);
    keys(&mut app, "vjjd");
    sent(&mut plex);
    app.handle_msg(removed(&["i0", "i1", "i2"], None));
    let asked = sent(&mut plex)
        .into_iter()
        .any(|c| matches!(c, PlexCmd::LoadPlaylistPreview { key, .. } if key == "p1"));
    let screen = render(&mut app, 100, 30);
    assert!(asked && !screen.contains("playlist is empty"), "{screen}");
}
