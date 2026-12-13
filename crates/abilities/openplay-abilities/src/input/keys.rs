//! Which keys and buttons the receiver will play, and which chords it never
//! will. Key codes are Linux evdev codes. Everything not listed is refused.

use crate::input::held::HeldKeys;

pub const KEY_ESC: u32 = 1;
pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_L: u32 = 38;
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_RIGHTSHIFT: u32 = 54;
pub const KEY_LEFTALT: u32 = 56;
pub const KEY_KPDOT: u32 = 83;
pub const KEY_F1: u32 = 59;
pub const KEY_F10: u32 = 68;
pub const KEY_F11: u32 = 87;
pub const KEY_F12: u32 = 88;
pub const KEY_RIGHTCTRL: u32 = 97;
pub const KEY_SYSRQ: u32 = 99;
pub const KEY_RIGHTALT: u32 = 100;
pub const KEY_DELETE: u32 = 111;
pub const KEY_POWER: u32 = 116;
pub const KEY_LEFTMETA: u32 = 125;
pub const KEY_RIGHTMETA: u32 = 126;
pub const KEY_SLEEP: u32 = 142;
pub const KEY_WAKEUP: u32 = 143;
pub const KEY_SUSPEND: u32 = 205;
pub const KEY_RFKILL: u32 = 247;

/// Keys that are never played, alone or in a chord. The allowlist already
/// leaves them out; this list is a second, independent check.
pub const NEVER_KEYS: [u32; 6] = [
    KEY_SYSRQ,
    KEY_POWER,
    KEY_SLEEP,
    KEY_WAKEUP,
    KEY_SUSPEND,
    KEY_RFKILL,
];

/// First and last mouse button code (`BTN_LEFT` to `BTN_TASK`).
pub const BTN_FIRST: u32 = 0x110;
pub const BTN_LAST: u32 = 0x117;

/// The chord that takes control back: Ctrl+Alt+Shift+Esc, either side of each
/// modifier. Changing it changes what the indicator tells the person.
pub const TAKE_BACK_KEY: u32 = KEY_ESC;
pub const TAKE_BACK_MODIFIERS: [[u32; 2]; 3] = [
    [KEY_LEFTCTRL, KEY_RIGHTCTRL],
    [KEY_LEFTALT, KEY_RIGHTALT],
    [KEY_LEFTSHIFT, KEY_RIGHTSHIFT],
];

/// Why an event was refused. The session goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// The code does not fit a signed 32-bit number.
    OutOfRange,
    /// The code is not on the allowlist.
    NotAllowed,
    /// The press would complete a chord that is never played.
    BlockedChord,
}

fn allowed_key(code: u32) -> bool {
    matches!(code,
        1..=83 | 87 | 88 | 96..=98 | 100 | 102..=111 | 125 | 126)
        && !NEVER_KEYS.contains(&code)
}

fn any_held(held: &HeldKeys, group: &[u32]) -> bool {
    group.iter().any(|&k| held.key_held(k))
}

/// Checks a key press against the allowlist and the chord blocklist, using
/// what this session already holds.
pub fn check_key_press(code: u32, held: &HeldKeys) -> Result<(), Reject> {
    if i32::try_from(code).is_err() {
        return Err(Reject::OutOfRange);
    }
    if !allowed_key(code) {
        return Err(Reject::NotAllowed);
    }
    if chord_blocked(code, held) {
        return Err(Reject::BlockedChord);
    }
    Ok(())
}

/// True if `code`, with the modifiers in `held`, is a chord that is never
/// played: Ctrl+Alt with Delete, Backspace, keypad dot or F1..F12; Super+L.
/// Which key arrives last does not matter: the session also releases a key
/// that a later modifier turns into such a chord.
pub(crate) fn chord_blocked(code: u32, held: &HeldKeys) -> bool {
    let ctrl_alt =
        any_held(held, &TAKE_BACK_MODIFIERS[0]) && any_held(held, &TAKE_BACK_MODIFIERS[1]);
    let function_key = (KEY_F1..=KEY_F10).contains(&code) || code == KEY_F11 || code == KEY_F12;
    let ctrl_alt_key = code == KEY_DELETE || code == KEY_BACKSPACE || code == KEY_KPDOT;
    (ctrl_alt && (ctrl_alt_key || function_key))
        || (code == KEY_L && any_held(held, &[KEY_LEFTMETA, KEY_RIGHTMETA]))
}

/// True for Escape and the six modifiers of the take-back chord.
pub(crate) fn is_chord_member(code: u32) -> bool {
    code == TAKE_BACK_KEY || TAKE_BACK_MODIFIERS.iter().any(|g| g.contains(&code))
}

/// Checks a mouse button code.
pub fn check_button(code: u32) -> Result<(), Reject> {
    if i32::try_from(code).is_err() {
        return Err(Reject::OutOfRange);
    }
    if (BTN_FIRST..=BTN_LAST).contains(&code) {
        Ok(())
    } else {
        Err(Reject::NotAllowed)
    }
}

/// True if pressing `code` now completes the take-back chord, whichever of
/// its keys comes last.
pub fn is_take_back(code: u32, held: &HeldKeys) -> bool {
    let has = |g: &[u32]| any_held(held, g) || g.contains(&code);
    is_chord_member(code)
        && (held.key_held(TAKE_BACK_KEY) || code == TAKE_BACK_KEY)
        && TAKE_BACK_MODIFIERS.iter().all(|g| has(g))
}
