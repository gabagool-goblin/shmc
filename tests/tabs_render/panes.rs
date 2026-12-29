use super::*;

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
