use std::path::PathBuf;

use tokio::sync::mpsc::UnboundedSender;

use super::App;
use crate::playback::mpris::{MprisCmd, PlayState, Status, TrackInfo};

/// Positions closer than this to the last one sent, in seconds, are not sent.
const POSITION_STEP_SECS: f64 = 1.0;

/// What the desktop was last told, so only changes are sent.
#[derive(Default)]
pub struct Mpris {
    pub tx: Option<UnboundedSender<MprisCmd>>,
    track: Option<TrackInfo>,
    cover: Option<PathBuf>,
    status: Option<Status>,
    position: Option<f64>,
    /// The previous track's position, still in `App` until mpv reports the new one.
    stale_position: Option<f64>,
}

impl App {
    pub fn sync_now_playing(&mut self) {
        let Some(tx) = self.mpris.tx.clone() else { return };
        let track = self.current_track().filter(|_| !self.stopped).map(|t| TrackInfo {
            rating_key: t.rating_key.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            length_ms: t.duration_ms,
        });
        let cover = self.art.file.clone().filter(|_| {
            track.is_some() && self.art.img.is_some() && self.art.thumb == self.current_thumb_path()
        });
        let status = Status {
            state: match (&track, self.paused) {
                (None, _) => PlayState::Stopped,
                (Some(_), true) => PlayState::Paused,
                (Some(_), false) => PlayState::Playing,
            },
            can_next: match track {
                Some(_) => {
                    self.loop_playlist
                        || self.current.is_some_and(|i| i + 1 < self.queue.items.len())
                }
                None => !self.queue.items.is_empty(),
            },
            can_prev: track.is_some(),
            volume: self.volume,
        };

        if track != self.mpris.track {
            let followed = self.mpris.track.is_some() && track.is_some();
            self.mpris.stale_position = followed.then_some(self.position);
            self.mpris.track.clone_from(&track);
            self.mpris.cover = None;
            self.mpris.position = None;
            let _ = tx.send(MprisCmd::Track(track.clone()));
        }
        if cover != self.mpris.cover {
            self.mpris.cover.clone_from(&cover);
            let _ = tx.send(MprisCmd::Cover(cover));
        }
        if self.mpris.status != Some(status) {
            self.mpris.status = Some(status);
            let _ = tx.send(MprisCmd::Status(status));
        }
        if self.mpris.stale_position == Some(self.position) {
            return;
        }
        self.mpris.stale_position = None;
        if track.is_some()
            && self.mpris.position.is_none_or(|p| (self.position - p).abs() >= POSITION_STEP_SECS)
        {
            self.mpris.position = Some(self.position);
            let _ = tx.send(MprisCmd::Position(self.position));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use image::DynamicImage;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    use super::*;
    use crate::config::{KeyTable, MpvConfig, UiConfig};
    use crate::playback::{MediaKey, MpvCmd};
    use crate::plex::{AudioInfo, Track};
    use crate::ui::app::{Msg, PlexHandle};

    fn track(i: usize) -> Track {
        Track {
            rating_key: format!("{i}"),
            title: format!("T{i}"),
            artist: "A".into(),
            album: "B".into(),
            track_no: None,
            year: None,
            duration_ms: Some(200_000),
            parent_rating_key: Some(format!("al{i}")),
            grandparent_rating_key: None,
            thumb: None,
            part_key: Some(format!("/p/{i}")),
            container: None,
            audio: AudioInfo::default(),
            playlist_item_id: None,
            user_rating: None,
            last_viewed_at: None,
            plays: None,
        }
    }

    /// An app playing the first of two tracks, with what it sends to MPRIS and to mpv.
    async fn playing_app() -> (App, UnboundedReceiver<MprisCmd>, UnboundedReceiver<MpvCmd>) {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--ao=null".into()],
            volume: 50.0,
            ..MpvConfig::default()
        };
        let (mpv, _events) = crate::playback::mpv::spawn(&cfg).await.expect("spawn mpv");
        let (plex_tx, _plex_rx) = unbounded_channel();
        let (msg_tx, _msg_rx) = unbounded_channel();
        let mut app = App::new(
            "http://127.0.0.1:1".into(),
            "TOK".into(),
            PlexHandle { tx: plex_tx },
            mpv,
            50.0,
            None,
            true,
            [0, 0],
            msg_tx,
            UiConfig::default(),
            &KeyTable::default(),
        );
        let (mpv_tx, mpv_rx) = unbounded_channel();
        app.mpv.tx = mpv_tx;
        let (tx, rx) = unbounded_channel();
        app.mpris.tx = Some(tx);
        app.queue.items = (0..2).map(track).collect();
        app.current = Some(0);
        app.stopped = false;
        (app, rx, mpv_rx)
    }

    fn sent(rx: &mut UnboundedReceiver<MprisCmd>) -> Vec<MprisCmd> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    fn info(i: usize) -> TrackInfo {
        TrackInfo {
            rating_key: format!("{i}"),
            title: format!("T{i}"),
            artist: "A".into(),
            album: "B".into(),
            length_ms: Some(200_000),
        }
    }

    #[tokio::test]
    async fn a_playing_track_is_sent_then_its_cover() {
        let (mut app, mut rx, _mpv) = playing_app().await;
        app.sync_now_playing();
        let status =
            Status { state: PlayState::Playing, can_next: true, can_prev: true, volume: 50.0 };
        assert_eq!(
            sent(&mut rx),
            [MprisCmd::Track(Some(info(0))), MprisCmd::Status(status), MprisCmd::Position(0.0)]
        );

        let file = PathBuf::from("/cache/art/al0");
        app.handle_msg(Msg::ArtReady {
            thumb_path: "/library/metadata/al0/thumb".into(),
            img: Arc::new(DynamicImage::new_rgba8(2, 2)),
            file: Some(file.clone()),
        });
        app.sync_now_playing();
        assert_eq!(sent(&mut rx), [MprisCmd::Cover(Some(file))]);
        app.sync_now_playing();
        assert_eq!(sent(&mut rx), []);

        app.current = Some(1);
        app.sync_now_playing();
        let cmds = sent(&mut rx);
        assert!(!cmds.iter().any(|c| matches!(c, MprisCmd::Cover(Some(_)))), "{cmds:?}");
    }

    #[tokio::test]
    async fn the_next_track_on_the_album_sends_the_cover_again() {
        let (mut app, mut rx, _mpv) = playing_app().await;
        app.queue.items[1].parent_rating_key = Some("al0".into());
        let file = PathBuf::from("/cache/art/al0");
        app.handle_msg(Msg::ArtReady {
            thumb_path: "/library/metadata/al0/thumb".into(),
            img: Arc::new(DynamicImage::new_rgba8(2, 2)),
            file: Some(file.clone()),
        });
        app.sync_now_playing();
        sent(&mut rx);

        app.current = Some(1);
        app.sync_now_playing();
        assert!(sent(&mut rx).contains(&MprisCmd::Cover(Some(file))));
    }

    #[tokio::test]
    async fn a_stop_clears_the_track() {
        let (mut app, mut rx, _mpv) = playing_app().await;
        app.sync_now_playing();
        sent(&mut rx);
        app.stopped = true;
        app.sync_now_playing();
        let status =
            Status { state: PlayState::Stopped, can_next: true, can_prev: false, volume: 50.0 };
        assert_eq!(sent(&mut rx), [MprisCmd::Track(None), MprisCmd::Status(status)]);
    }

    #[tokio::test]
    async fn the_last_tracks_position_is_not_sent_for_the_next() {
        let (mut app, mut rx, _mpv) = playing_app().await;
        app.position = 180.0;
        app.sync_now_playing();
        sent(&mut rx);
        app.current = Some(1);
        app.sync_now_playing();
        assert!(!sent(&mut rx).iter().any(|c| matches!(c, MprisCmd::Position(_))));

        app.position = 0.4;
        app.sync_now_playing();
        assert_eq!(sent(&mut rx), [MprisCmd::Position(0.4)]);
    }

    #[tokio::test]
    async fn a_restored_position_is_sent_while_paused() {
        let (mut app, mut rx, _mpv) = playing_app().await;
        app.paused = true;
        app.position = 95.0;
        app.sync_now_playing();
        assert!(sent(&mut rx).contains(&MprisCmd::Position(95.0)));
    }

    #[tokio::test]
    async fn desktop_seeks_reach_mpv_unless_stopped() {
        let (mut app, _rx, mut mpv) = playing_app().await;
        app.handle_msg(Msg::MediaKey(MediaKey::SeekBy(-5_000)));
        app.handle_msg(Msg::MediaKey(MediaKey::SeekTo(30_000)));
        app.stopped = true;
        app.handle_msg(Msg::MediaKey(MediaKey::SeekTo(10_000)));
        let seeks: Vec<_> = std::iter::from_fn(|| mpv.try_recv().ok())
            .filter_map(|c| match c {
                MpvCmd::SeekRel(s) => Some(("rel", s)),
                MpvCmd::SeekAbs(s) => Some(("abs", s)),
                _ => None,
            })
            .collect();
        assert_eq!(seeks, [("rel", -5.0), ("abs", 30.0)]);
    }
}
