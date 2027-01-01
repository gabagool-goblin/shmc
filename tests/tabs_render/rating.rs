//! Star ratings: what `r` and `R` send and what the header shows.

use super::*;
use shmc::config::RatingStyle;
use shmc::plex::models::{Artist, HitKind, SearchHit};
use shmc::ui::app::BrowserCol;

async fn playing(style: RatingStyle) -> (TestApp, tokio::sync::mpsc::UnboundedReceiver<PlexCmd>) {
    let (mut app, plex) = new_app_with_plex().await;
    app.queue.items = (0..3).map(track).collect();
    app.current = Some(1);
    app.queue.state.select(Some(1));
    app.stopped = false;
    app.allow_writes = true;
    app.ui.rating_style = style;
    (app, plex)
}

fn rates(plex: &mut tokio::sync::mpsc::UnboundedReceiver<PlexCmd>) -> Vec<(String, Option<u8>)> {
    sent(plex)
        .into_iter()
        .filter_map(|c| match c {
            PlexCmd::Rate { key, rating, .. } => Some((key, rating)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn five_style_digit_rates_and_zero_clears() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    app.handle_msg(key('r'));
    assert!(rates(&mut plex).is_empty(), "asking sends nothing");
    app.handle_msg(key('4'));
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(8))]);
    app.handle_msg(Msg::Rated { rating_key: "t1".into(), rating: Some(8), title: "x".into() });
    app.handle_msg(key('r'));
    app.handle_msg(key('0'));
    assert_eq!(rates(&mut plex), [("t1".to_string(), None)]);
}

#[tokio::test]
async fn open_question_rates_the_track_it_named() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    app.handle_msg(key('r'));
    app.handle_msg(playlist_pos(2));
    assert_eq!(app.current, Some(2));
    app.handle_msg(key('3'));
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(6))]);
}

#[tokio::test]
async fn other_key_cancels_the_question_and_is_swallowed() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    app.handle_msg(key('r'));
    app.handle_msg(key('x'));
    assert!(!app.loop_playlist, "x (repeat) must not run");
    app.handle_msg(key('4'));
    assert!(rates(&mut plex).is_empty());
}

#[tokio::test]
async fn one_style_toggles_without_asking() {
    let (mut app, mut plex) = playing(RatingStyle::One).await;
    app.handle_msg(key('r'));
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(10))]);
    assert!(app.status.is_empty(), "no question: {}", app.status);
    app.handle_msg(Msg::Rated { rating_key: "t1".into(), rating: Some(10), title: "x".into() });
    app.handle_msg(key('r'));
    assert_eq!(rates(&mut plex), [("t1".to_string(), None)]);
}

#[tokio::test]
async fn r_rates_the_highlighted_track_and_shift_r_the_playing_one() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    app.queue.items[2].user_rating = Some(6);
    app.queue.state.select(Some(2));
    app.handle_msg(key('r'));
    assert!(app.status.contains("rate Starfall! 2 (***..)"), "{}", app.status);
    app.handle_msg(key('4'));
    app.handle_msg(key('R'));
    assert!(app.status.contains("rate Starfall! 1 (not rated)"), "{}", app.status);
    app.handle_msg(key('2'));
    assert_eq!(rates(&mut plex), [("t2".to_string(), Some(8)), ("t1".to_string(), Some(4))]);
}

#[tokio::test]
async fn r_rates_a_browser_track_but_not_an_artist() {
    let (mut app, mut plex) = playing(RatingStyle::One).await;
    app.tab = Tab::Browser;
    app.browser.artists.items =
        vec![Artist { rating_key: "a0".into(), title: "Alpha".into(), thumb: None, plays: None }];
    app.browser.artists.state.select(Some(0));
    app.browser.focus = BrowserCol::Artists;
    app.handle_msg(key('r'));
    assert!(rates(&mut plex).is_empty());
    assert!(app.status.contains("r rates tracks · R rates the playing track"), "{}", app.status);

    app.browser.tracks.items = vec![Track { user_rating: Some(10), ..track(5) }];
    app.browser.tracks.state.select(Some(0));
    app.browser.focus = BrowserCol::Tracks;
    app.handle_msg(key('r'));
    assert_eq!(
        rates(&mut plex),
        [("t5".to_string(), None)],
        "one star toggles the row's own rating"
    );
}

#[tokio::test]
async fn confirmation_names_a_track_outside_the_queue() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.handle_msg(Msg::Rated {
        rating_key: "t9".into(),
        rating: Some(8),
        title: "Elsewhere".into(),
    });
    assert!(app.status.contains("rated Elsewhere: ****"), "{}", app.status);
}

#[tokio::test]
async fn refused_rating_sends_nothing() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    app.allow_writes = false;
    app.handle_msg(key('r'));
    assert!(app.status.contains("plex.allow_writes"), "{}", app.status);
    app.handle_msg(key('4'));

    app.allow_writes = true;
    app.ui.rating_style = RatingStyle::Off;
    app.handle_msg(key('r'));
    assert!(app.status.contains("ui.rating_style"), "{}", app.status);

    app.ui.rating_style = RatingStyle::Five;
    app.stopped = true;
    app.handle_msg(key('R'));
    assert!(app.status.contains("nothing playing"), "{}", app.status);
    app.handle_msg(key('4'));
    assert!(rates(&mut plex).is_empty());
}

fn title_row(app: &mut App, w: u16) -> Vec<char> {
    render(app, w, 30).lines().nth(1).unwrap().chars().collect()
}

#[tokio::test]
async fn header_follows_metadata_and_confirmed_writes() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    assert!(!title_row(&mut app, 100).iter().collect::<String>().contains('*'));
    app.handle_msg(Msg::TrackInfo {
        rating_key: "t1".into(),
        audio: AudioInfo::default(),
        user_rating: Some(7),
    });
    let row: String = title_row(&mut app, 100).iter().collect();
    assert!(row.contains("Starfall! 1 ****."), "{row}");
    app.handle_msg(Msg::Rated { rating_key: "t1".into(), rating: Some(10), title: "x".into() });
    let row: String = title_row(&mut app, 100).iter().collect();
    assert!(row.contains("Starfall! 1 *****"), "{row}");
    app.handle_msg(Msg::Rated { rating_key: "t1".into(), rating: None, title: "x".into() });
    let row: String = title_row(&mut app, 100).iter().collect();
    assert!(!row.contains('*'), "{row}");
}

#[tokio::test]
async fn one_star_style_shows_a_single_star() {
    let (mut app, _plex) = playing(RatingStyle::One).await;
    app.ratings.insert("t1".into(), Some(4));
    let row: String = title_row(&mut app, 100).iter().collect();
    assert!(row.contains("Starfall! 1 *") && !row.contains("**"), "{row}");
}

#[tokio::test]
async fn known_rating_is_not_fetched_again() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    let full = AudioInfo { sample_rate_hz: Some(44100), ..Default::default() };
    app.queue.items = (0..2).map(|_| Track { audio: full.clone(), ..track(0) }).collect();
    app.handle_msg(playlist_pos(0));
    let asked = |plex: &mut _| {
        sent(plex).iter().filter(|c| matches!(c, PlexCmd::LoadTrackInfo(k) if k == "t0")).count()
    };
    assert_eq!(asked(&mut plex), 1);
    app.handle_msg(Msg::TrackInfo { rating_key: "t0".into(), audio: full, user_rating: Some(6) });
    app.handle_msg(playlist_pos(1));
    assert_eq!(asked(&mut plex), 0);
    let row: String = title_row(&mut app, 100).iter().collect();
    assert!(row.contains("***.."), "{row}");
}

#[tokio::test]
async fn rating_never_moves_the_title() {
    // (width, whether the rating fits beside a short title)
    for (w, fits) in [(100, true), (80, true), (72, false)] {
        let (mut app, _plex) = playing(RatingStyle::Five).await;
        let bare = title_row(&mut app, w);
        app.ratings.insert("t1".into(), Some(7));
        let rated = title_row(&mut app, w);
        let at = |row: &[char], s: &str| {
            let want: Vec<char> = s.chars().collect();
            row.windows(want.len()).position(|win| win == want)
        };
        let col = at(&bare, "Starfall! 1").unwrap();
        assert_eq!(at(&rated, "Starfall! 1"), Some(col), "{w}");
        let after: String = rated[col + 11..col + 17].iter().collect();
        if fits {
            assert_eq!(after, " ****.", "{w}");
        } else {
            assert_eq!(rated, bare, "{w}");
        }

        app.queue.items[1].title = "Long title ".repeat(8);
        app.ratings.remove("t1");
        let bare = title_row(&mut app, w);
        app.ratings.insert("t1".into(), Some(7));
        assert_eq!(title_row(&mut app, w), bare, "a full-width title drops the rating at {w}");
    }
}

#[tokio::test]
async fn compact_line_shows_the_rating_after_the_title() {
    use super::theme::{with_borders, LookGuard, STYLES};
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.ui.header_compact = true;
    app.tab = Tab::Help;
    app.ratings.insert("t1".into(), Some(7));
    for style in STYLES {
        let _look = LookGuard::set(with_borders(style));
        let screen = render(&mut app, 80, 24);
        assert!(screen.contains("Starfall! 1 ****. - Northwind Sounds"), "{style:?}\n{screen}");

        app.queue.items[1].title = "x".repeat(40);
        let rated = render(&mut app, 50, 24);
        app.ratings.remove("t1");
        assert_eq!(rated, render(&mut app, 50, 24), "{style:?}");
        app.queue.items[1].title = "Starfall! 1".into();
        app.ratings.insert("t1".into(), Some(7));
    }
}

#[tokio::test]
async fn cover_metadata_shows_the_rating_in_compact_only() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    queue_app_with_art(&mut app, true);
    app.ui.art_metadata = true;
    app.ratings.insert("t2".into(), Some(7));
    let meta_title = |app: &mut App| {
        render(app, 80, 30)
            .lines()
            .find(|l| l.contains("│ Starfall! 2 ") && !l.contains("4:17"))
            .map(str::to_string)
    };
    app.ui.header_compact = true;
    let row = meta_title(&mut app).expect("cover metadata");
    assert!(row.contains("│ Starfall! 2 ****. "), "{row}");
    app.ui.header_compact = false;
    let row = meta_title(&mut app).expect("cover metadata");
    assert!(!row.contains('*'), "{row}");
}

fn row_of(screen: &str, title: &str) -> String {
    screen.lines().find(|l| l.contains(title)).unwrap_or_else(|| panic!("{title}\n{screen}")).into()
}

fn rated_lists(app: &mut App) {
    let rated = Track { user_rating: Some(7), ..track(0) };
    let list = || vec![rated.clone(), track(2)];
    app.queue.items = list();
    app.browser.tracks.items = list();
    app.browser.focus = BrowserCol::Tracks;
    app.playlists.list.items = vec![playlist(0)];
    app.playlists.tracks_for = Some("p0".into());
    app.playlists.tracks.items = list();
    app.playlists.focus = PlaylistsCol::Items;
    let hit = |t: &Track, rating| SearchHit {
        kind: HitKind::Track,
        rating_key: t.rating_key.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        subtitle: t.album.clone(),
        duration_ms: t.duration_ms,
        album_key: None,
        artist_key: None,
        user_rating: rating,
        section: None,
    };
    app.search.hits = vec![hit(&rated, Some(7)), hit(&track(2), None)];
}

fn search_detail(app: &mut App) {
    app.search.detail = Some(shmc::ui::app::SearchDetail {
        key: "al1".into(),
        label: "Album".into(),
        tracks: vec![Track { user_rating: Some(7), ..track(0) }, track(2)],
        state: Default::default(),
        matches: Some(vec![Some(96), Some(95)]),
        radio: None,
    });
}

#[tokio::test]
async fn every_track_list_shows_the_rating_after_the_title() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    rated_lists(&mut app);
    for tab in [Tab::Queue, Tab::Browser, Tab::Playlists, Tab::Search] {
        app.tab = tab;
        let screen = render(&mut app, 120, 30);
        assert!(row_of(&screen, "Starfall! 0").contains("Starfall! 0 4*"), "{tab:?}\n{screen}");
        assert!(!row_of(&screen, "Starfall! 2").contains('*'), "{tab:?}\n{screen}");
    }
    search_detail(&mut app);
    let screen = render(&mut app, 120, 30);
    assert!(row_of(&screen, "Starfall! 0").contains("Starfall! 0 4*"), "detail\n{screen}");
    assert!(!row_of(&screen, "Starfall! 2").contains('*'), "detail\n{screen}");
}

#[tokio::test]
async fn rated_message_changes_the_queue_row() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.queue.items[0].user_rating = Some(7);
    assert!(row_of(&render(&mut app, 120, 30), "Starfall! 0").contains("Starfall! 0 4*"));
    app.handle_msg(Msg::Rated { rating_key: "t0".into(), rating: Some(10), title: "x".into() });
    assert!(row_of(&render(&mut app, 120, 30), "Starfall! 0").contains("Starfall! 0 5*"));
    app.handle_msg(Msg::Rated { rating_key: "t0".into(), rating: None, title: "x".into() });
    assert!(!row_of(&render(&mut app, 120, 30), "Starfall! 0").contains('*'));
}

#[tokio::test]
async fn long_title_keeps_the_rating_and_a_narrow_column_drops_it() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.queue.items[0].title = "A very long title that cannot fit".into();
    app.queue.items[0].user_rating = Some(7);
    let row = row_of(&render(&mut app, 100, 30), "A very");
    assert!(row.contains("… 4*"), "{row}");

    app.queue.items[0].title = "Starfall! 0".into();
    app.ui.column_weights = [1, 1, 1];
    let (rated, unrated) = {
        let rated = render(&mut app, 25, 30);
        app.ratings.insert("t0".into(), None);
        (rated, render(&mut app, 25, 30))
    };
    assert!(rated.contains("Sta"), "{rated}");
    assert_eq!(rated, unrated);
}

#[tokio::test]
async fn one_style_shows_a_star_and_off_shows_none() {
    let (mut app, _plex) = playing(RatingStyle::One).await;
    app.queue.items[0].user_rating = Some(7);
    let row = row_of(&render(&mut app, 120, 30), "Starfall! 0");
    assert!(row.contains("Starfall! 0 *") && !row.contains("**"), "{row}");
    app.ui.rating_style = RatingStyle::Off;
    assert!(!row_of(&render(&mut app, 120, 30), "Starfall! 0").contains('*'));
}

#[tokio::test]
async fn rating_is_dim_except_on_the_playing_row() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.queue.items[0].user_rating = Some(7);
    app.queue.items[1].user_rating = Some(7);
    let buf = super::theme::buffer_of(&mut app, 120, 30);
    let style_at = |row: &str, text: &str| {
        let y = (0..buf.area.height)
            .find(|y| {
                let line: String = (0..120).map(|x| buf.cell((x, *y)).unwrap().symbol()).collect();
                line.contains(row)
            })
            .expect(row);
        let line: Vec<String> =
            (0..120).map(|x| buf.cell((x, y)).unwrap().symbol().to_string()).collect();
        let x = (0..line.len()).find(|x| line[*x..].concat().starts_with(text)).expect(text);
        let c = buf.cell((x as u16, y)).unwrap();
        (c.fg, c.modifier)
    };
    for row in ["Starfall! 0 4*", "Starfall! 1 4*"] {
        assert_eq!(style_at(row, "4*"), style_at(row, "4:17"), "{row}: the Len cell's style");
    }
    let (ordinary, playing) = (style_at("Starfall! 0 4*", "4*"), style_at("Starfall! 1 4*", "4*"));
    assert_ne!(ordinary, style_at("Starfall! 0 4*", "Starfall! 0"), "dim, not the title's");
    assert_ne!(ordinary, playing);
}

#[tokio::test]
async fn a_second_press_takes_the_star_back_before_plex_answers() {
    let (mut app, mut plex) = playing(RatingStyle::One).await;
    app.handle_msg(key('r'));
    app.handle_msg(key('r'));
    let mut sent = rates(&mut plex);
    let saved = |rating| Msg::Rated { rating_key: "t1".into(), rating, title: "x".into() };
    app.handle_msg(saved(Some(10)));
    sent.extend(rates(&mut plex));
    assert_eq!(sent, [("t1".to_string(), Some(10)), ("t1".to_string(), None)]);
}

#[tokio::test]
async fn ratings_of_one_track_are_sent_one_at_a_time() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    keys(&mut app, "r2");
    keys(&mut app, "r5");
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(4))]);
    app.handle_msg(Msg::Rated { rating_key: "t1".into(), rating: Some(4), title: "x".into() });
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(10))]);
}

fn info(key: &str, user_rating: Option<u8>) -> Msg {
    Msg::TrackInfo { rating_key: key.into(), audio: AudioInfo::default(), user_rating }
}

fn rated(key: &str, rating: u8) -> Msg {
    Msg::Rated { rating_key: key.into(), rating: Some(rating), title: "x".into() }
}

#[tokio::test]
async fn a_read_from_before_a_rating_does_not_undo_it() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.handle_msg(playlist_pos(2));
    keys(&mut app, "R4");
    app.handle_msg(rated("t2", 8));
    app.handle_msg(info("t2", None));
    assert_eq!(app.ratings["t2"], Some(8));
}

#[tokio::test]
async fn a_read_from_after_a_rating_brings_a_newer_one() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    app.queue.state.select(Some(2));
    keys(&mut app, "r3");
    app.handle_msg(rated("t2", 6));
    app.handle_msg(playlist_pos(2));
    app.handle_msg(info("t2", Some(10)));
    assert_eq!(app.ratings["t2"], Some(10));
}

#[tokio::test]
async fn a_failed_rating_still_sends_the_next_one() {
    let (mut app, mut plex) = playing(RatingStyle::Five).await;
    keys(&mut app, "r2");
    keys(&mut app, "r5");
    rates(&mut plex);
    app.handle_msg(Msg::RatingFailed { rating_key: "t1".into(), error: "HTTP 500".into() });
    assert!(app.status_error, "{}", app.status);
    assert_eq!(rates(&mut plex), [("t1".to_string(), Some(10))]);
}

#[tokio::test]
async fn a_message_under_the_question_shows_after_a_rating() {
    let (mut app, _plex) = playing(RatingStyle::Five).await;
    keys(&mut app, "r");
    app.handle_msg(rated("t2", 6));
    keys(&mut app, "4");
    assert!(app.status.starts_with("rated x"), "{}", app.status);
}
