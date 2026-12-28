//! Touch control and Shared Keyboard and Mouse on the wire: the messages on
//! the `input` data channel (#199).
//!
//! The device that asked for [`Ability::Input`](crate::Ability::Input) opens
//! the channel after the grant and is the only one that writes to it. Every
//! data channel message is exactly one of these, big-endian, with an exact
//! length:
//!
//! | kind | bytes | message |
//! |---|---|---|
//! | `0x01` | 4 | key: code `u16`, then `0` released or `1` pressed |
//! | `0x02` | 4 | button: code `u16`, then `0` or `1` |
//! | `0x03` | 5 | pointer motion: `dx`, `dy` as `i16` in 1/64 pixel |
//! | `0x04` | 5 | scroll: `dx`, `dy` as `i16` in 1/64 pixel |
//! | `0x05` | 1 | heartbeat |
//! | `0x06` | 1 | release everything held |
//!
//! Decisions, each the simplest safe one:
//!
//! - **No floats on the wire.** A delta is a whole number of 1/64 pixel, so a
//!   NaN or an infinity cannot be sent at all, and the largest value
//!   (±511.98) covers [`MAX_MOTION_PER_EVENT`]. The sender clamps to the
//!   host's per-event limit first and rounds half away from zero, the same way
//!   in Rust and Kotlin (`fixtures/input/wire.json`).
//! - **The scroll unit** is the pointer's: logical pixels of smooth scrolling,
//!   with the sign of the fingers' motion (`dy > 0`: the fingers moved down).
//!   Whether that scrolls the page up or down ("natural scrolling") is the
//!   host's setting, applied by its injector, never the sender's. Clamped to
//!   [`MAX_SCROLL_PER_EVENT`].
//! - **The heartbeat interval** is [`HEARTBEAT_INTERVAL_MS`], 2 s: one fifth
//!   of the host's 10 s silence limit (`InputConfig::watchdog_end_ms`), so
//!   four heartbeats in a row can be late before the session ends. It does
//!   not keep a key down: held keys still need a real event every 2 s
//!   (`watchdog_release_ms`), and a heartbeat is not one.
//! - **Codes are `u16`.** Every key and button the host plays is below
//!   `0x118`; a wider field would only carry codes it refuses.
//! - **No version byte; the format is frozen.** A peer that reads a kind it
//!   does not know closes the channel, so no kind is ever added: an
//!   incompatible change is a new ability name (for example `input2`), which
//!   an old build refuses as unsupported (`docs/architecture.md`).
//!
//! Anything else (an unknown kind, a wrong length, a flag other than 0 or 1,
//! heartbeats faster than [`MAX_CONTROL_PER_WINDOW`] a second) is not this
//! protocol: [`InputReader::read`] says so and the caller closes the channel
//! and ends the session as a protocol violation. Rate limits on events are the
//! session's own ([`crate::input::InputSession`]); this file only reads.
//!
//! Nothing here logs, and no error carries a code or a delta.

use thiserror::Error;

use crate::input::limits::{Millis, MAX_MOTION_PER_EVENT, MAX_SCROLL_PER_EVENT, WINDOW_MS};
use crate::input::{InboundInput, OutboundInput};
use crate::platform::InputEvent;

/// The label of the data channel input travels on: the wire name of the
/// Input ability.
pub const INPUT_CHANNEL_LABEL: &str = "input";
/// How often the sender sends a heartbeat while it holds the grant.
pub const HEARTBEAT_INTERVAL_MS: u64 = 2_000;
/// Wire units in one pixel of motion or scroll.
pub const UNITS_PER_PIXEL: f64 = 64.0;
/// The longest message on the channel.
pub const MAX_INPUT_MESSAGE_BYTES: usize = 5;
/// Heartbeats and release-alls accepted per [`WINDOW_MS`]. An honest sender
/// sends one heartbeat every two seconds and a release-all now and then.
pub const MAX_CONTROL_PER_WINDOW: u32 = 8;

const KEY: u8 = 0x01;
const BUTTON: u8 = 0x02;
const MOTION: u8 = 0x03;
const SCROLL: u8 = 0x04;
const HEARTBEAT: u8 = 0x05;
const RELEASE_ALL: u8 = 0x06;

/// One message from the sender, read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputMessage {
    /// An event to hand to `InputHost::handle_event`.
    Event(InboundInput),
    /// The sender is alive (`InputHost::heartbeat`).
    Heartbeat,
    /// The sender stopped sending: release everything held now
    /// (`InputHost::release_all`). The session goes on.
    ReleaseAll,
}

/// Why a message is not this protocol. Close the channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InputWireError {
    #[error("the message is empty")]
    Empty,
    #[error("the message kind is unknown")]
    UnknownKind,
    #[error("the message has the wrong length")]
    BadLength,
    #[error("the pressed flag is neither 0 nor 1")]
    BadFlag,
    #[error("too many heartbeats")]
    TooManyControl,
}

/// Why an event cannot be put on the wire. The sender drops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum EncodeError {
    #[error("the code does not fit the wire")]
    CodeTooLarge,
    #[error("the delta is not a finite number")]
    NotFinite,
}

/// `v` in wire units: clamped to `max` pixels, rounded half away from zero.
fn to_units(v: f64, max: f64) -> Result<i16, EncodeError> {
    if !v.is_finite() {
        return Err(EncodeError::NotFinite);
    }
    let c = v.clamp(-max, max);
    let q = (c.abs() * UNITS_PER_PIXEL + 0.5).floor();
    // |q| <= 500 * 64 + 1 = 32001: always an i16.
    let q = q as i16;
    Ok(if c < 0.0 { -q } else { q })
}

fn code_of(code: u32) -> Result<[u8; 2], EncodeError> {
    u16::try_from(code)
        .map(u16::to_be_bytes)
        .map_err(|_| EncodeError::CodeTooLarge)
}

fn pair(kind: u8, dx: i16, dy: i16) -> Vec<u8> {
    let (x, y) = (dx.to_be_bytes(), dy.to_be_bytes());
    vec![kind, x[0], x[1], y[0], y[1]]
}

/// The message for one captured event.
pub fn encode_event(event: &OutboundInput) -> Result<Vec<u8>, EncodeError> {
    Ok(match event.event() {
        InputEvent::Key { code, pressed } => {
            let c = code_of(code)?;
            vec![KEY, c[0], c[1], u8::from(pressed)]
        }
        InputEvent::Button { code, pressed } => {
            let c = code_of(code)?;
            vec![BUTTON, c[0], c[1], u8::from(pressed)]
        }
        InputEvent::PointerMotion { dx, dy } => pair(
            MOTION,
            to_units(dx, MAX_MOTION_PER_EVENT)?,
            to_units(dy, MAX_MOTION_PER_EVENT)?,
        ),
        InputEvent::Scroll { dx, dy } => pair(
            SCROLL,
            to_units(dx, MAX_SCROLL_PER_EVENT)?,
            to_units(dy, MAX_SCROLL_PER_EVENT)?,
        ),
    })
}

/// The heartbeat message.
pub fn encode_heartbeat() -> Vec<u8> {
    vec![HEARTBEAT]
}

/// The release-everything message.
pub fn encode_release_all() -> Vec<u8> {
    vec![RELEASE_ALL]
}

/// The receiving end of one `input` channel. One per channel; it counts
/// heartbeats in fixed windows on the caller's clock.
pub struct InputReader {
    window_start: Millis,
    control: u32,
}

impl std::fmt::Debug for InputReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InputReader { .. }")
    }
}

impl InputReader {
    /// Starts the rate window at `now`.
    pub fn new(now: Millis) -> Self {
        Self {
            window_start: now,
            control: 0,
        }
    }

    /// Reads one message. An error means: close the channel.
    pub fn read(&mut self, message: &[u8], now: Millis) -> Result<InputMessage, InputWireError> {
        let Some(&kind) = message.first() else {
            return Err(InputWireError::Empty);
        };
        let want = match kind {
            KEY | BUTTON => 4,
            MOTION | SCROLL => 5,
            HEARTBEAT | RELEASE_ALL => 1,
            _ => return Err(InputWireError::UnknownKind),
        };
        if message.len() != want {
            return Err(InputWireError::BadLength);
        }
        let event = match kind {
            KEY | BUTTON => {
                let code = u32::from(u16::from_be_bytes([message[1], message[2]]));
                let pressed = match message[3] {
                    0 => false,
                    1 => true,
                    _ => return Err(InputWireError::BadFlag),
                };
                if kind == KEY {
                    InputEvent::Key { code, pressed }
                } else {
                    InputEvent::Button { code, pressed }
                }
            }
            MOTION | SCROLL => {
                let dx = f64::from(i16::from_be_bytes([message[1], message[2]])) / UNITS_PER_PIXEL;
                let dy = f64::from(i16::from_be_bytes([message[3], message[4]])) / UNITS_PER_PIXEL;
                if kind == MOTION {
                    InputEvent::PointerMotion { dx, dy }
                } else {
                    InputEvent::Scroll { dx, dy }
                }
            }
            _ => {
                if now.since(self.window_start) >= WINDOW_MS {
                    self.window_start = now;
                    self.control = 0;
                }
                self.control = self.control.saturating_add(1);
                if self.control > MAX_CONTROL_PER_WINDOW {
                    return Err(InputWireError::TooManyControl);
                }
                return Ok(if kind == HEARTBEAT {
                    InputMessage::Heartbeat
                } else {
                    InputMessage::ReleaseAll
                });
            }
        };
        Ok(InputMessage::Event(InboundInput::untrusted(event)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(event: InputEvent) -> OutboundInput {
        OutboundInput::new(event)
    }

    fn read_one(message: &[u8]) -> Result<InputMessage, InputWireError> {
        InputReader::new(Millis(0)).read(message, Millis(0))
    }

    fn event_of(m: InputMessage) -> InputEvent {
        match m {
            InputMessage::Event(e) => e.into_inner(),
            _ => panic!("not an event"),
        }
    }

    /// The shape of each message is fixed here, so a change is a decision.
    #[test]
    fn the_wire_shape_is_fixed() {
        let key = InputEvent::Key {
            code: 30,
            pressed: true,
        };
        assert_eq!(encode_event(&out(key)).unwrap(), [0x01, 0, 30, 1]);
        let button = InputEvent::Button {
            code: 0x110,
            pressed: false,
        };
        assert_eq!(encode_event(&out(button)).unwrap(), [0x02, 0x01, 0x10, 0]);
        let motion = InputEvent::PointerMotion { dx: 1.0, dy: -0.5 };
        assert_eq!(
            encode_event(&out(motion)).unwrap(),
            [0x03, 0, 64, 0xff, 0xe0]
        );
        let scroll = InputEvent::Scroll { dx: 0.0, dy: 2.0 };
        assert_eq!(encode_event(&out(scroll)).unwrap(), [0x04, 0, 0, 0, 128]);
        assert_eq!(encode_heartbeat(), [0x05]);
        assert_eq!(encode_release_all(), [0x06]);
    }

    #[test]
    fn every_event_survives_the_trip() {
        let events = [
            InputEvent::Key {
                code: 1,
                pressed: true,
            },
            InputEvent::Key {
                code: 0xffff,
                pressed: false,
            },
            InputEvent::Button {
                code: 0x117,
                pressed: true,
            },
            InputEvent::PointerMotion {
                dx: -500.0,
                dy: 500.0,
            },
            InputEvent::PointerMotion {
                dx: 0.015625,
                dy: -3.25,
            },
            InputEvent::Scroll {
                dx: -100.0,
                dy: 100.0,
            },
        ];
        for e in events {
            let bytes = encode_event(&out(e)).unwrap();
            assert!(bytes.len() <= MAX_INPUT_MESSAGE_BYTES);
            assert_eq!(event_of(read_one(&bytes).unwrap()), e);
        }
    }

    #[test]
    fn deltas_are_clamped_and_rounded_half_away_from_zero() {
        let units = |v, max| to_units(v, max).unwrap();
        assert_eq!(units(1e9, MAX_MOTION_PER_EVENT), 32000);
        assert_eq!(units(-1e9, MAX_MOTION_PER_EVENT), -32000);
        assert_eq!(units(1e9, MAX_SCROLL_PER_EVENT), 6400);
        assert_eq!(units(0.5 / 64.0, 500.0), 1);
        assert_eq!(units(-0.5 / 64.0, 500.0), -1);
        assert_eq!(units(0.49 / 64.0, 500.0), 0);
        assert_eq!(units(-0.0, 500.0), 0);
        assert_eq!(to_units(f64::NAN, 500.0), Err(EncodeError::NotFinite));
        assert_eq!(to_units(f64::INFINITY, 500.0), Err(EncodeError::NotFinite));
        let wide = InputEvent::Key {
            code: 0x1_0000,
            pressed: true,
        };
        assert_eq!(encode_event(&out(wide)), Err(EncodeError::CodeTooLarge));
    }

    /// No byte string reads as a non-finite delta or a code above `u16`.
    #[test]
    fn hostile_messages_close_the_channel_and_nothing_reads_as_nan() {
        let bad: [(&[u8], InputWireError); 10] = [
            (&[], InputWireError::Empty),
            (&[0x00], InputWireError::UnknownKind),
            (&[0x07], InputWireError::UnknownKind),
            (&[0xff, 0, 0, 0, 0], InputWireError::UnknownKind),
            (&[0x01, 0, 30], InputWireError::BadLength),
            (&[0x01, 0, 30, 1, 0], InputWireError::BadLength),
            (&[0x01, 0, 30, 2], InputWireError::BadFlag),
            (&[0x02, 1, 0x10, 0xff], InputWireError::BadFlag),
            (&[0x03, 0, 0, 0], InputWireError::BadLength),
            (&[0x05, 0], InputWireError::BadLength),
        ];
        for (n, (message, error)) in bad.into_iter().enumerate() {
            assert_eq!(read_one(message), Err(error), "case {n}");
        }
        for x in [i16::MIN, -1, 0, 1, i16::MAX] {
            let b = x.to_be_bytes();
            for kind in [0x03, 0x04] {
                match event_of(read_one(&[kind, b[0], b[1], b[0], b[1]]).unwrap()) {
                    InputEvent::PointerMotion { dx, dy } | InputEvent::Scroll { dx, dy } => {
                        assert!(dx.is_finite() && dy.is_finite());
                        assert!(dx.abs() <= 512.0);
                    }
                    _ => panic!("wrong kind"),
                }
            }
        }
    }

    #[test]
    fn heartbeats_faster_than_the_limit_close_the_channel() {
        let mut reader = InputReader::new(Millis(0));
        for _ in 0..MAX_CONTROL_PER_WINDOW {
            assert_eq!(
                reader.read(&encode_heartbeat(), Millis(10)),
                Ok(InputMessage::Heartbeat)
            );
        }
        assert_eq!(
            reader.read(&encode_release_all(), Millis(20)),
            Err(InputWireError::TooManyControl)
        );
        // Events are the session's to count, not the reader's.
        let mut reader = InputReader::new(Millis(0));
        for _ in 0..1000 {
            assert!(reader.read(&[0x03, 0, 1, 0, 1], Millis(0)).is_ok());
        }
        // A new window starts the count again.
        let mut reader = InputReader::new(Millis(0));
        for n in 0..100u64 {
            assert!(reader
                .read(&encode_heartbeat(), Millis(n * HEARTBEAT_INTERVAL_MS))
                .is_ok());
        }
    }

    #[test]
    fn the_heartbeat_keeps_well_inside_the_host_watchdog() {
        let cfg = crate::input::InputConfig::default();
        assert!(HEARTBEAT_INTERVAL_MS * 4 < cfg.watchdog_end_ms);
        assert!(WINDOW_MS / HEARTBEAT_INTERVAL_MS < u64::from(MAX_CONTROL_PER_WINDOW));
    }

    /// The control counter cannot overflow, however long a window lasts.
    #[test]
    fn the_control_count_saturates() {
        let mut reader = InputReader::new(Millis(0));
        reader.control = u32::MAX;
        assert_eq!(
            reader.read(&[HEARTBEAT], Millis(1)),
            Err(InputWireError::TooManyControl)
        );
        assert_eq!(reader.control, u32::MAX);
    }

    /// The format is frozen: an incompatible change is a new ability name
    /// (`docs/architecture.md`, "Ability data channels"), never a new kind,
    /// because an old reader closes the channel on a kind it does not know.
    #[test]
    fn the_kinds_are_exactly_the_frozen_set() {
        let known = [KEY, BUTTON, MOTION, SCROLL, HEARTBEAT, RELEASE_ALL];
        for b in 0..=255u8 {
            let unknown = matches!(read_one(&[b]), Err(InputWireError::UnknownKind));
            assert_eq!(
                unknown,
                !known.contains(&b),
                "kind {b:#04x}: kinds are frozen; a new format needs a new ability name"
            );
        }
    }
}
