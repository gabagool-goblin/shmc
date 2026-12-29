use super::*;
use shmc::ui::app::BrowserCol;
use shmc::ui::theme as palette;

/// The style of the row's first cell showing `needle`, after a draw at 100x30.
fn row_style(app: &mut App, needle: &str) -> ratatui::style::Style {
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| views::draw(f, app)).unwrap();
    let at =
        locate(&terminal, needle).unwrap_or_else(|| panic!("{needle}\n{}", flatten(&terminal)));
    terminal.backend().buffer().cell(at).unwrap().style()
}

fn playlists_app(app: &mut App) {
    app.tab = Tab::Playlists;
    app.playlists.list.items = (0..3).map(playlist).collect();
    app.playlists.list.state.select(Some(1));
    app.playlists.tracks_for = Some("p1".into());
    app.playlists.tracks.items = (0..5).map(track).collect();
    app.playlists.tracks.state.select(Some(0));
}

#[tokio::test]
async fn only_the_focused_pane_has_the_bright_cursor() {
    let bright = palette::current().bg;
    let soft = palette::current_unfocused().bg;
    let mut app = new_app().await;
    playlists_app(&mut app);
    for (focus, list, tracks) in
        [(PlaylistsCol::List, bright, soft), (PlaylistsCol::Items, soft, bright)]
    {
        app.playlists.focus = focus;
        assert_eq!(row_style(&mut app, "Night Mix 01").bg, list, "{focus:?}");
        assert_eq!(row_style(&mut app, "Starfall! 0").bg, tracks, "{focus:?}");
    }

    app.tab = Tab::Browser;
    app.browser.tracks.items = (0..5).map(track).collect();
    app.browser.tracks.state.select(Some(0));
    for (focus, want) in [(BrowserCol::Albums, soft), (BrowserCol::Tracks, bright)] {
        app.browser.focus = focus;
        assert_eq!(row_style(&mut app, "Starfall! 0").bg, want, "{focus:?}");
    }
}

/// Every cell of a selected row takes the selection's colours, the dim ones too.
#[tokio::test]
async fn selected_rows_are_readable_to_their_last_column() {
    let want = palette::current_unfocused();
    let mut app = new_app().await;
    app.queue.items = (0..5).map(track).collect();
    app.queue.state.select(Some(0));
    app.browser.tracks.items = (0..5).map(track).collect();
    app.browser.tracks.state.select(Some(0));
    app.browser.focus = BrowserCol::Tracks;
    for tab in [Tab::Queue, Tab::Browser] {
        app.visual = None;
        app.tab = tab;
        app.handle_msg(key('v'));
        app.handle_msg(key('j'));
        app.handle_msg(key('j'));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| views::draw(f, &mut app)).unwrap();
        let (x, y) = locate(&terminal, "Starfall! 1").expect("the row");
        let buf = terminal.backend().buffer();
        let row: Vec<_> = (x..98).filter_map(|x| buf.cell((x, y))).collect();
        assert!(row.iter().any(|c| c.symbol() == "4"), "{tab:?}: the length is drawn");
        for c in row.iter().take_while(|c| c.symbol() != "│") {
            assert!(
                c.symbol() == " " && c.bg != want.bg.unwrap()
                    || (Some(c.fg), Some(c.bg)) == (want.fg, want.bg),
                "{tab:?}: {:?} is {:?} on {:?}",
                c.symbol(),
                c.fg,
                c.bg
            );
        }
    }
}

#[tokio::test]
async fn zero_art_pct_hides_the_art_pane() {
    let (mut app, _terminal) = app_with_cover().await;
    app.ui.art_pct = 0;
    for square in [true, false] {
        app.ui.art_square = square;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| views::draw(f, &mut app)).unwrap();
        let (x, _) = locate(&terminal, "Title").expect("queue header");
        assert!(x < 10, "square {square}: Title at {x}\n{}", flatten(&terminal));
    }
}

#[tokio::test]
async fn metadata_shows_under_a_cover_that_is_not_square() {
    let (mut app, _terminal) = app_with_cover().await;
    app.ui.art_square = false;
    app.ui.art_metadata = true;
    app.queue.items = vec![track(0)];
    app.queue.items[0].album = "Under The Cover".into();
    app.ui.queue_columns = vec![];
    app.current = Some(0);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| views::draw(f, &mut app)).unwrap();
    let screen = flatten(&terminal);
    let mut below_header = screen.lines().skip(8);
    assert!(below_header.any(|l| l.starts_with("│ Under The Cover")), "{screen}");
}

#[tokio::test]
async fn cover_and_length_go_when_playback_ends() {
    let (mut app, mut terminal) = app_with_cover().await;
    app.queue.items = vec![track(0)];
    app.current = Some(0);
    app.stopped = false;
    app.duration = 257.0;
    app.handle_msg(Msg::Mpv(MpvEvent::Property {
        name: "playlist-pos".into(),
        value: Some(serde_json::json!(-1)),
    }));
    terminal.draw(|f| views::draw(f, &mut app)).unwrap();
    let screen = flatten(&terminal);
    assert!(screen.contains("No Song") && screen.contains("No cover"), "{screen}");
    assert!(!screen.contains('▀') && !screen.contains("0:00 / 4:17"), "{screen}");

    app.current = Some(0);
    app.stopped = false;
    terminal.draw(|f| views::draw(f, &mut app)).unwrap();
    assert!(app.art.shown_rect.is_some(), "the cover comes back with the track");
}
