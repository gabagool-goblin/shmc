//! An open question stays on the status line until a key answers it or it lapses, as its
//! answer counts either way.

use super::App;
use std::time::{Duration, Instant};

pub(super) struct QuestionLine {
    text: String,
    /// The status epoch while it is on screen.
    epoch: u64,
    until: Instant,
    /// The last message it covered, shown after the question if its answer has none.
    missed: Option<String>,
}

impl App {
    pub(super) fn show_question(&mut self, text: String) {
        let until = Instant::now() + Duration::from_secs(self.confirm_timeout_secs);
        self.put_question(text, until, None);
    }

    fn put_question(&mut self, text: String, until: Instant, missed: Option<String>) {
        self.transient_for(text.clone(), until.saturating_duration_since(Instant::now()), false);
        self.question_line = Some(QuestionLine { text, epoch: self.status_epoch, until, missed });
    }

    fn question_open(&self) -> bool {
        self.pending_clear.is_some()
            || self.pending_playlist.is_some()
            || self.has_pending_rating()
            || self.has_playlist_question()
    }

    /// False once it lapses, though a lapsed question stays open until the next key.
    pub(super) fn question_asked(&self) -> bool {
        self.question_open()
            && self.question_line.as_ref().is_some_and(|q| Instant::now() < q.until)
    }

    pub(super) fn question_cancelled(&mut self) {
        let missed = self.question_line.take().and_then(|q| q.missed);
        self.transient(match missed {
            Some(msg) => format!("cancelled · {msg}"),
            None => "cancelled".into(),
        });
    }

    fn question_text(&mut self) -> Option<String> {
        if self.pending_clear.is_some() {
            return Some(self.clear_question());
        }
        self.open_delete_question()
    }

    /// After each message: puts back a question that another text replaced. An error keeps
    /// the line for its own time first.
    pub(super) fn keep_question(&mut self) {
        if !self.question_open() {
            let missed = self.question_line.take().and_then(|q| q.missed);
            if let Some(msg) = missed.filter(|_| self.status.is_empty()) {
                self.transient(msg);
            }
        }
        let asked = self.question_asked();
        let (free, notice) = (self.status.is_empty(), self.update_notice_on_screen());
        let Some(q) = self.question_line.as_mut() else { return };
        let covered = !free && q.epoch != self.status_epoch;
        // the error can be about what the covered message said
        if covered && (self.status_error || (!asked && !notice)) {
            q.missed = None;
            return;
        }
        if !asked {
            if let Some(msg) = q.missed.take_if(|_| free || notice) {
                self.transient(msg);
            }
            return;
        }
        let old = q.text.clone();
        let text = self.question_text().unwrap_or_else(|| old.clone());
        if !free && !covered && text == old {
            return;
        }
        let Some(q) = self.question_line.take() else { return };
        let missed = if covered && !notice { Some(self.status.clone()) } else { q.missed };
        self.put_question(text, q.until, missed);
    }
}

#[cfg(test)]
mod tests {
    use super::super::playlist_edit::Ask;
    use super::super::update_notice::tests::{app, NOTICE};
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

    #[tokio::test]
    async fn a_covered_message_shows_when_the_question_lapses() {
        let mut app = asking().await;
        app.handle_msg(rated());
        assert_eq!(app.status, "delete it?");
        app.question_line.as_mut().unwrap().until = Instant::now();
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, "rating cleared: Late");
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, "", "only once");
    }

    fn rated() -> Msg {
        Msg::Rated { rating_key: "1".into(), rating: None, title: "Late".into() }
    }

    #[tokio::test]
    async fn an_error_drops_the_message_it_may_make_wrong() {
        let mut app = asking().await;
        app.handle_msg(rated());
        app.handle_msg(Msg::Error("boom".into()));
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        app.question_cancelled();
        assert_eq!(app.status, "cancelled");
    }

    #[tokio::test]
    async fn a_covered_message_goes_before_the_update_notice() {
        let mut app = asking().await;
        app.handle_msg(Msg::UpdateAvailable(NOTICE.into()));
        app.handle_msg(rated());
        app.question_line.as_mut().unwrap().until = Instant::now();
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, "rating cleared: Late");
        app.handle_msg(Msg::ClearStatus(app.status_epoch));
        assert_eq!(app.status, NOTICE);
    }
}
