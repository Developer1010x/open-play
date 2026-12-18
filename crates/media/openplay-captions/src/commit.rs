//! Which words of a decode are new. Windows overlap, so the engine says most
//! of the previous window's last words again; showing them again would repeat
//! them on the band.
//!
//! The rule is deliberately small (a known weak area, design note section 8):
//! compare words after lower-casing and dropping everything that is not a
//! letter or digit. If the **start** of the new text equals the **end** of what
//! was already shown, for at least two words, drop that run. If the whole new
//! text equals the end of what was shown, drop all of it (any length). Nothing
//! else is touched, so a word the engine heard differently the second time is
//! shown twice, and a phrase said twice in a row on purpose is shown once.
//!
//! The words are kept in memory only, never logged, and `Debug` prints a count.

use std::collections::VecDeque;
use std::fmt;

/// Words of history compared against. A window is a few seconds of speech, so
/// the overlap is far shorter than this.
const TAIL_WORDS: usize = 40;
/// Shortest overlap that counts, unless it is the whole new text.
const MIN_OVERLAP: usize = 2;

/// What has been shown so far, as normalised words.
#[derive(Default)]
pub struct Committer {
    tail: VecDeque<String>,
}

fn normal(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Committer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the part of `text` that was not shown yet (words joined by one
    /// space, original spelling), and remembers it as shown. Empty when there
    /// is nothing new.
    pub fn commit(&mut self, text: &str) -> String {
        let words: Vec<&str> = text.split_whitespace().collect();
        let norm: Vec<String> = words.iter().map(|w| normal(w)).collect();
        let most = self.tail.len().min(words.len());
        let skip = (1..=most)
            .rev()
            .find(|&k| {
                (k >= MIN_OVERLAP || k == words.len())
                    && self
                        .tail
                        .iter()
                        .skip(self.tail.len() - k)
                        .zip(&norm[..k])
                        .all(|(a, b)| a == b)
            })
            .unwrap_or(0);
        for w in &norm[skip..] {
            self.tail.push_back(w.clone());
            if self.tail.len() > TAIL_WORDS {
                self.tail.pop_front();
            }
        }
        words[skip..].join(" ")
    }

    /// Forget what was shown (after a pause, the same words may be said again).
    pub fn reset(&mut self) {
        self.tail.clear();
    }
}

impl fmt::Debug for Committer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Committer(<{} words>)", self.tail.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_text_is_all_new() {
        assert_eq!(Committer::new().commit("ask not what"), "ask not what");
    }

    #[test]
    fn an_overlapping_window_adds_only_the_new_words() {
        let mut c = Committer::new();
        assert_eq!(
            c.commit("ask not what your country"),
            "ask not what your country"
        );
        assert_eq!(
            c.commit("What your country can do for you"),
            "can do for you"
        );
        assert_eq!(c.commit("do for you ask what"), "ask what");
    }

    #[test]
    fn case_and_punctuation_do_not_defeat_the_match() {
        let mut c = Committer::new();
        c.commit("so, my fellow Americans");
        assert_eq!(c.commit("My fellow americans: ask not"), "ask not");
    }

    #[test]
    fn a_repeated_window_is_shown_once() {
        let mut c = Committer::new();
        assert_eq!(c.commit("Thank you."), "Thank you.");
        assert_eq!(c.commit("Thank you."), "");
        assert_eq!(c.commit("thank you"), "");
    }

    #[test]
    fn a_single_word_overlap_is_not_enough_unless_it_is_everything() {
        let mut c = Committer::new();
        c.commit("we will go to the");
        // One shared word then new ones: shown in full.
        assert_eq!(c.commit("the park today"), "the park today");
        let mut c = Committer::new();
        c.commit("we will go to the park");
        assert_eq!(c.commit("park"), "");
    }

    #[test]
    fn unrelated_text_is_shown_in_full() {
        let mut c = Committer::new();
        c.commit("one two three");
        assert_eq!(c.commit("four five six"), "four five six");
    }

    #[test]
    fn reset_forgets_so_the_words_can_come_again() {
        let mut c = Committer::new();
        c.commit("thank you");
        c.reset();
        assert_eq!(c.commit("thank you"), "thank you");
    }

    #[test]
    fn history_is_bounded() {
        let mut c = Committer::new();
        for i in 0..500 {
            c.commit(&format!("w{i}x w{i}y"));
        }
        assert!(c.tail.len() <= TAIL_WORDS);
    }

    #[test]
    fn debug_has_no_words() {
        let mut c = Committer::new();
        c.commit("SECRETMARKER words");
        assert!(!format!("{c:?}").contains("SECRETMARKER"));
    }
}
