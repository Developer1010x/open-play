//! Room mode: a board or meeting-room screen that stays fullscreen and open
//! until an admin types the PIN, and dims its waiting page when nobody is near.
//!
//! Room mode only locks the *window*. It never accepts a sender: the Allow
//! prompt and the code in `prompt.rs` are exactly as without it.

use std::time::{Duration, Instant};

use egui::{Color32, RichText, Vec2};
use openplay_ui as theme;

use super::page::below_the_bar;
use super::ReceiverWindow;

/// Idle time after which the waiting page dims.
pub(super) const DIM_AFTER: Duration = Duration::from_secs(5 * 60);

/// Wrong PINs allowed in a row before the pad stops accepting any for a while.
const MAX_FAILURES: u32 = 5;

/// How long the pad refuses every PIN after [`MAX_FAILURES`] wrong ones.
const LOCKOUT: Duration = Duration::from_secs(60);

/// Most digits the pad takes; matches the longest valid `room_admin_pin`.
const MAX_PIN_DIGITS: usize = 12;

/// Result of typing a PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PinResult {
    Unlocked,
    Wrong,
    /// Too many wrong PINs; nothing is checked until the lockout ends.
    LockedOut,
}

/// Lock state of a window in room mode.
pub(super) struct RoomLock {
    pin: String,
    unlocked: bool,
    /// Digits typed on the PIN pad; `None` while the pad is closed.
    entry: Option<String>,
    failures: u32,
    locked_out_until: Option<Instant>,
    /// Shown under the pad after a wrong PIN or during the lockout.
    message: Option<&'static str>,
    last_activity: Instant,
    /// Enter was pressed for the pad while a question is on screen, see
    /// [`ReceiverWindow::block_answer_keys`].
    enter: bool,
}

impl RoomLock {
    /// `pin` must be non-empty; the caller refuses room mode without one.
    pub(super) fn new(pin: String, now: Instant) -> Self {
        debug_assert!(!pin.is_empty());
        Self {
            pin,
            unlocked: false,
            entry: None,
            failures: 0,
            locked_out_until: None,
            message: None,
            last_activity: now,
            enter: false,
        }
    }

    pub(super) fn is_locked(&self) -> bool {
        !self.unlocked
    }

    /// Locks again, e.g. when the admin is done or the screen went idle.
    pub(super) fn lock(&mut self) {
        self.unlocked = false;
        self.entry = None;
    }

    pub(super) fn pad_is_open(&self) -> bool {
        self.entry.is_some()
    }

    pub(super) fn open_pad(&mut self) {
        if self.entry.is_none() {
            self.entry = Some(String::new());
            self.message = None;
        }
    }

    pub(super) fn keep_enter(&mut self, enter: bool) {
        self.enter = enter && self.pad_is_open();
    }

    fn close_pad(&mut self) {
        self.entry = None;
    }

    fn type_digit(&mut self, digit: char) {
        if let Some(entry) = &mut self.entry {
            if digit.is_ascii_digit() && entry.len() < MAX_PIN_DIGITS {
                entry.push(digit);
            }
        }
    }

    fn backspace(&mut self) {
        if let Some(entry) = &mut self.entry {
            entry.pop();
        }
    }

    /// Checks the digits on the pad and clears them.
    fn submit(&mut self, now: Instant) -> PinResult {
        let attempt = self.entry.replace(String::new()).unwrap_or_default();
        self.try_unlock(&attempt, now)
    }

    /// Checks `attempt` against the PIN. After [`MAX_FAILURES`] wrong ones in a
    /// row every attempt is refused, right or wrong, for [`LOCKOUT`], so a
    /// short PIN cannot be guessed by tapping through it.
    pub(super) fn try_unlock(&mut self, attempt: &str, now: Instant) -> PinResult {
        if let Some(until) = self.locked_out_until {
            if now < until {
                self.message = Some("Too many wrong PINs. Wait a minute.");
                return PinResult::LockedOut;
            }
            self.locked_out_until = None;
            self.failures = 0;
        }
        if pin_matches(&self.pin, attempt) {
            self.unlocked = true;
            self.failures = 0;
            self.entry = None;
            self.message = None;
            return PinResult::Unlocked;
        }
        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.locked_out_until = Some(now + LOCKOUT);
            self.message = Some("Too many wrong PINs. Wait a minute.");
            return PinResult::LockedOut;
        }
        self.message = Some("Wrong PIN");
        PinResult::Wrong
    }

    /// Something happened: a touch, a key, a sender. Undims.
    pub(super) fn wake(&mut self, now: Instant) {
        self.last_activity = now;
    }

    pub(super) fn is_dimmed(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_activity) >= DIM_AFTER
    }
}

/// Compares every byte whatever the first difference, so the time taken does
/// not tell how many leading digits were right.
fn pin_matches(pin: &str, attempt: &str) -> bool {
    pin.len() == attempt.len()
        && pin
            .bytes()
            .zip(attempt.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

impl ReceiverWindow {
    /// The PIN pad, when open. Large keys, because a board has no keyboard.
    pub(super) fn room_pin_pad(&mut self, ctx: &egui::Context) {
        let Some(room) = &mut self.room else { return };
        let Some(entry) = &room.entry else { return };
        let shown = "•".repeat(entry.len());

        // A keyboard works too.
        let (digits, back, enter, cancel) = ctx.input(|i| {
            let digits: String = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<String>()
                .chars()
                .filter(char::is_ascii_digit)
                .collect();
            (
                digits,
                i.key_pressed(egui::Key::Backspace),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let mut pressed: Option<char> = None;
        let mut submit = enter | std::mem::take(&mut room.enter);
        let mut close = cancel;
        let mut back = back;

        // Over a question, which comes to the top on every frame: the admin may
        // have nothing but a finger.
        let top = below_the_bar(ctx);
        egui::Window::new("Admin PIN")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, top / 2.0])
            .show(ctx, |ui| {
                // Scrolls in a window too low for it, so that OK and Cancel
                // can always be reached.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
                let most = (ui.ctx().screen_rect().height() - top - 72.0).max(120.0);
                let area = egui::ScrollArea::vertical().max_height(most);
                area.min_scrolled_height(most).show(ui, |ui| {
                    ui.set_width(308.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Type the admin PIN to unlock this screen").size(18.0),
                        );
                        ui.label(
                            RichText::new(if shown.is_empty() { " " } else { &shown }).size(32.0),
                        );
                        if let Some(message) = room.message {
                            ui.label(RichText::new(message).color(theme::WARNING));
                        }
                    });
                    let key = Vec2::new(84.0, 64.0);
                    // In the middle, also when the text above is wider than the keys.
                    let side = (ui.available_width() - 3.0 * key.x - 16.0) / 2.0;
                    ui.horizontal(|ui| {
                        ui.add_space(side.max(0.0));
                        egui::Grid::new("room-pin-keys")
                            .spacing([8.0, 8.0])
                            .show(ui, |ui| {
                                for row in ["123", "456", "789"] {
                                    for d in row.chars() {
                                        if pad_key(ui, &d.to_string(), key) {
                                            pressed = Some(d);
                                        }
                                    }
                                    ui.end_row();
                                }
                                if pad_key(ui, "Delete", key) {
                                    back = true;
                                }
                                if pad_key(ui, "0", key) {
                                    pressed = Some('0');
                                }
                                if pad_key(ui, "OK", key) {
                                    submit = true;
                                }
                                ui.end_row();
                            });
                    });
                    ui.vertical_centered(|ui| {
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });

        for d in digits.chars().chain(pressed) {
            room.type_digit(d);
        }
        if back {
            room.backspace();
        }
        if submit {
            room.submit(Instant::now());
        }
        if close {
            room.close_pad();
        }
    }

    /// Buttons on the waiting page in room mode: open the pad while locked;
    /// Fullscreen and "Lock" while unlocked.
    pub(super) fn room_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(room) = &mut self.room else { return };
        if room.is_locked() {
            if ui
                .button(RichText::new("Admin").color(theme::MUTED))
                .clicked()
            {
                room.open_pad();
            }
        } else {
            if ui.button("Lock room mode").clicked() {
                room.lock();
            }
            self.fullscreen_button(ui);
        }
    }
}

fn pad_key(ui: &mut egui::Ui, text: &str, size: Vec2) -> bool {
    // "Delete" fits a key as wide as the others: the fonts have no sign for it.
    ui.spacing_mut().button_padding.x = 4.0;
    let points = if text.len() > 2 { 18.0 } else { 24.0 };
    let button =
        egui::Button::new(RichText::new(text).size(points).strong()).fill(Color32::from_gray(40));
    ui.add_sized(size, button).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(now: Instant) -> RoomLock {
        RoomLock::new("2468".to_string(), now)
    }

    #[test]
    fn starts_locked_and_the_right_pin_unlocks() {
        let now = Instant::now();
        let mut r = room(now);
        assert!(r.is_locked());
        assert_eq!(r.try_unlock("2468", now), PinResult::Unlocked);
        assert!(!r.is_locked());
        r.lock();
        assert!(r.is_locked());
    }

    #[test]
    fn wrong_empty_and_prefix_pins_do_not_unlock() {
        let now = Instant::now();
        let mut r = room(now);
        for bad in ["", "246", "24680", "1234", "2469"] {
            assert_eq!(r.try_unlock(bad, now), PinResult::Wrong, "{bad:?}");
            r.failures = 0;
        }
        assert!(r.is_locked());
    }

    #[test]
    fn too_many_wrong_pins_lock_out_even_the_right_one() {
        let now = Instant::now();
        let mut r = room(now);
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(r.try_unlock("0000", now), PinResult::Wrong);
        }
        assert_eq!(r.try_unlock("0000", now), PinResult::LockedOut);
        let later = now + LOCKOUT - Duration::from_secs(1);
        assert_eq!(r.try_unlock("2468", later), PinResult::LockedOut);
        assert!(r.is_locked());

        let after = now + LOCKOUT;
        assert_eq!(r.try_unlock("2468", after), PinResult::Unlocked);
    }

    #[test]
    fn a_right_pin_resets_the_failure_count() {
        let now = Instant::now();
        let mut r = room(now);
        for _ in 0..MAX_FAILURES - 1 {
            r.try_unlock("0000", now);
        }
        assert_eq!(r.try_unlock("2468", now), PinResult::Unlocked);
        r.lock();
        assert_eq!(r.try_unlock("0000", now), PinResult::Wrong);
    }

    #[test]
    fn the_pad_takes_digits_only_and_clears_after_submit() {
        let now = Instant::now();
        let mut r = room(now);
        r.type_digit('2'); // pad closed: ignored
        r.open_pad();
        for c in "2a4-6 8".chars() {
            r.type_digit(c);
        }
        assert_eq!(r.entry.as_deref(), Some("2468"));
        r.backspace();
        r.type_digit('9');
        assert_eq!(r.submit(now), PinResult::Wrong);
        assert_eq!(r.entry.as_deref(), Some(""));
        for c in "2468".chars() {
            r.type_digit(c);
        }
        assert_eq!(r.submit(now), PinResult::Unlocked);
        assert!(r.entry.is_none(), "the pad closes once unlocked");
    }

    #[test]
    fn the_pad_stops_at_the_longest_pin() {
        let mut r = room(Instant::now());
        r.open_pad();
        for _ in 0..MAX_PIN_DIGITS + 5 {
            r.type_digit('1');
        }
        assert_eq!(r.entry.as_ref().map(String::len), Some(MAX_PIN_DIGITS));
    }

    #[test]
    fn dims_after_idle_and_wakes_on_activity() {
        let start = Instant::now();
        let mut r = room(start);
        assert!(!r.is_dimmed(start));
        assert!(!r.is_dimmed(start + DIM_AFTER - Duration::from_secs(1)));
        assert!(r.is_dimmed(start + DIM_AFTER));

        let touch = start + DIM_AFTER + Duration::from_secs(10);
        r.wake(touch);
        assert!(!r.is_dimmed(touch));
        assert!(r.is_dimmed(touch + DIM_AFTER));
    }

    #[test]
    fn pin_comparison() {
        assert!(pin_matches("2468", "2468"));
        assert!(!pin_matches("2468", "246"));
        assert!(!pin_matches("2468", "2469"));
        assert!(!pin_matches("2468", ""));
    }
}
