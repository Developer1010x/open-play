//! What this session has pressed and not yet released.

use std::collections::BTreeSet;

use crate::platform::InputEvent;

/// Most keys and buttons one session may hold at once.
pub const MAX_HELD: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Control {
    Key(u32),
    Button(u32),
}

/// What a press did to the tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Newly held: forward it.
    New,
    /// Already held. The sender does not auto-repeat, so this is ignored.
    Repeat,
    /// Too many held. Not recorded; do not forward it.
    Full,
}

/// Keys and buttons that this session pressed, and nothing else. Only these
/// can be released on its behalf, so it can never release another source's
/// key.
#[derive(Default)]
pub struct HeldKeys {
    set: BTreeSet<Control>,
}

impl std::fmt::Debug for HeldKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldKeys { .. }")
    }
}

impl HeldKeys {
    pub fn new() -> Self {
        Self::default()
    }

    fn press(&mut self, c: Control) -> Press {
        if self.set.contains(&c) {
            Press::Repeat
        } else if self.set.len() >= MAX_HELD {
            Press::Full
        } else {
            self.set.insert(c);
            Press::New
        }
    }

    /// Records a key press. [`Press`] says if it is new, a repeat or over the cap.
    pub fn press_key(&mut self, code: u32) -> Press {
        self.press(Control::Key(code))
    }

    /// Like `press_key`, but the cap does not apply. Only for the keys of the
    /// take-back chord (seven at most), so the chord can always be seen.
    pub(crate) fn press_key_priority(&mut self, code: u32) -> Press {
        if self.set.insert(Control::Key(code)) {
            Press::New
        } else {
            Press::Repeat
        }
    }

    pub(crate) fn key_codes(&self) -> Vec<u32> {
        self.set
            .iter()
            .filter_map(|c| match c {
                Control::Key(k) => Some(*k),
                Control::Button(_) => None,
            })
            .collect()
    }

    /// Records a button press, under the same cap as keys.
    pub fn press_button(&mut self, code: u32) -> Press {
        self.press(Control::Button(code))
    }

    /// True if it was held. A release of something not held is dropped.
    pub fn release_key(&mut self, code: u32) -> bool {
        self.set.remove(&Control::Key(code))
    }

    /// True if it was held. A release of something not held is dropped.
    pub fn release_button(&mut self, code: u32) -> bool {
        self.set.remove(&Control::Button(code))
    }

    pub fn key_held(&self, code: u32) -> bool {
        self.set.contains(&Control::Key(code))
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Releases for exactly what is held, keys by code then buttons by code,
    /// and forgets them. The order is the same every time.
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.set)
            .into_iter()
            .map(|c| match c {
                Control::Key(code) => InputEvent::Key {
                    code,
                    pressed: false,
                },
                Control::Button(code) => InputEvent::Button {
                    code,
                    pressed: false,
                },
            })
            .collect()
    }
}
