use std::path::PathBuf;

use tokio::sync::mpsc::UnboundedSender;

use super::MediaKey;

#[cfg(target_os = "linux")]
mod dbus;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    pub rating_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub length_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    pub state: PlayState,
    pub can_next: bool,
    pub can_prev: bool,
    /// 0 to 100.
    pub volume: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MprisCmd {
    Track(Option<TrackInfo>),
    /// The cached cover file of the playing track.
    Cover(Option<PathBuf>),
    Status(Status),
    /// In seconds.
    Position(f64),
}

/// Publishes the player on the session bus. `None` off Linux; a missing bus only logs.
pub fn spawn(
    on_key: impl Fn(MediaKey) + Send + Sync + 'static,
) -> Option<UnboundedSender<MprisCmd>> {
    #[cfg(target_os = "linux")]
    return Some(dbus::spawn(on_key));
    #[cfg(not(target_os = "linux"))]
    {
        let _ = on_key;
        None
    }
}
