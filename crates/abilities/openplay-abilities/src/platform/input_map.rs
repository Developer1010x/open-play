//! Touch control on macOS and Windows: the parts that make no system call.
//!
//! Where the pointer goes, which button and key of this system an event
//! names, and what is never played. `macos.rs` and `windows.rs` post what
//! these functions answer and decide nothing themselves, so the tests here
//! run on every system, a headless one included.
//!
//! Every value comes from another device. `input::InputHost` has already
//! checked it (rate, allowed keys and buttons, size of a step); this file
//! checks again what it uses: a step that is not a number moves nothing, a
//! step is cut to the host's own limit, the pointer stays on the screen, and
//! a key or button that is not in a table here is not played.
//!
//! Key codes are Linux evdev codes, as everywhere in `input`.

use crate::input::BTN_FIRST;

/// `delta` cut to `limit` each way. Not a number: no step.
pub(crate) fn step(delta: f64, limit: f64) -> f64 {
    if delta.is_finite() {
        delta.clamp(-limit, limit)
    } else {
        0.0
    }
}

/// The part of a pixel that was asked for and not yet played: the systems
/// take whole pixels, and a slow finger sends less than one at a time.
#[derive(Default)]
pub(crate) struct Rest(f64);

impl Rest {
    /// Adds `delta` (cut to `limit`) and takes the whole pixels out.
    pub(crate) fn take(&mut self, delta: f64, limit: f64) -> i32 {
        let sum = self.0 + step(delta, limit);
        let whole = sum.trunc();
        self.0 = sum - whole;
        // |sum| < limit + 1, and the limits are far inside an i32.
        whole as i32
    }
}

/// The three buttons both systems have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    Left,
    Right,
    Middle,
}

/// `BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE`. The host lets five more through
/// (`BTN_SIDE` to `BTN_TASK`); they are not played here.
pub(crate) fn button(code: u32) -> Option<Button> {
    match code.checked_sub(BTN_FIRST)? {
        0 => Some(Button::Left),
        1 => Some(Button::Right),
        2 => Some(Button::Middle),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// macOS

/// The one screen the pointer is kept on, in the system's own units.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Screen {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

#[cfg(any(target_os = "macos", test))]
impl Screen {
    /// `None` for a screen with no size, or one that is not a number.
    pub(crate) fn new(left: f64, top: f64, width: f64, height: f64) -> Option<Self> {
        let real = [left, top, width, height].iter().all(|v| v.is_finite());
        (real && width >= 1.0 && height >= 1.0).then_some(Self {
            left,
            top,
            width,
            height,
        })
    }

    /// The point of this screen nearest to `at`.
    pub(crate) fn clamp(&self, at: (f64, f64)) -> (f64, f64) {
        let axis = |v: f64, start: f64, size: f64| {
            if v.is_finite() {
                v.clamp(start, start + size - 1.0)
            } else {
                start
            }
        };
        (
            axis(at.0, self.left, self.width),
            axis(at.1, self.top, self.height),
        )
    }

    /// Where the pointer is after a step of `dx`, `dy` from `from`: never
    /// further than `limit` each way, never off this screen.
    pub(crate) fn moved(&self, from: (f64, f64), dx: f64, dy: f64, limit: f64) -> (f64, f64) {
        self.clamp((from.0 + step(dx, limit), from.1 + step(dy, limit)))
    }
}

/// The macOS virtual key (`kVK_*` in HIToolbox's `Events.h`) at the place of
/// an evdev key. By place, not by meaning: Ctrl is Control, Alt is Option and
/// the Super key is Command. Scroll Lock and Insert have no key on a Mac.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_key(code: u32) -> Option<u16> {
    /// evdev 1 (Esc) to 58 (Caps Lock).
    const MAIN: [u16; 58] = [
        0x35, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19, 0x1D, 0x1B, 0x18, 0x33, 0x30,
        0x0C, 0x0D, 0x0E, 0x0F, 0x11, 0x10, 0x20, 0x22, 0x1F, 0x23, 0x21, 0x1E, 0x24, 0x3B, 0x00,
        0x01, 0x02, 0x03, 0x05, 0x04, 0x26, 0x28, 0x25, 0x29, 0x27, 0x32, 0x38, 0x2A, 0x06, 0x07,
        0x08, 0x09, 0x0B, 0x2D, 0x2E, 0x2B, 0x2F, 0x2C, 0x3C, 0x43, 0x3A, 0x31, 0x39,
    ];
    /// evdev 59 (F1) to 68 (F10).
    const F1_TO_F10: [u16; 10] = [0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D];
    /// evdev 71 (keypad 7) to 83 (keypad dot).
    const KEYPAD: [u16; 13] = [
        0x59, 0x5B, 0x5C, 0x4E, 0x56, 0x57, 0x58, 0x45, 0x53, 0x54, 0x55, 0x52, 0x41,
    ];
    Some(match code {
        1..=58 => MAIN[(code - 1) as usize],
        59..=68 => F1_TO_F10[(code - 59) as usize],
        // Num Lock: a Mac keyboard has Clear there.
        69 => 0x47,
        71..=83 => KEYPAD[(code - 71) as usize],
        87 => 0x67,  // F11
        88 => 0x6F,  // F12
        96 => 0x4C,  // keypad Enter
        97 => 0x3E,  // right Control
        98 => 0x4B,  // keypad /
        100 => 0x3D, // right Option
        102 => 0x73, // Home
        103 => 0x7E, // Up
        104 => 0x74, // Page Up
        105 => 0x7B, // Left
        106 => 0x7C, // Right
        107 => 0x77, // End
        108 => 0x7D, // Down
        109 => 0x79, // Page Down
        111 => 0x75, // forward Delete
        125 => 0x37, // Command
        126 => 0x36, // right Command
        _ => return None,
    })
}

/// Which of the four macOS modifiers are down.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Mods {
    pub(crate) shift: bool,
    pub(crate) control: bool,
    pub(crate) option: bool,
    pub(crate) command: bool,
}

#[cfg(any(target_os = "macos", test))]
impl Mods {
    /// From the evdev codes of the keys this session holds down.
    pub(crate) fn of(held: impl IntoIterator<Item = u32>) -> Self {
        let mut mods = Self::default();
        for code in held {
            match code {
                42 | 54 => mods.shift = true,
                29 | 97 => mods.control = true,
                56 | 100 => mods.option = true,
                125 | 126 => mods.command = true,
                _ => {}
            }
        }
        mods
    }
}

/// Chords of macOS that are never played, beside the host's own list
/// (`input/keys.rs`), which is about a Linux desktop: Command+Q with Control
/// (lock the screen) or with Shift (log out), and Command+Option+Esc (the
/// Force Quit window, which can end OpenPlay and its Stop button).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_chord_blocked(code: u32, mods: Mods) -> bool {
    const KEY_ESC: u32 = 1;
    const KEY_Q: u32 = 16;
    mods.command
        && ((code == KEY_Q && (mods.control || mods.shift)) || (code == KEY_ESC && mods.option))
}

/// The last press of a mouse button, for the click number macOS wants on
/// every press: programs there take a double click from that number, not
/// from the time between two presses.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Click {
    pub(crate) button: Button,
    pub(crate) at_ms: u64,
    pub(crate) at: (f64, f64),
    pub(crate) count: i64,
}

/// Two presses this close in time are one double click (the default of macOS).
#[cfg(any(target_os = "macos", test))]
const DOUBLE_CLICK_MS: u64 = 500;
/// And this close in place, each way.
#[cfg(any(target_os = "macos", test))]
const DOUBLE_CLICK_SLOP: f64 = 4.0;

/// The click number of a press of `button` at `at`, `now_ms` on the same
/// clock as `last`: 1, 2 for a double click, 3 for a triple, never more.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn click_count(
    last: Option<&Click>,
    button: Button,
    now_ms: u64,
    at: (f64, f64),
) -> i64 {
    match last {
        Some(last)
            if last.button == button
                && now_ms.saturating_sub(last.at_ms) <= DOUBLE_CLICK_MS
                && (at.0 - last.at.0).abs() <= DOUBLE_CLICK_SLOP
                && (at.1 - last.at.1).abs() <= DOUBLE_CLICK_SLOP =>
        {
            last.count.saturating_add(1).clamp(1, 3)
        }
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// Windows

/// The pixel `step` away from `from` on a screen `size` pixels long, kept on
/// that screen. A pointer that is on another screen comes back to this one.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn moved_pixel(from: i32, step: i32, size: i32) -> i32 {
    from.saturating_add(step).clamp(0, size.max(1) - 1)
}

/// `pixel` of a screen `size` pixels long as `SendInput` wants an absolute
/// place: 0 to 65535 across the primary screen. The middle of the pixel is
/// named, so that rounding on the way back gives the same pixel.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn absolute(pixel: i32, size: i32) -> i32 {
    let size = i64::from(size.max(1));
    let pixel = i64::from(pixel).clamp(0, size - 1);
    // At most 65535 after the cut, so it is an i32.
    ((pixel * 65536 + 32768) / size).min(65535) as i32
}

/// The scan code of an evdev key (PC keyboard set 1), and whether it is one
/// of the "extended" keys that are sent with the `E0` mark. evdev took its
/// numbers for the main block from that set, so 1 to 88 are the same number.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn scan_code(code: u32) -> Option<(u16, bool)> {
    let extended = |scan: u16| Some((scan, true));
    match code {
        // 84 to 86 are not keys the host plays.
        1..=83 | 87 | 88 => Some((code as u16, false)),
        96 => extended(0x1C),  // keypad Enter
        97 => extended(0x1D),  // right Ctrl
        98 => extended(0x35),  // keypad /
        100 => extended(0x38), // right Alt
        102 => extended(0x47), // Home
        103 => extended(0x48), // Up
        104 => extended(0x49), // Page Up
        105 => extended(0x4B), // Left
        106 => extended(0x4D), // Right
        107 => extended(0x4F), // End
        108 => extended(0x50), // Down
        109 => extended(0x51), // Page Down
        110 => extended(0x52), // Insert
        111 => extended(0x53), // Delete
        125 => extended(0x5B), // left Windows key
        126 => extended(0x5C), // right Windows key
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{
        check_button, check_key_press, HeldKeys, BTN_LAST, MAX_MOTION_PER_TICK,
        MAX_SCROLL_PER_EVENT, NEVER_KEYS,
    };

    /// Every code the host lets through as a key press.
    fn host_keys() -> Vec<u32> {
        (0..=0x2ff)
            .filter(|&code| check_key_press(code, &HeldKeys::default()).is_ok())
            .collect()
    }

    #[test]
    fn a_step_that_is_not_a_number_moves_nothing() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(step(bad, MAX_MOTION_PER_TICK), 0.0);
            assert_eq!(Rest::default().take(bad, MAX_SCROLL_PER_EVENT), 0);
        }
        assert_eq!(step(1e300, MAX_MOTION_PER_TICK), MAX_MOTION_PER_TICK);
        assert_eq!(step(-1e300, MAX_MOTION_PER_TICK), -MAX_MOTION_PER_TICK);
        assert_eq!(step(3.5, MAX_MOTION_PER_TICK), 3.5);
    }

    #[test]
    fn parts_of_a_pixel_add_up_and_are_never_played_twice() {
        let mut rest = Rest::default();
        let played: i32 = (0..64).map(|_| rest.take(0.25, 100.0)).sum();
        assert_eq!(played, 16);
        let mut rest = Rest::default();
        let played: i32 = (0..64).map(|_| rest.take(-0.25, 100.0)).sum();
        assert_eq!(played, -16);
        // One step is never more than the limit, whatever was asked.
        assert_eq!(Rest::default().take(1e12, 100.0), 100);
        assert_eq!(Rest::default().take(-1e12, 100.0), -100);
    }

    #[test]
    fn only_left_right_and_middle_are_buttons() {
        assert_eq!(button(0x110), Some(Button::Left));
        assert_eq!(button(0x111), Some(Button::Right));
        assert_eq!(button(0x112), Some(Button::Middle));
        for code in (0..0x400).chain([u32::MAX, u32::MAX - 0x110]) {
            if button(code).is_some() {
                assert!((0x110..=0x112).contains(&code), "{code:#x}");
                // Nothing is a button here that the host refuses.
                assert!(check_button(code).is_ok());
            }
        }
        assert_eq!(button(BTN_LAST), None);
    }

    #[test]
    fn the_pointer_never_leaves_the_screen() {
        let screen = Screen::new(0.0, 0.0, 1440.0, 900.0).unwrap();
        let limit = MAX_MOTION_PER_TICK;
        assert_eq!(screen.moved((10.0, 10.0), 5.5, -2.0, limit), (15.5, 8.0));
        assert_eq!(
            screen.moved((10.0, 10.0), -500.0, -500.0, limit),
            (0.0, 0.0)
        );
        assert_eq!(
            screen.moved((1400.0, 880.0), 500.0, 500.0, limit),
            (1439.0, 899.0)
        );
        // A step is cut to the limit before it is added.
        assert_eq!(screen.moved((0.0, 0.0), 1e9, 0.0, limit), (limit, 0.0));
        // Not a number: the pointer stays, or comes back to the screen.
        assert_eq!(
            screen.moved((7.0, 7.0), f64::NAN, f64::INFINITY, limit),
            (7.0, 7.0)
        );
        assert_eq!(screen.clamp((f64::NAN, -1e300)), (0.0, 0.0));
        // A pointer on another screen comes back to this one.
        assert_eq!(screen.clamp((-300.0, 2000.0)), (0.0, 899.0));
        // A screen that does not start at zero.
        let second = Screen::new(-1920.0, 100.0, 1920.0, 1080.0).unwrap();
        assert_eq!(second.clamp((0.0, 0.0)), (-1.0, 100.0));
    }

    #[test]
    fn a_screen_without_a_size_is_no_screen() {
        assert!(Screen::new(0.0, 0.0, 0.0, 900.0).is_none());
        assert!(Screen::new(0.0, 0.0, 1440.0, -1.0).is_none());
        assert!(Screen::new(0.0, f64::NAN, 1440.0, 900.0).is_none());
        assert!(Screen::new(0.0, 0.0, f64::INFINITY, 900.0).is_none());
    }

    #[test]
    fn every_mac_key_is_one_the_host_allows_and_none_is_used_twice() {
        let allowed = host_keys();
        let mut seen = std::collections::BTreeMap::new();
        for code in 0..=0x2ff {
            let Some(key) = mac_key(code) else { continue };
            assert!(
                allowed.contains(&code),
                "{code} is not a key the host plays"
            );
            assert!(key <= 0x7E, "{code}");
            if let Some(other) = seen.insert(key, code) {
                panic!("{code} and {other} are the same key");
            }
        }
        for never in NEVER_KEYS {
            assert_eq!(mac_key(never), None);
        }
        assert_eq!(mac_key(u32::MAX), None);
        // The host's keys that a Mac has no key for: Scroll Lock and Insert.
        let missing: Vec<u32> = allowed
            .into_iter()
            .filter(|&c| mac_key(c).is_none())
            .collect();
        assert_eq!(missing, [70, 110]);
    }

    /// A few keys by name, against `Events.h`: a table typed in whole could
    /// be shifted by one and still pass the test above.
    #[test]
    fn mac_keys_by_name() {
        for (evdev, mac) in [
            (1, 0x35),   // Esc
            (16, 0x0C),  // Q
            (28, 0x24),  // Return
            (30, 0x00),  // A
            (44, 0x06),  // Z
            (50, 0x2E),  // M
            (57, 0x31),  // Space
            (58, 0x39),  // Caps Lock
            (59, 0x7A),  // F1
            (68, 0x6D),  // F10
            (71, 0x59),  // keypad 7
            (83, 0x41),  // keypad dot
            (103, 0x7E), // Up
            (125, 0x37), // Command
        ] {
            assert_eq!(mac_key(evdev), Some(mac), "{evdev}");
        }
    }

    #[test]
    fn mac_modifiers_come_from_either_side() {
        assert_eq!(Mods::of([]), Mods::default());
        assert_eq!(Mods::of([30, 16]), Mods::default());
        for (code, mods) in [
            (
                42,
                Mods {
                    shift: true,
                    ..Mods::default()
                },
            ),
            (
                54,
                Mods {
                    shift: true,
                    ..Mods::default()
                },
            ),
            (
                29,
                Mods {
                    control: true,
                    ..Mods::default()
                },
            ),
            (
                97,
                Mods {
                    control: true,
                    ..Mods::default()
                },
            ),
            (
                56,
                Mods {
                    option: true,
                    ..Mods::default()
                },
            ),
            (
                100,
                Mods {
                    option: true,
                    ..Mods::default()
                },
            ),
            (
                125,
                Mods {
                    command: true,
                    ..Mods::default()
                },
            ),
            (
                126,
                Mods {
                    command: true,
                    ..Mods::default()
                },
            ),
        ] {
            assert_eq!(Mods::of([code]), mods, "{code}");
        }
    }

    #[test]
    fn lock_log_out_and_force_quit_are_never_played_on_a_mac() {
        let (q, esc) = (16, 1);
        assert!(mac_chord_blocked(q, Mods::of([125, 29])));
        assert!(mac_chord_blocked(q, Mods::of([126, 97])));
        assert!(mac_chord_blocked(q, Mods::of([125, 42])));
        assert!(mac_chord_blocked(q, Mods::of([125, 54, 56])));
        assert!(mac_chord_blocked(esc, Mods::of([125, 56])));
        assert!(mac_chord_blocked(esc, Mods::of([126, 100, 42])));
        // Quit, and the keys alone, are ordinary.
        assert!(!mac_chord_blocked(q, Mods::of([125])));
        assert!(!mac_chord_blocked(q, Mods::of([29, 42])));
        assert!(!mac_chord_blocked(esc, Mods::of([125])));
        assert!(!mac_chord_blocked(esc, Mods::of([56])));
        assert!(!mac_chord_blocked(30, Mods::of([125, 29, 42, 56])));
    }

    #[test]
    fn a_double_click_needs_the_same_button_time_and_place() {
        let first = Click {
            button: Button::Left,
            at_ms: 1_000,
            at: (100.0, 100.0),
            count: 1,
        };
        assert_eq!(click_count(None, Button::Left, 0, (0.0, 0.0)), 1);
        let at = (102.0, 99.0);
        assert_eq!(click_count(Some(&first), Button::Left, 1_300, at), 2);
        assert_eq!(click_count(Some(&first), Button::Right, 1_300, at), 1);
        assert_eq!(click_count(Some(&first), Button::Left, 1_501, at), 1);
        assert_eq!(
            click_count(Some(&first), Button::Left, 1_300, (105.0, 100.0)),
            1
        );
        // A clock that went back is not a reason for more clicks than three.
        let third = Click { count: 3, ..first };
        assert_eq!(click_count(Some(&third), Button::Left, 0, at), 3);
        let wild = Click {
            count: i64::MAX,
            ..first
        };
        assert_eq!(click_count(Some(&wild), Button::Left, 1_000, at), 3);
        assert_eq!(
            click_count(Some(&first), Button::Left, 1_300, (f64::NAN, 99.0)),
            1
        );
    }

    #[test]
    fn a_windows_pixel_stays_on_the_primary_screen() {
        assert_eq!(moved_pixel(100, 20, 1920), 120);
        assert_eq!(moved_pixel(100, -500, 1920), 0);
        assert_eq!(moved_pixel(1900, 500, 1920), 1919);
        // A pointer on a screen to the left or the right comes back.
        assert_eq!(moved_pixel(-800, 0, 1920), 0);
        assert_eq!(moved_pixel(5000, 0, 1920), 1919);
        assert_eq!(moved_pixel(i32::MAX, i32::MAX, 1920), 1919);
        assert_eq!(moved_pixel(i32::MIN, i32::MIN, 1920), 0);
        // A screen with no size has one pixel.
        assert_eq!(moved_pixel(50, 50, 0), 0);
        assert_eq!(moved_pixel(50, 50, -7), 0);
    }

    #[test]
    fn an_absolute_place_is_in_range_in_order_and_names_its_own_pixel() {
        for size in [1, 2, 640, 1366, 1920, 2560, 3840, 7680, 65536, 100_000] {
            let mut last = -1;
            for pixel in (0..size).step_by((size as usize / 997).max(1)) {
                let place = absolute(pixel, size);
                assert!((0..=65535).contains(&place), "{pixel} of {size}");
                assert!(place >= last, "{pixel} of {size}");
                last = place;
                if size <= 32768 {
                    // The way back, rounding down.
                    let back = i64::from(place) * i64::from(size) / 65536;
                    assert_eq!(back, i64::from(pixel), "{pixel} of {size}");
                }
            }
            assert_eq!(absolute(-5, size), absolute(0, size));
            assert_eq!(absolute(size + 5, size), absolute(size - 1, size));
            assert_eq!(absolute(i32::MAX, size), absolute(size - 1, size));
        }
        assert_eq!(absolute(10, 0), 32768);
        assert_eq!(absolute(10, i32::MIN), 32768);
    }

    #[test]
    fn every_scan_code_is_a_key_the_host_allows_and_none_is_used_twice() {
        let allowed = host_keys();
        let mut seen = std::collections::BTreeSet::new();
        for code in 0..=0x2ff {
            let Some((scan, extended)) = scan_code(code) else {
                continue;
            };
            assert!(
                allowed.contains(&code),
                "{code} is not a key the host plays"
            );
            assert!((1..=0x5C).contains(&scan), "{code}");
            assert!(seen.insert((scan, extended)), "{code} is used twice");
        }
        for never in NEVER_KEYS {
            assert_eq!(scan_code(never), None);
        }
        assert_eq!(scan_code(u32::MAX), None);
        // Every key the host plays has a scan code.
        assert!(allowed.iter().all(|&c| scan_code(c).is_some()));
        assert_eq!(scan_code(1), Some((0x01, false))); // Esc
        assert_eq!(scan_code(28), Some((0x1C, false))); // Enter
        assert_eq!(scan_code(96), Some((0x1C, true))); // keypad Enter
        assert_eq!(scan_code(29), Some((0x1D, false))); // left Ctrl
        assert_eq!(scan_code(97), Some((0x1D, true))); // right Ctrl
        assert_eq!(scan_code(105), Some((0x4B, true))); // Left
        assert_eq!(scan_code(125), Some((0x5B, true))); // left Windows key
    }
}
