//! The newer-release message, shown once in full when the status line is free.

use super::App;
use std::time::{Duration, Instant};

const SHOWN_SECS: u64 = 10;
/// A key that repeats must not take the notice away before it can be read.
const READ_AFTER: Duration = Duration::from_secs(2);

pub(super) struct UpdateNotice {
    text: String,
    /// The status epoch while it is on screen.
    showing: Option<u64>,
    first_shown: Option<Instant>,
}

impl App {
    pub(crate) fn update_available(&mut self, text: String) {
        self.update_notice = Some(UpdateNotice { text, showing: None, first_shown: None });
        if self.status.is_empty() {
            self.show_update_notice();
        }
    }

    /// `ended` is the epoch of the message that left the line.
    pub(super) fn status_line_free(&mut self, ended: u64, dismissed: bool) {
        match &self.update_notice {
            Some(notice)
                if notice.showing == Some(ended)
                    && !(dismissed
                        && notice.first_shown.is_some_and(|at| at.elapsed() < READ_AFTER)) =>
            {
                self.update_notice = None;
            }
            Some(_) => {
                if let Some(n) = self.update_notice.as_mut().filter(|n| n.showing != Some(ended)) {
                    n.first_shown = None;
                }
                self.show_update_notice();
            }
            None => {}
        }
    }

    pub(super) fn update_notice_on_screen(&self) -> bool {
        self.update_notice.as_ref().is_some_and(|n| n.showing == Some(self.status_epoch))
    }

    fn show_update_notice(&mut self) {
        let Some(text) = self.update_notice.as_ref().map(|n| n.text.clone()) else { return };
        self.transient_secs(text, SHOWN_SECS, false);
        let epoch = self.status_epoch;
        if let Some(notice) = self.update_notice.as_mut() {
            notice.showing = Some(epoch);
            notice.first_shown.get_or_insert_with(Instant::now);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::PlexHandle;
    use super::*;
    use crate::config::{KeyTable, MpvConfig, UiConfig};

    pub(in crate::ui::app) const NOTICE: &str = "shmc 9.9.9 is available";

    pub(in crate::ui::app) async fn app() -> App {
        let cfg = MpvConfig {
            path: "mpv".into(),
            extra_args: vec!["--ao=null".into()],
            ..MpvConfig::default()
        };
        let (mpv, _events) = crate::playback::mpv::spawn(&cfg).await.expect("spawn mpv");
        let (plex_tx, _plex_rx) = tokio::sync::mpsc::unbounded_channel();
        let (msg_tx, _msg_rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            "http://127.0.0.1:1".into(),
            "TOK".into(),
            PlexHandle { tx: plex_tx },
            mpv,
            50.0,
            None,
            false,
            [0, 0],
            msg_tx,
            UiConfig::default(),
            &KeyTable::default(),
        )
    }

    pub(in crate::ui::app) fn expire(app: &mut App) {
        app.clear_status(app.status_epoch);
    }

    #[tokio::test]
    async fn a_message_that_replaces_the_notice_hands_the_line_back() {
        let mut app = app().await;
        app.update_available(NOTICE.into());
        app.transient("queue restored".into());
        expire(&mut app);
        assert_eq!(app.status, NOTICE);
        expire(&mut app);
        app.transient("next".into());
        expire(&mut app);
        assert_eq!(app.status, "");
    }

    #[tokio::test]
    async fn the_notice_waits_for_the_message_on_screen() {
        let mut app = app().await;
        app.transient("queue restored".into());
        app.update_available(NOTICE.into());
        assert_eq!(app.status, "queue restored");
        expire(&mut app);
        assert_eq!(app.status, NOTICE);
        assert!(!app.status_error);
    }

    #[tokio::test]
    async fn time_behind_another_message_does_not_count_as_read() {
        let mut app = app().await;
        app.update_available(NOTICE.into());
        app.transient("next".into());
        app.update_notice.as_mut().unwrap().first_shown = Instant::now().checked_sub(READ_AFTER);
        expire(&mut app);
        app.dismiss_status();
        assert_eq!(app.status, NOTICE);
    }

    #[tokio::test]
    async fn a_dismissed_notice_does_not_return() {
        let mut app = app().await;
        app.update_available(NOTICE.into());
        app.dismiss_status();
        assert_eq!(app.status, NOTICE, "a held key dismissed it at once");
        app.update_notice.as_mut().unwrap().first_shown = Instant::now().checked_sub(READ_AFTER);
        app.dismiss_status();
        assert_eq!(app.status, "");
        app.transient("next".into());
        expire(&mut app);
        assert_eq!(app.status, "");
    }
}
