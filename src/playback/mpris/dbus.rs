use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use mpris_server::zbus::{self, fdo};
use mpris_server::{
    LoopStatus, Metadata, PlaybackRate, PlaybackStatus, PlayerInterface, Property, RootInterface,
    Server, Signal, Time, TrackId, Volume,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::{MprisCmd, PlayState, Status, TrackInfo};
use crate::playback::MediaKey;

/// A reported position this far, in seconds, from where playback should be is a seek.
const SEEK_JUMP_SECS: f64 = 1.5;

type OnKey = Arc<dyn Fn(MediaKey) + Send + Sync>;

pub(super) fn spawn(
    on_key: impl Fn(MediaKey) + Send + Sync + 'static,
) -> UnboundedSender<MprisCmd> {
    let (tx, rx) = unbounded_channel();
    tokio::spawn(run(rx, Arc::new(on_key)));
    tx
}

async fn run(mut rx: UnboundedReceiver<MprisCmd>, on_key: OnKey) {
    let server = match serve(on_key).await {
        Ok(server) => server,
        Err(e) => {
            tracing::info!("no MPRIS: {e}");
            return;
        }
    };
    tracing::info!(name = %server.bus_name(), "MPRIS published");
    while let Some(cmd) = rx.recv().await {
        let (changed, seeked) = server.imp().apply(cmd);
        if !changed.is_empty() {
            let _ = server.properties_changed(changed).await;
        }
        if let Some(position) = seeked {
            let _ = server.emit(Signal::Seeked { position }).await;
        }
    }
}

/// zbus requests the name with REPLACE_EXISTING, so a running player is checked for first.
async fn serve(on_key: OnKey) -> zbus::Result<Server<Player>> {
    let conn = zbus::Connection::session().await?;
    let dbus = fdo::DBusProxy::new(&conn).await?;
    let taken = dbus.name_has_owner("org.mpris.MediaPlayer2.shmc".try_into()?).await?;
    let suffix =
        if taken { format!("shmc.instance{}", std::process::id()) } else { "shmc".to_string() };
    Server::new(&suffix, Player::new(on_key)).await
}

struct State {
    track: Option<TrackInfo>,
    cover: Option<PathBuf>,
    status: Status,
    position: f64,
    position_at: Instant,
    /// mpv reported a position for this track; until then the stream may still be buffering.
    anchored: bool,
}

impl State {
    fn position_now(&self) -> f64 {
        let mut pos = self.position;
        if self.anchored && self.status.state == PlayState::Playing {
            pos += self.position_at.elapsed().as_secs_f64();
        }
        match self.track.as_ref().and_then(|t| t.length_ms) {
            Some(ms) => pos.min(ms as f64 / 1000.0),
            None => pos,
        }
    }

    fn set_position(&mut self, secs: f64) {
        self.position = secs;
        self.position_at = Instant::now();
    }

    fn metadata(&self) -> Metadata {
        let mut m = Metadata::new();
        let Some(t) = &self.track else { return m };
        m.set_trackid(Some(track_id(&t.rating_key)));
        m.set_title(Some(t.title.clone()));
        if !t.artist.is_empty() {
            m.set_artist(Some([t.artist.clone()]));
        }
        if !t.album.is_empty() {
            m.set_album(Some(t.album.clone()));
        }
        m.set_length(t.length_ms.map(|ms| Time::from_millis(ms as i64)));
        let art = self.cover.as_deref().and_then(|p| url::Url::from_file_path(p).ok());
        m.set_art_url(art.map(String::from));
        m
    }
}

fn track_id(rating_key: &str) -> TrackId {
    TrackId::try_from(format!("/org/shmc/track/{rating_key}")).unwrap_or(TrackId::NO_TRACK)
}

fn to_time(secs: f64) -> Time {
    Time::from_micros((secs * 1_000_000.0) as i64)
}

struct Player {
    state: Mutex<State>,
    on_key: OnKey,
}

impl Player {
    fn new(on_key: OnKey) -> Self {
        let status =
            Status { state: PlayState::Stopped, can_next: false, can_prev: false, volume: 100.0 };
        let state = State {
            track: None,
            cover: None,
            status,
            position: 0.0,
            position_at: Instant::now(),
            anchored: false,
        };
        Self { state: Mutex::new(state), on_key }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn key(&self, key: MediaKey) -> fdo::Result<()> {
        (self.on_key)(key);
        Ok(())
    }

    /// The properties that changed, and the position to send in a `Seeked`.
    fn apply(&self, cmd: MprisCmd) -> (Vec<Property>, Option<Time>) {
        let mut s = self.state();
        match cmd {
            MprisCmd::Track(track) => {
                s.track = track;
                s.cover = None;
                s.anchored = false;
                s.set_position(0.0);
                let loaded = s.track.is_some();
                let props = vec![
                    Property::Metadata(s.metadata()),
                    Property::CanPlay(loaded),
                    Property::CanPause(loaded),
                    Property::CanSeek(loaded),
                ];
                (props, None)
            }
            MprisCmd::Cover(cover) => {
                s.cover = cover;
                (vec![Property::Metadata(s.metadata())], None)
            }
            MprisCmd::Status(status) => {
                let pos = s.position_now();
                s.set_position(pos);
                let old = std::mem::replace(&mut s.status, status);
                let mut props = Vec::new();
                if old.state != status.state {
                    props.push(Property::PlaybackStatus(playback_status(status.state)));
                }
                if old.can_next != status.can_next {
                    props.push(Property::CanGoNext(status.can_next));
                }
                if old.can_prev != status.can_prev {
                    props.push(Property::CanGoPrevious(status.can_prev));
                }
                if old.volume != status.volume {
                    props.push(Property::Volume(status.volume / 100.0));
                }
                (props, None)
            }
            MprisCmd::Position(secs) => {
                let jumped = (secs - s.position_now()).abs() > SEEK_JUMP_SECS;
                s.anchored = true;
                s.set_position(secs);
                (Vec::new(), jumped.then(|| to_time(secs)))
            }
        }
    }
}

fn playback_status(state: PlayState) -> PlaybackStatus {
    match state {
        PlayState::Playing => PlaybackStatus::Playing,
        PlayState::Paused => PlaybackStatus::Paused,
        PlayState::Stopped => PlaybackStatus::Stopped,
    }
}

impl RootInterface for Player {
    async fn raise(&self) -> fdo::Result<()> {
        Ok(())
    }

    async fn quit(&self) -> fdo::Result<()> {
        Ok(())
    }

    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_fullscreen(&self, _: bool) -> zbus::Result<()> {
        Err(zbus::Error::Unsupported)
    }

    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn identity(&self) -> fdo::Result<String> {
        Ok("shmc".into())
    }

    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok(String::new())
    }

    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

impl PlayerInterface for Player {
    async fn next(&self) -> fdo::Result<()> {
        self.key(MediaKey::Next)
    }

    async fn previous(&self) -> fdo::Result<()> {
        self.key(MediaKey::Prev)
    }

    async fn pause(&self) -> fdo::Result<()> {
        self.key(MediaKey::Pause)
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        self.key(MediaKey::Toggle)
    }

    async fn stop(&self) -> fdo::Result<()> {
        self.key(MediaKey::Stop)
    }

    async fn play(&self) -> fdo::Result<()> {
        self.key(MediaKey::Play)
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        self.key(MediaKey::SeekBy(offset.as_millis()))
    }

    /// A stale track id, or a position outside the track, is ignored, as the spec asks.
    async fn set_position(&self, id: TrackId, position: Time) -> fdo::Result<()> {
        let target = {
            let s = self.state();
            s.track
                .as_ref()
                .filter(|t| id != TrackId::NO_TRACK && track_id(&t.rating_key) == id)
                .and_then(|t| {
                    let past_end = t.length_ms.is_some_and(|ms| position.as_millis() > ms as i64);
                    (!position.is_negative() && !past_end).then(|| position.as_millis() as u64)
                })
        };
        match target {
            Some(ms) => self.key(MediaKey::SeekTo(ms)),
            None => Ok(()),
        }
    }

    async fn open_uri(&self, _: String) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("shmc plays only from its queue".into()))
    }

    async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
        Ok(playback_status(self.state().status.state))
    }

    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        Ok(LoopStatus::None)
    }

    async fn set_loop_status(&self, _: LoopStatus) -> zbus::Result<()> {
        Err(zbus::Error::Unsupported)
    }

    async fn rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn set_rate(&self, _: PlaybackRate) -> zbus::Result<()> {
        Err(zbus::Error::Unsupported)
    }

    async fn shuffle(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_shuffle(&self, _: bool) -> zbus::Result<()> {
        Err(zbus::Error::Unsupported)
    }

    async fn metadata(&self) -> fdo::Result<Metadata> {
        Ok(self.state().metadata())
    }

    async fn volume(&self) -> fdo::Result<Volume> {
        Ok(self.state().status.volume / 100.0)
    }

    async fn set_volume(&self, _: Volume) -> zbus::Result<()> {
        Err(zbus::Error::Unsupported)
    }

    async fn position(&self) -> fdo::Result<Time> {
        Ok(to_time(self.state().position_now()))
    }

    async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(1.0)
    }

    async fn can_go_next(&self) -> fdo::Result<bool> {
        Ok(self.state().status.can_next)
    }

    async fn can_go_previous(&self) -> fdo::Result<bool> {
        Ok(self.state().status.can_prev)
    }

    async fn can_play(&self) -> fdo::Result<bool> {
        Ok(self.state().track.is_some())
    }

    async fn can_pause(&self) -> fdo::Result<bool> {
        Ok(self.state().track.is_some())
    }

    async fn can_seek(&self) -> fdo::Result<bool> {
        Ok(self.state().track.is_some())
    }

    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}
