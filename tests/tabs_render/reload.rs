//! A saved config applied to the running player.

use super::playlist_edit::{open_playlist, queue_with_cursor, with_playlists, writable_app};
use super::*;
use ratatui::style::Color;
use shmc::ui::app::reload::Reload;
use shmc::ui::theme;

pub(super) struct AppearanceGuard(theme::Theme, theme::Look);

impl AppearanceGuard {
    pub(super) fn new() -> Self {
        AppearanceGuard(theme::theme(), theme::look())
    }
}

impl Drop for AppearanceGuard {
    fn drop(&mut self) {
        theme::set_theme(self.0);
        theme::set_look(self.1);
    }
}

pub(super) fn saved(text: &str, later: &[&'static str]) -> Msg {
    let cfg = toml::from_str(text).unwrap();
    Msg::ConfigRead(Box::new(Ok(Reload { cfg, later: later.to_vec() })))
}

#[tokio::test]
async fn a_save_changes_columns_colours_and_keys_at_once() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    app.queue.items = (0..3).map(track).collect();
    app.queue.state.select(Some(0));
    assert!(!render(&mut app, 120, 30).contains("Year"));

    app.handle_msg(saved(
        "[ui]\nqueue_columns = [\"title\", \"year\", \"len\"]\n\
         [theme]\naccent = \"#123456\"\n\
         [keys.queue]\nremove = [\"X\"]\n",
        &[],
    ));
    assert_eq!(app.status, "settings applied");
    let screen = render(&mut app, 120, 30);
    assert!(screen.contains("Year"), "{screen}");
    assert_eq!(theme::accent_color(), Color::Rgb(0x12, 0x34, 0x56));
    app.handle_msg(key('v'));
    assert!(app.status.contains("X remove"), "{:?}", app.status);
}

#[tokio::test]
async fn settings_for_the_next_start_are_named_by_key() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    app.handle_msg(saved(
        "[plex]\nserver = \"http://elsewhere:32400\"\ntoken = \"FAKE-RELOAD-TOKEN\"\n",
        &["plex.server", "plex.token"],
    ));
    assert_eq!(app.status, "settings applied; plex.server and plex.token on the next start");
}

#[tokio::test]
async fn a_bad_colour_still_names_the_next_start_settings() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    app.handle_msg(saved(
        "[plex]\nserver = \"http://elsewhere:32400\"\n[theme]\naccent = \"#zz\"\n",
        &["plex.server"],
    ));
    assert!(app.status.contains("theme.accent"), "{}", app.status);
    assert!(app.status.ends_with("; plex.server on the next start"), "{}", app.status);
}

#[tokio::test]
async fn a_file_that_does_not_parse_changes_nothing() {
    let mut app = new_app().await;
    let before = app.ui.scrolloff;
    let error = "config.toml does not parse (line 2): invalid type: string, expected usize";
    app.handle_msg(Msg::ConfigRead(Box::new(Err(error.into()))));
    assert!(app.status.ends_with("; settings unchanged"), "{}", app.status);
    assert_eq!(app.ui.scrolloff, before);
}

#[tokio::test]
async fn the_art_size_cap_stays_as_started() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    let started = app.art_max_px;
    app.handle_msg(saved("[album_art]\nmax_size_px = [1234, 1234]\n", &["album_art.max_size_px"]));
    assert_eq!(app.art_max_px, started);
}

#[tokio::test]
async fn only_an_art_setting_redraws_the_cover() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    app.handle_msg(saved("", &[]));
    let shown = Some(ratatui::layout::Rect::new(1, 1, 30, 15));
    app.art.shown_rect = shown;
    app.handle_msg(saved("[ui]\nscrolloff = 2\n", &[]));
    assert_eq!(app.art.shown_rect, shown, "an unrelated save resent the cover");
    app.handle_msg(saved("[ui]\nart_pct = 55\n", &[]));
    assert_eq!(app.art.shown_rect, None);
}

#[tokio::test]
async fn a_new_album_sort_reorders_the_open_artist() {
    let mut app = new_app().await;
    let _appearance = AppearanceGuard::new();
    app.browser.albums.items = [("al1", "Tides", 2001), ("al2", "Embers", 2010)]
        .map(|(key, title, year)| shmc::plex::models::Album {
            rating_key: key.into(),
            title: title.into(),
            artist: "Northwind Sounds".into(),
            artist_key: None,
            year: Some(year),
            thumb: None,
            plays: None,
        })
        .into();
    app.handle_msg(saved("[ui]\nalbum_sort = \"title\"\n", &[]));
    assert_eq!(app.browser.albums.items[0].title, "Embers");
}

#[tokio::test]
async fn a_larger_preview_size_loads_the_open_playlist_again() {
    let (mut app, mut plex) = writable_app().await;
    let _appearance = AppearanceGuard::new();
    open_playlist(&mut app, false, 5);
    let cached = app.playlists.tracks.items.clone();
    app.playlists.preview_cache.insert("p2".into(), cached);
    sent(&mut plex);
    app.handle_msg(saved("[plex]\nallow_writes = true\n[ui]\npreview_tracks = 2000\n", &[]));
    let asked = last_sent(&mut plex, |c| match c {
        PlexCmd::LoadPlaylistPreview { key, size } => Some((key, size)),
        _ => None,
    });
    assert_eq!(asked, Some(("p1".to_string(), 2000)));
    assert!(app.playlists.preview_cache.is_empty());
}

#[tokio::test]
async fn turning_writes_off_drops_an_open_question() {
    for open in ["add", "add Brand New"] {
        let (mut app, mut plex) = writable_app().await;
        let _appearance = AppearanceGuard::new();
        with_playlists(&mut app);
        queue_with_cursor(&mut app, 3, 0);
        run_cmd(&mut app, open);
        app.handle_msg(saved("[plex]\nallow_writes = false\n", &[]));
        app.handle_msg(key('y'));
        app.handle_msg(enter());
        let wrote = sent(&mut plex)
            .into_iter()
            .any(|c| matches!(c, PlexCmd::SavePlaylist { .. } | PlexCmd::EditPlaylist(_)));
        assert!(!wrote, ":{open}");
    }
}

#[tokio::test]
async fn turning_previews_off_closes_the_shown_playlist() {
    let (mut app, mut plex) = writable_app().await;
    let _appearance = AppearanceGuard::new();
    open_playlist(&mut app, false, 5);
    app.handle_msg(saved("[plex]\nallow_writes = true\n[ui]\npreview_tracks = 0\n", &[]));
    assert!(app.playlists.tracks.items.is_empty());
    assert_eq!(app.playlists.focus, PlaylistsCol::List);
    app.request_playlists();
    let list = app.playlists.list.items.clone();
    let epoch = app.playlists.list_epoch;
    app.handle_msg(Msg::PlaylistsLoaded { epoch, result: Ok(list) });
    let asked =
        sent(&mut plex).into_iter().any(|c| matches!(c, PlexCmd::LoadPlaylistPreview { .. }));
    assert!(!asked, "a preview with previews off");
}

#[tokio::test]
async fn a_save_that_closes_the_playlist_waits_for_the_filter_being_typed() {
    let (mut app, _plex) = writable_app().await;
    let _appearance = AppearanceGuard::new();
    open_playlist(&mut app, false, 5);
    keys(&mut app, "/a");
    app.handle_msg(saved("[plex]\nallow_writes = true\n[ui]\npreview_tracks = 0\n", &[]));
    keys(&mut app, "ia");
    assert!(app.queue.items.is_empty());
    assert_eq!(app.playlists.tracks.filter.text, "aia");
    app.handle_msg(key_code(KeyCode::Esc));
    assert_eq!(app.playlists.focus, PlaylistsCol::List);
}
