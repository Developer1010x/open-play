//! Caption text hygiene. Model output is untrusted: it was written by a model
//! fed arbitrary audio. It is drawn as plain text only, never as markup, and
//! never used as a window title, file name or status text.

use openplay_protocol::is_hidden_or_misleading;
use std::fmt;

/// Caps on what is shown. The newest lines are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptionLimits {
    /// Most characters in one line.
    pub max_line_chars: usize,
    /// Most lines shown.
    pub max_lines: usize,
}

impl Default for CaptionLimits {
    /// Two lines at most (design note, section 9).
    fn default() -> Self {
        Self {
            max_line_chars: 42,
            max_lines: 2,
        }
    }
}

/// Sanitised caption lines, safe to draw as plain text.
#[derive(Clone, PartialEq, Eq)]
pub struct CaptionText {
    lines: Vec<String>,
}

impl CaptionText {
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
}

/// Line count only, so a log line cannot carry what was said.
impl fmt::Debug for CaptionText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CaptionText(<{} lines>)", self.lines.len())
    }
}

/// Strips hidden, control and bidi characters (the same rule as
/// [`is_hidden_or_misleading`], which names on the Allow prompt use), turns
/// every kind of whitespace into one space, wraps to `max_line_chars` and keeps
/// the last `max_lines` lines. Returns `None` if nothing visible is left.
pub fn sanitise_caption(raw: &str, limits: CaptionLimits) -> Option<CaptionText> {
    let max_line = limits.max_line_chars.max(1);
    let max_lines = limits.max_lines.max(1);
    // Bound the work: a hostile model can emit megabytes. Keep the newest part.
    let budget = max_line.saturating_mul(max_lines).saturating_mul(4);
    let total = raw.chars().count();
    let skip = total.saturating_sub(budget.saturating_mul(2));

    let mut words: Vec<String> = vec![String::new()];
    for c in raw.chars().skip(skip) {
        if c.is_whitespace() {
            if !words.last().is_some_and(String::is_empty) {
                words.push(String::new());
            }
        } else if !is_hidden_or_misleading(c) {
            words.last_mut().expect("never empty").push(c);
        }
    }

    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for word in words.iter().filter(|w| !w.is_empty()) {
        let mut rest: Vec<char> = word.chars().collect();
        // A word longer than a line is split hard.
        while rest.len() > max_line {
            if cur_len > 0 {
                lines.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
            let tail = rest.split_off(max_line);
            lines.push(rest.into_iter().collect());
            rest = tail;
        }
        let n = rest.len();
        if cur_len > 0 && cur_len + 1 + n > max_line {
            lines.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        if cur_len > 0 {
            cur.push(' ');
            cur_len += 1;
        }
        cur.extend(rest);
        cur_len += n;
    }
    if cur_len > 0 {
        lines.push(cur);
    }
    if lines.is_empty() {
        return None;
    }
    let keep_from = lines.len().saturating_sub(max_lines);
    Some(CaptionText {
        lines: lines.split_off(keep_from),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim(c: usize, l: usize) -> CaptionLimits {
        CaptionLimits {
            max_line_chars: c,
            max_lines: l,
        }
    }

    #[test]
    fn strips_control_bidi_and_zero_width() {
        let raw = "he\u{202E}llo\u{200B} wor\u{0007}ld\u{FEFF}\u{2066}!";
        let t = sanitise_caption(raw, lim(40, 2)).unwrap();
        assert_eq!(t.lines(), ["hello world!"]);
    }

    #[test]
    fn newlines_and_tabs_become_spaces() {
        let t = sanitise_caption("a\n\nb\tc\u{2028}d", lim(40, 2)).unwrap();
        assert_eq!(t.lines(), ["a b c d"]);
    }

    #[test]
    fn nothing_visible_is_none() {
        assert!(sanitise_caption("\u{202E}\u{200B}  \n", lim(10, 2)).is_none());
        assert!(sanitise_caption("", lim(10, 2)).is_none());
    }

    #[test]
    fn line_length_cap_holds_and_long_words_split() {
        let t = sanitise_caption(&"x".repeat(25), lim(10, 5)).unwrap();
        assert_eq!(t.lines(), ["xxxxxxxxxx", "xxxxxxxxxx", "xxxxx"]);
        let t = sanitise_caption("aaa bbb ccc ddd", lim(7, 5)).unwrap();
        assert_eq!(t.lines(), ["aaa bbb", "ccc ddd"]);
    }

    #[test]
    fn line_count_cap_keeps_newest() {
        let t = sanitise_caption("one two three four five six", lim(8, 2)).unwrap();
        assert_eq!(t.lines().len(), 2);
        assert_eq!(t.lines(), ["four", "five six"]);
    }

    #[test]
    fn huge_input_is_bounded() {
        let raw = "word ".repeat(1_000_000);
        let t = sanitise_caption(&raw, CaptionLimits::default()).unwrap();
        assert!(t.lines().len() <= 2);
        assert!(t.lines().iter().all(|l| l.chars().count() <= 42));
    }

    #[test]
    fn debug_has_no_text() {
        let t = sanitise_caption("SECRETMARKER", lim(40, 2)).unwrap();
        assert!(!format!("{t:?}").contains("SECRETMARKER"));
    }
}
