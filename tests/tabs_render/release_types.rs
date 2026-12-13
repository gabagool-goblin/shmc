use super::browse::{album_by, browser_with_albums};
use super::reload::saved;
use super::*;
use shmc::plex::models::Album;
use shmc::plex::ReleaseType;
use shmc::ui::app::BrowserCol;
use std::collections::HashMap;

fn types(pairs: &[(&str, ReleaseType)]) -> Msg {
    Msg::ReleaseTypesLoaded(
        pairs.iter().map(|(k, t)| (k.to_string(), *t)).collect::<HashMap<_, _>>(),
    )
}

fn discography() -> Vec<Album> {
    vec![
        album_by("c1", "The Collection", "Browsed Artist", Some(2019)),
        album_by("e1", "Some EP", "Browsed Artist", Some(2010)),
        album_by("a2", "Second Record", "Browsed Artist", Some(2015)),
        album_by("a1", "First Record", "Browsed Artist", Some(2011)),
    ]
}

fn kinds() -> Msg {
    types(&[("e1", ReleaseType::SingleOrEp), ("c1", ReleaseType::Compilation)])
}

fn album_keys(app: &App) -> Vec<&str> {
    app.browser.albums.items.iter().map(|a| a.rating_key.as_str()).collect()
}

fn selected_key(app: &App) -> &str {
    let i = app.browser.albums.state.selected().unwrap();
    &app.browser.albums.items[app.browser.albums.filter.real(i, app.browser.albums.items.len())]
        .rating_key
}

fn line_of(screen: &str, needle: &str) -> usize {
    screen
        .lines()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?}\n{screen}"))
}

async fn grouped() -> TestApp {
    let mut app = browser_with_albums(discography()).await;
    app.handle_msg(kinds());
    app.browser.albums.state.select(Some(0));
    app
}

#[tokio::test]
async fn headings_show_in_order_at_every_size() {
    let mut app = grouped().await;
    assert_eq!(album_keys(&app), ["a1", "a2", "e1", "c1"]);
    for (w, h) in [(60u16, 40u16), (120, 30), (120, 60)] {
        let s = render(&mut app, w, h);
        let order = [
            "Albums",
            "First Record",
            "Second Reco",
            "Singles & EPs",
            "Some EP",
            "Compilations",
            "The Collect",
        ];
        let lines: Vec<usize> = order.iter().map(|n| line_of(&s, n)).collect();
        assert!(lines.windows(2).all(|p| p[0] < p[1]), "{w}x{h}: {lines:?}\n{s}");
        let before_heading = s.lines().nth(line_of(&s, "Singles & EPs") - 1).unwrap();
        assert!(!before_heading.contains("Second Reco"), "blank row between groups");
    }
}

#[tokio::test]
async fn a_filter_keeps_headings_only_for_groups_with_matches() {
    let mut app = grouped().await;
    keys(&mut app, "/ec");
    app.handle_msg(enter());
    assert_eq!(app.browser.albums.filter.len(4), 3);
    let s = render(&mut app, 120, 30);
    assert!(s.contains("Albums") && s.contains("Compilations"), "{s}");
    assert!(!s.contains("Singles & EPs"), "{s}");
}

#[tokio::test]
async fn j_crosses_into_the_next_group() {
    let mut app = grouped().await;
    app.browser.albums.state.select(Some(1));
    assert_eq!(selected_key(&app), "a2");
    keys(&mut app, "j");
    assert_eq!(selected_key(&app), "e1");
    keys(&mut app, "j");
    assert_eq!(selected_key(&app), "c1");
}

#[tokio::test]
async fn a_late_map_keeps_the_cursor_on_its_album() {
    let mut app = browser_with_albums(Vec::new()).await;
    app.handle_msg(Msg::AlbumsLoaded { artist_key: "a0".into(), albums: discography() });
    assert_eq!(album_keys(&app), ["e1", "a1", "a2", "c1"]);
    app.browser.albums.state.select(Some(0));
    assert_eq!(selected_key(&app), "e1");

    app.handle_msg(kinds());

    assert_eq!(album_keys(&app), ["a1", "a2", "e1", "c1"]);
    assert_eq!(selected_key(&app), "e1");
}

#[tokio::test]
async fn turning_the_setting_off_keeps_the_flat_list() {
    let mut app = grouped().await;
    app.handle_msg(saved("[ui]\nrelease_types = false\n", &[]));
    assert_eq!(album_keys(&app), ["e1", "a1", "a2", "c1"]);
    let s = render(&mut app, 120, 30);
    assert!(!s.contains("Singles & EPs") && !s.contains("Compilations"), "{s}");
    assert!(s.contains("Some EP (2010)"), "{s}");
}

#[tokio::test]
async fn turning_the_setting_on_asks_for_the_types_and_groups() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.tab = Tab::Browser;
    app.handle_msg(saved("[ui]\nrelease_types = false\n", &[]));
    app.browser.albums_for = Some("a0".into());
    app.handle_msg(Msg::AlbumsLoaded { artist_key: "a0".into(), albums: discography() });
    sent(&mut plex);

    app.handle_msg(saved("[ui]\nrelease_types = true\n", &[]));

    assert!(sent(&mut plex).iter().any(|c| matches!(c, PlexCmd::LoadReleaseTypes)));
    app.handle_msg(kinds());
    assert_eq!(album_keys(&app), ["a1", "a2", "e1", "c1"]);
}

#[tokio::test]
async fn moving_up_onto_a_group_shows_its_heading() {
    let mut albums: Vec<Album> = (0..12)
        .map(|i| {
            album_by(&format!("a{i}"), &format!("Record {i:02}"), "Browsed Artist", Some(2000 + i))
        })
        .collect();
    albums.extend((0..8).map(|i| {
        album_by(&format!("e{i}"), &format!("Extra {i}"), "Browsed Artist", Some(2020 + i))
    }));
    let mut app = browser_with_albums(albums).await;
    app.ui.scrolloff = 0;
    let eps: Vec<(String, ReleaseType)> =
        (0..8).map(|i| (format!("e{i}"), ReleaseType::SingleOrEp)).collect();
    app.handle_msg(types(&eps.iter().map(|(k, t)| (k.as_str(), *t)).collect::<Vec<_>>()));
    app.browser.focus = BrowserCol::Albums;
    keys(&mut app, "G");
    render(&mut app, 100, 16);
    while selected_key(&app) != "e0" {
        keys(&mut app, "k");
        render(&mut app, 100, 16);
    }
    let s = render(&mut app, 100, 16);
    assert!(s.contains("Singles & EPs"), "{s}");
    assert!(s.contains("Extra 0 (2020)"), "{s}");
}
