//! The newer-release message, shown once in full when the status line is free.

use super::App;

const SHOWN_SECS: u64 = 10;

pub(super) struct UpdateNotice {
    text: String,
    /// The status epoch while it is on screen.
    showing: Option<u64>,
}

impl App {
    pub(crate) fn update_available(&mut self, text: String) {
        self.update_notice = Some(UpdateNotice { text, showing: None });
        if self.status.is_empty() {
            self.show_update_notice();
        }
    }

    /// `ended` is the epoch of the message that left the line.
    pub(super) fn status_line_free(&mut self, ended: u64) {
        match &self.update_notice {
            Some(notice) if notice.showing == Some(ended) => self.update_notice = None,
            Some(_) => self.show_update_notice(),
            None => {}
        }
    }

    fn show_update_notice(&mut self) {
        let Some(text) = self.update_notice.as_ref().map(|n| n.text.clone()) else { return };
        self.transient_secs(text, SHOWN_SECS, false);
        let epoch = self.status_epoch;
        if let Some(notice) = self.update_notice.as_mut() {
            notice.showing = Some(epoch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::PlexHandle;
    use super::*;
    use crate::config::{KeyTable, MpvConfig, UiConfig};

    const NOTICE: &str = "shmc 9.9.9 is available";

    async fn app() -> App {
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

    fn expire(app: &mut App) {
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
    async fn a_dismissed_notice_does_not_return() {
        let mut app = app().await;
        app.update_available(NOTICE.into());
        app.dismiss_status();
        app.transient("next".into());
        expire(&mut app);
        assert_eq!(app.status, "");
    }
}
