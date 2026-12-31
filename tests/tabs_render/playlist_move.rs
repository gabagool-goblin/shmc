use super::playlist_edit::{edits, open_playlist, playlist_keys, removed, writable_app, Plex};
use super::*;
use shmc::playback::MpvCmd;
use shmc::plex::playlist_edit::{After, Change, EditReply, PlaylistEdit};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

async fn app_with_msgs() -> (TestApp, UnboundedReceiver<PlexCmd>, UnboundedReceiver<Msg>) {
    let (mut app, plex, msgs) = new_app_with_msgs(ascii_ui(), &KeyTable::default()).await;
    app.allow_writes = true;
    (app, plex, msgs)
}

async fn when_due(msgs: &mut UnboundedReceiver<Msg>) -> Msg {
    let wait = async {
        loop {
            match msgs.recv().await {
                Some(m @ Msg::PlaylistMoveDue { .. }) => return m,
                Some(_) => {}
                None => panic!("the channel closed"),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait).await.expect("the timer never fired")
}

fn move_of(item: &str, after: Option<&str>) -> (String, Option<String>) {
    (item.to_string(), after.map(String::from))
}

fn moves(sent: Vec<PlaylistEdit>) -> Vec<(String, Option<String>)> {
    sent.into_iter()
        .map(|e| match e {
            PlaylistEdit::Move { item, after, .. } => (item, after),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn moved_reply(outcome: Change) -> Msg {
    Msg::PlaylistEdited(EditReply::Moved { id: "p1".into(), name: "Road Trip".into(), outcome })
}

#[tokio::test]
async fn j_swaps_the_rows_and_the_cursor_follows_before_anything_is_sent() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    let rows = app.playlists.tracks.items.clone();
    app.playlists.preview_cache.insert("p1".into(), rows);
    keys(&mut app, "J");
    assert_eq!(playlist_keys(&app), ["t1", "t0", "t2", "t3"]);
    assert_eq!(app.playlists.tracks.state.selected(), Some(1));
    let cached: Vec<&str> =
        app.playlists.preview_cache["p1"].iter().map(|t| t.rating_key.as_str()).collect();
    assert_eq!(cached, ["t1", "t0", "t2", "t3"]);
    assert!(sent(&mut plex).is_empty(), "sent before the timer");
}

#[tokio::test]
async fn presses_on_one_track_send_one_move_when_the_timer_fires() {
    let (mut app, mut plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "JJJ");
    for _ in 0..3 {
        let due = when_due(&mut msgs).await;
        app.handle_msg(due);
    }
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i3"))]);
    assert_eq!(playlist_keys(&app), ["t1", "t2", "t3", "t0", "t4"]);
}

#[tokio::test]
async fn k_to_the_top_moves_to_the_top() {
    let (mut app, mut plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 4);
    app.playlists.tracks.state.select(Some(2));
    keys(&mut app, "KK");
    for _ in 0..2 {
        let due = when_due(&mut msgs).await;
        app.handle_msg(due);
    }
    assert_eq!(moves(edits(&mut plex)), [move_of("i2", None)]);
    assert_eq!(playlist_keys(&app), ["t2", "t0", "t1", "t3"]);
}

#[tokio::test]
async fn moving_another_track_sends_the_pending_move_at_once() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "J");
    app.playlists.tracks.state.select(Some(3));
    keys(&mut app, "J");
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
    assert_eq!(playlist_keys(&app), ["t1", "t0", "t2", "t4", "t3"]);
}

async fn refuses(app: &mut TestApp, plex: &mut Plex, status: &str) {
    keys(app, "J");
    assert_eq!(playlist_keys(app), ["t0", "t1", "t2"]);
    assert!(app.status.contains(status), "{}", app.status);
    assert!(sent(plex).is_empty());
}

#[tokio::test]
async fn j_is_refused_on_a_smart_playlist() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, true, 3);
    refuses(&mut app, &mut plex, "smart playlist").await;
}

#[tokio::test]
async fn j_is_refused_while_a_playlist_loads_into_the_queue() {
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
    open_playlist(&mut app, false, 3);
    sent(&mut plex);
    refuses(&mut app, &mut plex, "still loading").await;
}

#[tokio::test]
async fn j_is_refused_while_the_track_list_is_filtered() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.playlists.tracks.filter.text = "Starfall".into();
    app.playlists.tracks.filter.apply(3, |_| true);
    refuses(&mut app, &mut plex, "clear the filter").await;
}

#[tokio::test]
async fn j_is_refused_in_visual_mode() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    keys(&mut app, "v");
    refuses(&mut app, &mut plex, "leave visual mode").await;
}

#[tokio::test]
async fn a_due_timer_leaves_the_move_pending_while_another_edit_runs() {
    let (mut app, mut plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 4);
    run_cmd(&mut app, "rename Night Out");
    keys(&mut app, "J");
    let due = when_due(&mut msgs).await;
    app.handle_msg(due);
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Rename { .. }]), "{sent:?}");
    app.handle_msg(Msg::PlaylistEdited(EditReply::Renamed {
        id: "p1".into(),
        name: "Old name".into(),
        title: "Night Out".into(),
        outcome: Change::Done,
    }));
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
}

#[tokio::test]
async fn a_move_made_during_a_save_is_sent_when_the_save_ends() {
    let (mut app, mut plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 4);
    app.queue.items = (0..2).map(track).collect();
    run_cmd(&mut app, "save Later");
    keys(&mut app, "J");
    let due = when_due(&mut msgs).await;
    app.handle_msg(due);
    assert!(edits(&mut plex).is_empty(), "sent during the save");
    app.handle_msg(Msg::PlaylistSaved(shmc::plex::SaveOutcome::Saved {
        name: "Later".into(),
        count: 2,
        repeats_skipped: 0,
    }));
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
}

#[tokio::test]
async fn d_right_after_a_move_is_sent_once_the_move_is_saved() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    keys(&mut app, "d");
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
    app.handle_msg(moved_reply(Change::Done));
    let sent = edits(&mut plex);
    let [PlaylistEdit::Remove { item_ids, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(item_ids, &["i0"]);
}

#[tokio::test]
async fn a_reload_read_before_the_move_was_saved_is_read_again() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    let old = app.playlists.tracks.items.clone();
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    sent(&mut plex);
    app.handle_msg(Msg::PlaylistItemsLoaded { rating_key: "p1".into(), tracks: old });
    assert_eq!(playlist_keys(&app), ["t1", "t0", "t2"], "the stale rows undid the move");
    app.handle_msg(moved_reply(Change::Done));
    let reloaded = last_sent(&mut plex, |c| match c {
        PlexCmd::LoadPlaylistPreview { key, .. } => Some(key),
        _ => None,
    });
    assert_eq!(reloaded.as_deref(), Some("p1"));
}

#[tokio::test]
async fn a_move_drops_the_undo_of_a_removal() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    app.handle_msg(removed(&["i1"], None));
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    app.handle_msg(moved_reply(Change::Done));
    sent(&mut plex);
    keys(&mut app, "u");
    assert!(edits(&mut plex).is_empty(), "u put tracks back after a reorder");
}

#[tokio::test]
async fn a_failed_move_shows_an_error_and_reloads_the_playlist() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 2 });
    assert_eq!(moves(edits(&mut plex)).len(), 1);
    app.handle_msg(moved_reply(Change::Failed("Plex returned HTTP 500".into())));
    assert!(app.status_error && app.status.contains("500"), "{}", app.status);
    assert_eq!(app.playlists.list.items[0].updated_at, None);
    let reload = last_sent(&mut plex, |c| match c {
        PlexCmd::LoadPlaylistPreview { key, .. } => Some(key),
        _ => None,
    });
    assert_eq!(reload.as_deref(), Some("p1"));
}

#[tokio::test]
async fn quitting_sends_a_pending_move_and_returns() {
    let (mut app, mut plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    let started = std::time::Instant::now();
    app.finish_playlist_edits(&mut msgs, Duration::from_millis(100));
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn the_music_stops_while_quitting_waits_for_plex() {
    for (moved, want) in [("J", 1), ("", 0)] {
        let (mut app, _plex, mut msgs) = app_with_msgs().await;
        let (mpv_tx, mut mpv) = unbounded_channel();
        app.mpv.tx = mpv_tx;
        open_playlist(&mut app, false, 4);
        keys(&mut app, moved);
        app.finish_playlist_edits(&mut msgs, Duration::from_millis(50));
        let sent = std::iter::from_fn(|| mpv.try_recv().ok());
        let pauses = sent.filter(|c| matches!(c, MpvCmd::SetPause { paused: true })).count();
        assert_eq!(pauses, want, "{moved:?}");
    }
}

#[tokio::test]
async fn quitting_during_a_save_sends_the_move_once_the_save_ends() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    app.queue.items = (0..2).map(track).collect();
    run_cmd(&mut app, "save Later");
    keys(&mut app, "J");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(Msg::PlaylistSaved(shmc::plex::SaveOutcome::Saved {
        name: "Later".into(),
        count: 2,
        repeats_skipped: 0,
    }))
    .unwrap();
    app.finish_playlist_edits(&mut rx, Duration::from_millis(300));
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
}

#[tokio::test]
async fn j_at_the_last_row_of_a_capped_preview_moves_nothing() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    app.playlists.tracks_total = Some(40);
    app.playlists.tracks.state.select(Some(2));
    keys(&mut app, "J");
    assert_eq!(playlist_keys(&app), ["t0", "t1", "t2"]);
    assert!(app.status.contains("only the first 3 tracks"), "{}", app.status);
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn a_move_made_during_a_removal_never_names_a_removed_track() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "jd");
    keys(&mut app, "kJ");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    edits(&mut plex);
    app.handle_msg(removed(&["i1"], None));
    for (item, after) in moves(edits(&mut plex)) {
        assert!(item != "i1" && after.as_deref() != Some("i1"), "{item} after {after:?}");
    }
}

#[tokio::test]
async fn a_failed_reload_leaves_the_open_playlist_editable() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    app.handle_msg(moved_reply(Change::Failed("Plex returned HTTP 500".into())));
    app.handle_msg(Msg::PreviewFailed { key: "p1".into() });
    assert_eq!(playlist_keys(&app), ["t0", "t1", "t2", "t3"], "the unsaved order stayed");
    edits(&mut plex);
    keys(&mut app, "d");
    assert_eq!(edits(&mut plex).len(), 1);
}

#[tokio::test]
async fn quitting_says_whether_every_change_was_answered() {
    let (mut app, _plex, mut msgs) = app_with_msgs().await;
    open_playlist(&mut app, false, 4);
    assert!(app.finish_playlist_edits(&mut msgs, Duration::from_millis(50)));
    keys(&mut app, "d");
    assert!(!app.finish_playlist_edits(&mut msgs, Duration::from_millis(50)));
}

#[tokio::test]
async fn a_second_move_of_a_track_removed_meanwhile_is_dropped() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 5);
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    keys(&mut app, "Jd");
    edits(&mut plex);
    app.handle_msg(moved_reply(Change::Done));
    app.handle_msg(removed(&["i0"], None));
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Remove { .. }]), "{sent:?}");
}

#[tokio::test]
async fn undo_after_a_failed_move_uses_the_order_plex_has() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "Jd");
    app.handle_msg(moved_reply(Change::Failed("Plex returned HTTP 500".into())));
    app.handle_msg(removed(&["i0"], None));
    edits(&mut plex);
    keys(&mut app, "u");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Restore { items, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(items[0].after, After::Top);
}

#[tokio::test]
async fn a_range_started_during_a_failed_move_is_dropped() {
    let (mut app, _plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    keys(&mut app, "v");
    app.handle_msg(moved_reply(Change::Failed("Plex returned HTTP 500".into())));
    assert!(app.visual.is_none());
}

#[tokio::test]
async fn a_move_after_a_track_removed_meanwhile_is_still_sent_from_another_playlist() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 4);
    keys(&mut app, "J");
    app.handle_msg(Msg::PlaylistMoveDue { epoch: 1 });
    keys(&mut app, "Jkd");
    app.playlists.tracks_for = Some("p2".into());
    app.playlists.tracks.items = vec![track(9)];
    app.handle_msg(moved_reply(Change::Done));
    edits(&mut plex);
    app.handle_msg(removed(&["i2"], None));
    assert_eq!(moves(edits(&mut plex)), [move_of("i0", Some("i1"))]);
}

#[tokio::test]
async fn quitting_says_when_plex_refused_the_last_change() {
    let (mut app, _plex) = writable_app().await;
    app.queue.items = vec![track(0)];
    app.queue.state.select(Some(0));
    app.tab = Tab::Queue;
    app.ui.rating_style = shmc::config::RatingStyle::One;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    keys(&mut app, "r");
    tx.send(Msg::RatingFailed { rating_key: "t0".into(), error: "HTTP 500".into() }).unwrap();
    assert!(!app.finish_playlist_edits(&mut rx, Duration::from_millis(300)));
    keys(&mut app, "rrr");
    tx.send(Msg::RatingFailed { rating_key: "t0".into(), error: "HTTP 500".into() }).unwrap();
    let title = "Starfall!".into();
    tx.send(Msg::Rated { rating_key: "t0".into(), rating: Some(10), title }).unwrap();
    assert!(app.finish_playlist_edits(&mut rx, Duration::from_millis(300)));
}
