//! An open question stays on the status line until a key answers it or it lapses, as its
//! answer counts either way.

use super::App;
use std::time::{Duration, Instant};

pub(super) struct QuestionLine {
    text: String,
    /// The status epoch while it is on screen.
    epoch: u64,
    until: Instant,
}

impl App {
    pub(super) fn show_question(&mut self, text: String) {
        self.put_question(text, Instant::now() + Duration::from_secs(self.confirm_timeout_secs));
    }

    fn put_question(&mut self, text: String, until: Instant) {
        self.transient_for(text.clone(), until.saturating_duration_since(Instant::now()), false);
        self.question_line = Some(QuestionLine { text, epoch: self.status_epoch, until });
    }

    fn question_open(&self) -> bool {
        self.pending_clear.is_some()
            || self.pending_playlist.is_some()
            || self.has_pending_rating()
            || self.has_playlist_question()
    }

    /// After each message: puts back a question that another text replaced. An error keeps
    /// the line for its own time first.
    pub(super) fn keep_question(&mut self) {
        if !self.question_open() {
            self.question_line = None;
        }
        let Some(q) = self.question_line.as_ref().filter(|q| Instant::now() < q.until) else {
            return;
        };
        let text =
            if self.pending_clear.is_some() { self.clear_question() } else { q.text.clone() };
        let showing = !self.status.is_empty();
        let in_place = showing && q.epoch == self.status_epoch && q.text == text;
        if in_place || (showing && self.status_error) {
            return;
        }
        let until = q.until;
        self.put_question(text, until);
    }
}

#[cfg(test)]
mod tests {
    use super::super::playlist_edit::Ask;
    use super::super::update_notice::tests::app;
    use super::super::Msg;
    use super::*;

    async fn asking() -> App {
        let mut app = app().await;
        app.ask(Ask::Delete { id: "p1".into(), name: "Late".into() }, "delete it?".into());
        app
    }

    #[tokio::test]
    async fn a_question_returns_after_an_error() {
        let mut app = asking().await;
        app.handle_msg(Msg::Error("boom".into()));
        assert_eq!(app.status, "boom");
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, "delete it?");
    }

    #[tokio::test]
    async fn a_lapsed_question_does_not_return() {
        let mut app = asking().await;
        app.handle_msg(Msg::Error("boom".into()));
        app.question_line.as_mut().unwrap().until = Instant::now();
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, "");
    }
}
