use super::*;
use shmc::ui::scroll::{compute_offset, ScrollId};

#[tokio::test]
async fn queue_follow_pins_playing_until_browse() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..300).map(track).collect();
    app.current = Some(0);
    app.queue.state.select(Some(0));
    app.stopped = false;

    let _ = render(&mut app, 120, 40);
    let visible = app.scroll.visible(ScrollId::Queue);
    assert!(visible > 0 && visible < 300, "unexpected queue height {visible}");

    app.handle_msg(playlist_pos(80));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(80));
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        80,
        "the playing row must be the first visible queue row"
    );
    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        80,
        "top alignment must persist across repaints"
    );

    app.handle_msg(key('j'));
    assert_eq!(app.queue.state.selected(), Some(81));
    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        80,
        "the first manual step must not scroll the pane"
    );
    app.handle_msg(playlist_pos(100));
    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.queue.state.selected(),
        Some(81),
        "a track change must not yank a browsing cursor"
    );
    assert_ne!(app.scroll.offset(ScrollId::Queue), 100);

    app.handle_msg(key('o'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(100));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 100);

    app.handle_msg(playlist_pos(110));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(110));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 110);
}

#[tokio::test]
async fn first_step_after_o_does_not_scroll() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..300).map(track).collect();
    app.current = Some(80);
    app.queue.state.select(Some(80));
    app.stopped = false;
    let _ = render(&mut app, 120, 40);
    let visible = app.scroll.visible(ScrollId::Queue);
    let margin = app.ui.scrolloff.min((visible.saturating_sub(1)) / 2);
    assert!(visible > margin + 1 && visible < 300, "unexpected queue height {visible}");

    app.handle_msg(key('o'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(80));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 80);

    let first_scroll = 80 + visible - margin;
    for row in 81..first_scroll {
        app.handle_msg(key('j'));
        let _ = render(&mut app, 120, 40);
        assert_eq!(app.queue.state.selected(), Some(row));
        assert_eq!(
            app.scroll.offset(ScrollId::Queue),
            80,
            "stepping to row {row} must not scroll the pane"
        );
    }

    app.handle_msg(key('j'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(first_scroll));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 81);
}

#[tokio::test]
async fn move_after_o_does_not_repin_row() {
    for follow in [true, false] {
        let mut app = new_app().await;
        app.tab = Tab::Queue;
        app.queue.items = (0..300).map(track).collect();
        app.current = Some(80);
        app.queue.state.select(Some(80));
        app.stopped = false;
        app.ui.auto_follow = follow;
        let _ = render(&mut app, 120, 40);
        let visible = app.scroll.visible(ScrollId::Queue);
        let before = app.scroll.offset(ScrollId::Queue);

        app.handle_msg(key('o'));
        app.handle_msg(key('j'));
        let _ = render(&mut app, 120, 40);
        assert_eq!(app.queue.state.selected(), Some(81), "auto_follow {follow}");
        assert_eq!(
            app.scroll.offset(ScrollId::Queue),
            compute_offset(81, before, visible, 300, app.ui.scrolloff),
            "auto_follow {follow}: a move before the pin is drawn must not pin row 81 to the top"
        );
    }
}

#[tokio::test]
async fn queue_end_wrap_jumps_to_top() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..300).map(track).collect();
    app.current = Some(299);
    app.queue.state.select(Some(299));
    app.stopped = false;
    app.handle_msg(key('o'));
    let _ = render(&mut app, 120, 40);
    let visible = app.scroll.visible(ScrollId::Queue);
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        300 - visible,
        "the pin clamps flush to the bottom"
    );

    app.handle_msg(key('j'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(0));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 0);
}

#[tokio::test]
async fn queue_follow_does_not_fight_the_filter() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..120).map(track).collect();
    app.current = Some(0);
    app.queue.state.select(Some(0));
    app.stopped = false;

    filter_queue(&mut app, "Starfall! 9");
    assert!(app.queue.filter.cursor_of(0).is_none(), "test filter must hide the playing track");

    app.handle_msg(playlist_pos(90));
    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.queue.state.selected(),
        Some(0),
        "auto-follow must leave a filtered queue alone"
    );

    filter_queue(&mut app, "Starfall! 90");
    app.handle_msg(key('o'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(0));
    assert_eq!(app.scroll.offset(ScrollId::Queue), 0);
}

#[tokio::test]
async fn queue_gg_and_shift_g_reach_the_ends() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..10).map(track).collect();
    app.queue.state.select(Some(4));

    keys(&mut app, "G");
    assert_eq!(app.queue.state.selected(), Some(9));
    keys(&mut app, "gg");
    assert_eq!(app.queue.state.selected(), Some(0));
    assert_eq!(app.tab, Tab::Queue, "g no longer opens the Browser");
}

#[tokio::test]
async fn auto_follow_can_be_disabled() {
    let mut app = new_app().await;
    app.tab = Tab::Queue;
    app.queue.items = (0..300).map(track).collect();
    app.current = Some(0);
    app.queue.state.select(Some(0));
    app.stopped = false;

    for _ in 0..3 {
        app.handle_msg(key('j'));
        assert!(app.status.contains("queue follow: paused"), "{:?}", app.status);
    }

    app.handle_msg(key('o'));
    assert_eq!(app.status, "queue follow: on");

    app.current = Some(80);
    app.ui.auto_follow = false;
    app.handle_msg(key('o'));
    assert_eq!(app.status, "queue follow: off");
    let _ = render(&mut app, 120, 40);
    let jump_offset = app.scroll.offset(ScrollId::Queue);
    assert_eq!(jump_offset, 80, "the one-shot jump still pins to the top");

    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        jump_offset,
        "a repaint must not move the one-shot jump"
    );
    app.handle_msg(key('j'));
    let _ = render(&mut app, 120, 40);
    assert_eq!(app.queue.state.selected(), Some(81));
    assert_eq!(
        app.scroll.offset(ScrollId::Queue),
        jump_offset,
        "browsing from the one-shot jump must not scroll the pane"
    );

    let selected = app.queue.state.selected();
    app.handle_msg(playlist_pos(120));
    let _ = render(&mut app, 120, 40);
    assert_eq!(
        app.queue.state.selected(),
        selected,
        "disabled auto-follow must not move the cursor"
    );
}

fn followed_queue(app: &mut App, current: Option<usize>) {
    app.tab = Tab::Queue;
    app.queue.items = (0..120).map(track).collect();
    app.current = current;
    app.queue.state.select(Some(0));
    app.stopped = current.is_none();
}

#[tokio::test]
async fn browsing_with_nothing_playing_does_not_pause_follow() {
    let mut app = new_app().await;
    followed_queue(&mut app, None);
    keys(&mut app, "jj");
    assert_eq!(app.status, "");
    app.handle_msg(playlist_pos(40));
    assert_eq!(app.queue.state.selected(), Some(40));
}

#[tokio::test]
async fn only_a_reorder_that_happens_pauses_follow() {
    for (shuffled, message, cursor) in [(true, "turn shuffle off", 40), (false, "paused", 1)] {
        let mut app = new_app().await;
        followed_queue(&mut app, Some(0));
        app.random = shuffled;
        keys(&mut app, "J");
        assert!(app.status.contains(message), "{}", app.status);
        app.handle_msg(playlist_pos(40));
        assert_eq!(app.queue.state.selected(), Some(cursor));
    }
}

#[tokio::test]
async fn closing_the_filter_line_says_that_follow_is_paused() {
    for (close, how) in
        [(KeyCode::Esc, "(o to resume)"), (KeyCode::Enter, "(clear the filter, then o)")]
    {
        let mut app = new_app().await;
        followed_queue(&mut app, Some(0));
        keys(&mut app, "/7");
        app.handle_msg(key_code(close));
        let screen = render(&mut app, 120, 40);
        assert!(screen.contains(&format!("queue follow: paused {how}")), "{close:?}: {screen}");
    }
}

#[tokio::test]
async fn o_in_a_filtered_queue_says_that_follow_stays_paused() {
    let mut app = new_app().await;
    followed_queue(&mut app, Some(7));
    filter_queue(&mut app, "7");
    keys(&mut app, "jo");
    assert_eq!(app.status, "queue follow: paused (clear the filter, then o)");
    assert_eq!(app.queue.state.selected(), Some(0), "the playing track's row");
    app.handle_msg(playlist_pos(17));
    assert_eq!(app.queue.state.selected(), Some(0));
}

#[tokio::test]
async fn the_g_keys_keep_the_paused_message_or_their_own() {
    for (pressed, shown) in [("jgg", "queue follow: paused"), ("jgs", "jump: S")] {
        let mut app = new_app().await;
        followed_queue(&mut app, Some(0));
        keys(&mut app, pressed);
        assert!(app.status.contains(shown), "{pressed}: {}", app.status);
    }
}

#[tokio::test]
async fn follow_is_decided_when_the_filter_line_closes() {
    for (before, after) in [(Some(0), None), (None, Some(40))] {
        let mut app = new_app().await;
        followed_queue(&mut app, before);
        keys(&mut app, "/");
        match after {
            Some(i) => app.handle_msg(playlist_pos(i)),
            None => app.current = None,
        }
        assert_eq!(app.queue.state.selected(), Some(0), "nothing moves the cursor while typing");
        keys(&mut app, "7");
        app.handle_msg(key_code(KeyCode::Esc));
        assert_eq!(app.status.contains("queue follow: paused"), after.is_some(), "{}", app.status);
        app.handle_msg(playlist_pos(50));
        let cursor = if after.is_some() { 7 } else { 50 };
        assert_eq!(app.queue.state.selected(), Some(cursor));
    }
}

#[tokio::test]
async fn reordering_past_an_end_keeps_the_paused_message() {
    for (from, pressed) in [(118, "JJ"), (1, "KK")] {
        let mut app = new_app().await;
        followed_queue(&mut app, Some(50));
        app.queue.state.select(Some(from));
        keys(&mut app, pressed);
        assert!(app.status.contains("queue follow: paused"), "{pressed}: {}", app.status);
    }
}

#[tokio::test]
async fn the_paused_message_outlasts_a_filter_but_not_the_playback() {
    let mut app = new_app().await;
    followed_queue(&mut app, Some(0));
    keys(&mut app, "j/7");
    app.handle_msg(key_code(KeyCode::Esc));
    assert!(app.status.contains("queue follow: paused"), "{}", app.status);
    app.current = None;
    keys(&mut app, "j");
    assert_eq!(app.status, "");
}
