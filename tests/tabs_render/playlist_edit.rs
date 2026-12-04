use super::*;
use ratatui::backend::TestBackend;
use shmc::plex::playlist_edit::{AddOutcome, EditReply, PlaylistEdit};
use shmc::ui::app::BrowserCol;

type Plex = tokio::sync::mpsc::UnboundedReceiver<PlexCmd>;

fn edits(plex: &mut Plex) -> Vec<PlaylistEdit> {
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
async fn picker_adds_the_visual_range_to_the_chosen_playlist() {
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, _plex) = new_app_with_plex().await;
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
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, mut plex) = new_app_with_plex().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add night DRIVE");
    let sent = edits(&mut plex);
    let [PlaylistEdit::Add { id, keys, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!((id.as_str(), keys.as_slice()), ("p2", &["t1".to_string()][..]));
}

#[tokio::test]
async fn add_by_unknown_name_creates_it_after_y() {
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, mut plex) = new_app_with_plex().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add Brand New");
    app.handle_msg(key('n'));
    assert!(sent(&mut plex).is_empty());
}

#[tokio::test]
async fn add_by_the_name_of_a_smart_playlist_sends_nothing() {
    let (mut app, mut plex) = new_app_with_plex().await;
    with_playlists(&mut app);
    queue_with_cursor(&mut app, 3, 1);
    run_cmd(&mut app, "add road mix");
    assert!(sent(&mut plex).is_empty());
    assert!(app.status.contains("smart playlist"), "{}", app.status);
}

#[tokio::test]
async fn a_second_change_waits_for_the_first() {
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, mut plex) = new_app_with_plex().await;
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
    let (mut app, _plex) = new_app_with_plex().await;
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
        let (mut app, _plex) = new_app_with_plex().await;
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
