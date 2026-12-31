//! The playing row stays at the top of the Queue until the user browses.

use super::{App, ListRef, Tab};
use crate::ui::keymap::{Act, KeyCtx};
use crate::ui::scroll::ScrollId;

impl App {
    /// Not while filtered: the playing row may be hidden.
    pub(super) fn follow_queue(&mut self) {
        if !self.ui.auto_follow
            || !self.queue_follow
            || self.tab != Tab::Queue
            || self.queue.filter.is_active()
        {
            return;
        }
        let Some(cur) = self.current else { return };
        if cur >= self.queue.items.len() {
            return;
        }
        self.queue.state.select(Some(cur));
        self.scroll.pin_top(ScrollId::Queue);
    }

    pub(super) fn pause_queue_follow(&mut self) {
        if self.active_list() != ListRef::Queue {
            return;
        }
        // or `o` then a move would pin the new cursor
        self.scroll.release_top(ScrollId::Queue);
        if self.queue_follow {
            self.queue_follow = false;
            let key = self
                .keymap
                .first_key(KeyCtx::Queue, &Act::JumpToPlaying)
                .unwrap_or_else(|| ":playing".into());
            self.transient(format!("queue follow: paused ({key} to resume)"));
        }
    }
}
