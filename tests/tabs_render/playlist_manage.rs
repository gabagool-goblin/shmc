use super::playlist_edit::{edits, open_playlist, removed, writable_app};
use super::*;
use shmc::plex::playlist_edit::{Change, EditReply, PlaylistEdit};

fn renamed_reply(id: &str, title: &str, outcome: Change) -> Msg {
    Msg::PlaylistEdited(EditReply::Renamed {
        id: id.into(),
        name: "Old name".into(),
        title: title.into(),
        outcome,
    })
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
async fn rename_and_delete_act_on_the_playlist_highlighted_when_the_command_began() {
    for on_tracks in [false, true] {
        for command in ["rename New", "delete"] {
            let (mut app, mut plex) = writable_app().await;
            open_playlist(&mut app, false, 3);
            if !on_tracks {
                app.handle_msg(key('h'));
            }
            keys(&mut app, ":");
            keys(&mut app, command);
            let epoch = app.playlists.list_epoch;
            let other = vec![listed_playlist("p2", "Other", 4)];
            app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Ok(other) });
            app.handle_msg(enter());
            app.handle_msg(key('y'));
            let sent = edits(&mut plex);
            let [PlaylistEdit::Rename { id, .. } | PlaylistEdit::Delete { id, .. }] = &sent[..]
            else {
                panic!("{sent:?}")
            };
            assert_eq!(id, "p1", "{command}, on the tracks: {on_tracks}");
        }
    }
}

#[tokio::test]
async fn delete_names_the_playlist_as_a_rename_left_it_while_typing() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    keys(&mut app, ":delete");
    app.handle_msg(renamed_reply("p1", "Night Trip", Change::Done));
    app.handle_msg(enter());
    app.handle_msg(key('y'));
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Delete { name, .. }] if name == "Night Trip"));
}

#[tokio::test]
async fn another_message_does_not_hide_the_delete_question() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    run_cmd(&mut app, "delete");
    let question = app.status.clone();
    app.handle_msg(Msg::PlaylistSaved(shmc::plex::SaveOutcome::Saved {
        name: "Late".into(),
        count: 2,
        repeats_skipped: 0,
    }));
    assert_eq!(app.status, question);
    app.handle_msg(key('n'));
    assert_eq!(app.status, "cancelled · saved 2 tracks to \"Late\"");
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn a_rename_that_lands_under_the_delete_question_changes_its_name() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    run_cmd(&mut app, "delete");
    app.handle_msg(renamed_reply("p1", "Night Trip", Change::Done));
    assert!(app.status.starts_with("delete playlist \"Night Trip\""), "{}", app.status);
    app.handle_msg(key('y'));
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Delete { name, .. }] if name == "Night Trip"));
}

#[tokio::test]
async fn an_answer_names_the_playlist_as_the_question_last_showed_it() {
    let (mut app, mut plex) = writable_app().await;
    open_playlist(&mut app, false, 3);
    run_cmd(&mut app, "delete");
    let shown = app.playlists.list.items.iter().find(|p| p.rating_key == "p1").unwrap();
    let shown = shown.title.clone();
    app.handle_msg(Msg::Error("boom".into()));
    let epoch = app.playlists.list_epoch;
    let list = vec![listed_playlist("p1", "Keep", 3)];
    app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Ok(list) });
    assert_eq!(app.status, "boom");
    app.handle_msg(key('y'));
    let sent = edits(&mut plex);
    assert!(matches!(&sent[..], [PlaylistEdit::Delete { name, .. }] if *name == shown), "{sent:?}");
}

#[tokio::test]
async fn a_command_begun_before_the_list_loaded_says_why_nothing_happened() {
    let (mut app, mut plex) = writable_app().await;
    app.tab = Tab::Playlists;
    keys(&mut app, ":delete");
    let epoch = app.playlists.list_epoch;
    let list = vec![listed_playlist("p1", "Road Trip", 3)];
    app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Ok(list) });
    app.handle_msg(enter());
    assert!(app.status_error && app.status.contains("no playlist"), "{}", app.status);
    app.handle_msg(key('y'));
    assert!(edits(&mut plex).is_empty());
}

#[tokio::test]
async fn a_failed_rename_names_the_playlist_by_its_own_name() {
    for outcome in [Change::Missing, Change::Failed("HTTP 500".into())] {
        let (mut app, _plex) = writable_app().await;
        app.handle_msg(renamed_reply("gone", "Autumn", outcome));
        assert!(app.status.contains("\"Old name\""), "{}", app.status);
    }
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
