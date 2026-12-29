use super::playlist_edit::{
    edits, list_reply, on_album, open_playlist, queue_with_cursor, resolve_requests, resolved,
    with_playlists, writable_app,
};
use super::*;
use ratatui::backend::TestBackend;
use shmc::plex::playlist_edit::{Change, EditReply, PlaylistEdit};
use shmc::ui::app::{AddKind, BrowserCol};

fn labels(app: &App) -> Vec<String> {
    app.playlist_picker().unwrap().rows.into_iter().map(|r| r.label).collect()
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
async fn a_picker_open_before_the_list_arrives_moves_to_the_match() {
    let (mut app, mut plex) = writable_app().await;
    queue_with_cursor(&mut app, 3, 0);
    run_cmd(&mut app, "add");
    keys(&mut app, "night");
    app.handle_msg(enter());
    assert!(app.playlist_picker().is_some(), "created before the list was known");
    let reply = list_reply(&app, vec![listed_playlist("p2", "Night Drive", 5)]);
    app.handle_msg(reply);
    app.handle_msg(enter());
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(id, "p2");
}

#[tokio::test]
async fn add_by_name_waits_for_the_playlists() {
    let (mut app, mut plex) = writable_app().await;
    queue_with_cursor(&mut app, 3, 0);
    app.request_playlists();
    sent(&mut plex);
    run_cmd(&mut app, "add Night Drive");
    assert!(app.status.contains("still loading"), "{}", app.status);
    app.handle_msg(key('y'));
    assert!(sent(&mut plex).is_empty(), "created without knowing the list");
}
