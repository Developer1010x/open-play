//! Which caption lines go on the band now and which wait. One window of fast
//! speech wraps to more lines than the band holds, so its text is shown a page
//! (`CaptionLimits::max_lines` lines) at a time. Cutting it to the newest lines
//! instead would lose the beginning without anybody having seen it.
//!
//! Pure logic: the caller gives the time. The lines are kept in memory only,
//! never logged, and `Debug` prints a count.

use std::collections::VecDeque;
use std::fmt;
use std::time::{Duration, Instant};

use crate::text::{sanitise_caption, CaptionLimits};

/// How long a page stays before the next one may push it away. Two pages fit in
/// the 4 s between two windows, so waiting lines do not pile up.
pub const PAGE_TIME: Duration = Duration::from_secs(2);
/// Most pages held. 5 s of speech is about three lines; more than this is a
/// looping model or a backlog, and then the oldest lines are dropped.
const MAX_PAGES: usize = 2;

/// Caption lines on their way to the band.
pub struct Pager {
    limits: CaptionLimits,
    waiting: VecDeque<String>,
    next_at: Option<Instant>,
}

impl Pager {
    /// An empty pager; a page is `limits.max_lines` lines (at least one).
    pub fn new(limits: CaptionLimits) -> Self {
        Self {
            limits,
            waiting: VecDeque::new(),
            next_at: None,
        }
    }

    fn page(&self) -> usize {
        self.limits.max_lines.max(1)
    }

    /// Sanitises and wraps `raw` ([`sanitise_caption`]) and queues its lines.
    pub fn add(&mut self, raw: &str) {
        let held = self.page().saturating_mul(MAX_PAGES);
        let limits = CaptionLimits {
            max_lines: held,
            ..self.limits
        };
        if let Some(text) = sanitise_caption(raw, limits) {
            self.waiting.extend(text.lines().iter().cloned());
        }
        let excess = self.waiting.len().saturating_sub(held);
        self.waiting.drain(..excess);
    }

    /// The lines to add to the band at `now`, at most one page. Empty when
    /// nothing waits or the last page has not been up for [`PAGE_TIME`].
    pub fn due(&mut self, now: Instant) -> Vec<String> {
        if self.waiting.is_empty() || self.next_at.is_some_and(|t| now < t) {
            return Vec::new();
        }
        self.next_at = Some(now + PAGE_TIME);
        let n = self.page().min(self.waiting.len());
        self.waiting.drain(..n).collect()
    }
}

impl fmt::Debug for Pager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pager(<{} lines>)", self.waiting.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Committer;

    fn pager() -> Pager {
        Pager::new(CaptionLimits::default())
    }

    /// What two overlapping windows of one 6 s sentence gave with the real
    /// model: the first wraps to three lines on a band of two.
    #[test]
    fn the_start_of_a_long_window_is_shown_before_its_end() {
        let (mut c, mut p, t) = (Committer::new(), pager(), Instant::now());
        p.add(&c.commit(
            "And so my fellow Americans ask not what your country can do for you. \
             Ask what you can do.",
        ));
        let mut shown = p.due(t);
        assert_eq!(shown.len(), 2, "the first page is up at once");
        p.add(&c.commit("Ask what you can do for your country."));
        assert!(p.due(t + PAGE_TIME / 2).is_empty(), "the page stays up");
        shown.extend(p.due(t + PAGE_TIME));
        assert_eq!(
            shown.join(" "),
            "And so my fellow Americans ask not what your country can do for you. \
             Ask what you can do. for your country."
        );
        assert!(p.due(t + 9 * PAGE_TIME).is_empty(), "nothing comes twice");
    }

    #[test]
    fn a_short_text_after_a_pause_is_up_at_once() {
        let (mut p, t) = (pager(), Instant::now());
        p.add("one");
        assert_eq!(p.due(t), ["one"]);
        p.add("two");
        assert_eq!(p.due(t + 2 * PAGE_TIME), ["two"]);
    }

    #[test]
    fn nothing_visible_queues_nothing() {
        let mut p = pager();
        p.add(" \u{200B}\n");
        assert!(p.due(Instant::now()).is_empty());
    }

    #[test]
    fn a_looping_model_cannot_pile_lines_up() {
        let (mut p, t) = (pager(), Instant::now());
        for _ in 0..50 {
            p.add(&"word ".repeat(10_000));
        }
        p.add("newest");
        let pages: Vec<_> = (0..10).map(|i| p.due(t + i * PAGE_TIME)).collect();
        assert_eq!(pages.iter().filter(|p| !p.is_empty()).count(), MAX_PAGES);
        assert!(pages.iter().all(|p| p.len() <= 2));
        assert_eq!(pages[1].last().unwrap(), "newest");
    }

    #[test]
    fn debug_has_no_words() {
        let mut p = pager();
        p.add("SECRETMARKER");
        assert!(!format!("{p:?}").contains("SECRETMARKER"));
    }
}
