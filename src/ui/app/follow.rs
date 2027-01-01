//! The playing row stays at the top of the Queue until the user browses.

use super::{App, ListRef, Tab, TRANSIENT};
use crate::ui::keymap::{Act, KeyCtx};
use crate::ui::scroll::ScrollId;
use std::time::Instant;

pub(super) struct QueueFollow {
    pub(super) on: bool,
    notice: Option<PausedNotice>,
    /// A selection held back a track change.
    missed: bool,
}

impl QueueFollow {
    pub(super) fn new(on: bool) -> Self {
        Self { on, notice: None, missed: false }
    }
}

struct PausedNotice {
    /// The status epoch while it is on screen.
    epoch: u64,
    first_shown: Instant,
}

impl App {
    /// Not while filtered, when the playing row may be hidden, nor while selecting, when the
    /// cursor is one end of the selection.
    pub(super) fn follow_queue(&mut self) {
        if !self.ui.auto_follow
            || !self.queue_follow.on
            || self.tab != Tab::Queue
            || self.queue.filter.typing
            || self.queue.filter.is_active()
        {
            return;
        }
        if self.selecting_in_queue() {
            self.queue_follow.missed = true;
            return;
        }
        let Some(cur) = self.current else { return };
        if cur >= self.queue.items.len() {
            return;
        }
        self.queue.state.select(Some(cur));
        self.scroll.pin_top(ScrollId::Queue);
    }

    pub(super) fn follow_after_selection(&mut self) {
        if !self.selecting_in_queue() && std::mem::take(&mut self.queue_follow.missed) {
            self.follow_queue();
        }
    }

    /// True when this call paused it. With nothing playing there is nothing to follow.
    pub(super) fn pause_queue_follow(&mut self) -> bool {
        if self.active_list() != ListRef::Queue {
            return false;
        }
        // or `o` then a move would pin the new cursor
        self.scroll.release_top(ScrollId::Queue);
        let paused = self.current.is_some() && std::mem::take(&mut self.queue_follow.on);
        if paused {
            self.show_follow_paused(Instant::now());
        } else {
            self.put_back_paused_notice();
        }
        paused
    }

    /// Not in visual mode, where it would cover the label.
    pub(super) fn put_back_paused_notice(&mut self) {
        if self.visual.is_none() && self.current.is_some() {
            if let Some(notice) = &self.queue_follow.notice {
                self.show_follow_paused(notice.first_shown);
            }
        }
    }

    fn show_follow_paused(&mut self, first_shown: Instant) {
        let left = TRANSIENT.saturating_sub(first_shown.elapsed());
        if left.is_zero() {
            return;
        }
        self.transient_for(self.follow_paused_text(), left, false);
        self.queue_follow.notice = Some(PausedNotice { epoch: self.status_epoch, first_shown });
    }

    pub(super) fn follow_paused_text(&self) -> String {
        let key = self
            .keymap
            .first_key(KeyCtx::Queue, &Act::JumpToPlaying)
            .unwrap_or_else(|| ":playing".into());
        if self.queue.filter.is_active() {
            format!("queue follow: paused (clear the filter, then {key})")
        } else {
            format!("queue follow: paused ({key} to resume)")
        }
    }

    /// Before a key clears the line: only a notice still on it can be put back by that key.
    pub(super) fn keep_follow_notice_if_shown(&mut self) {
        // the `g` or `/` before this key has cleared the line
        if self.pending_g || self.queue.filter.typing {
            return;
        }
        let shown = (!self.status.is_empty()).then_some(self.status_epoch);
        self.queue_follow.notice.take_if(|notice| Some(notice.epoch) != shown);
    }
}

#[cfg(test)]
mod tests {
    use super::super::update_notice::tests::{app, expire, NOTICE};
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    const PAUSED: &str = "queue follow: paused (o to resume)";

    async fn playing() -> App {
        let mut app = app().await;
        app.current = Some(0);
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[tokio::test]
    async fn moving_on_does_not_extend_the_paused_notice() {
        let mut app = playing().await;
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.status, PAUSED);

        app.queue_follow.notice.as_mut().unwrap().first_shown =
            Instant::now().checked_sub(TRANSIENT).unwrap();
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.status, "");
    }

    #[tokio::test]
    async fn a_paused_notice_another_key_cleared_does_not_return() {
        let mut app = playing().await;
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.status, "");
    }

    #[tokio::test]
    async fn the_update_notice_waits_for_the_paused_notice() {
        let mut app = playing().await;
        app.update_available(NOTICE.into());
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.status, PAUSED);
        expire(&mut app);
        assert_eq!(app.status, NOTICE);
    }
}
