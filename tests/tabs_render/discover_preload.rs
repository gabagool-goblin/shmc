//! Discover asked for in the background, before its tab is opened.

use super::discover::{loaded, Plex};
use super::refresh::artist;
use super::restore::saved;
use super::*;
use shmc::ui::app::{DiscoverCmd, DiscoverMsg};
use std::sync::Arc;

fn discover_requests(plex: &mut Plex) -> Vec<DiscoverCmd> {
    sent(plex)
        .into_iter()
        .filter_map(|cmd| match cmd {
            PlexCmd::Discover(cmd) => Some(cmd),
            _ => None,
        })
        .collect()
}

fn one_load(plex: &mut Plex) -> bool {
    matches!(discover_requests(plex)[..], [DiscoverCmd::Load])
}

/// Discover asked for in the background, with no reply yet.
async fn asked() -> (TestApp, Plex) {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.preload_discover();
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0")]));
    assert!(one_load(&mut plex));
    (app, plex)
}

#[tokio::test]
async fn discover_waits_for_the_library_the_queue_and_the_cover() {
    let (mut app, mut plex) = new_app_with_plex().await;
    app.art_enabled = true;
    app.restore_queue(saved(&[1, 2], Some(1), 42.0));
    app.preload_discover();
    let (seq, saved) = last_sent(&mut plex, |cmd| match cmd {
        PlexCmd::RestoreQueue { seq, saved } => Some((seq, saved)),
        _ => None,
    })
    .unwrap();
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0")]));
    assert!(discover_requests(&mut plex).is_empty(), "sent before the queue");
    let tracks = vec![track(1), track(2)];
    app.handle_msg(reply(seq, QueueOutcome::Restored { tracks, saved }));
    assert!(discover_requests(&mut plex).is_empty(), "sent before the cover");
    let thumb_path = app.art.requested.clone().expect("no cover asked for");
    let img = Arc::new(image::DynamicImage::new_rgb8(8, 8));
    app.handle_msg(Msg::ArtReady { thumb_path, img, file: None });
    assert!(one_load(&mut plex));
}

#[tokio::test]
async fn a_preloaded_discover_opens_at_once() {
    let (mut app, mut plex) = asked().await;
    app.allow_writes = true;
    app.handle_msg(loaded());
    app.handle_msg(Msg::ArtistsLoaded(vec![artist("a0")]));
    assert!(discover_requests(&mut plex).is_empty(), "more than the one request");
    app.handle_msg(key('2'));
    assert!(!app.discover.rows.is_empty());
    assert!(!discover_requests(&mut plex).iter().any(|c| matches!(c, DiscoverCmd::Load)));
}

#[tokio::test]
async fn a_failed_preload_is_silent_until_the_tab_is_open() {
    for opened in [false, true] {
        let (mut app, mut plex) = asked().await;
        if opened {
            app.handle_msg(key('2'));
            assert!(discover_requests(&mut plex).is_empty(), "asked twice");
        }
        app.handle_msg(Msg::Discover(DiscoverMsg::LoadFailed));
        assert_eq!(app.status_error, opened, "{}", app.status);
        if !opened {
            app.handle_msg(key('2'));
            assert!(one_load(&mut plex), "opening the tab asks again");
        }
    }
}

#[tokio::test]
async fn an_old_preload_is_loaded_again_on_the_first_visit() {
    let (mut app, mut plex) = asked().await;
    app.handle_msg(loaded());
    app.discover.age_preload(2 * 60 * 60);
    app.handle_msg(key('2'));
    assert!(one_load(&mut plex));
    assert!(app.discover.rows.is_empty(), "the old lists show");
    app.handle_msg(loaded());
    app.handle_msg(key('1'));
    app.handle_msg(key('2'));
    assert!(discover_requests(&mut plex).iter().all(|c| !matches!(c, DiscoverCmd::Load)));
}
