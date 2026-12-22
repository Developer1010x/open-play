//! Shared touch-control vectors in `fixtures/input/`, which the Kotlin port of
//! the sending half (`android/core-input`, #199) must also pass (see
//! `fixtures/README.md`).
//!
//! `limits.json` and `sender.json` pin rules: the limits the receiving host
//! enforces, which mouse buttons it plays, and what `SenderInput` does with a
//! scripted run of arm, capture and release (the JSON shape of an event there
//! is a test notation). `wire.json` pins bytes: the messages on the `input`
//! data channel (`src/input/wire.rs`). Each test builds its file
//! from what the Rust code does now and fails if the saved one differs.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures` writes
//! the files instead.

use openplay_abilities::input::{
    check_button, AuthenticatedGranted, Epoch, InboundInput, InputConfig, InputSession, Millis,
    Outcome, Reject, SenderError, SenderInput, SenderState, SessionToken, BTN_FIRST, BTN_LAST,
    BUTTON_BUDGET, KEY_BUDGET, MAX_HELD, MAX_MOTION_PER_EVENT, MAX_MOTION_PER_TICK,
    MAX_SCROLL_PER_EVENT, MOTION_BUDGET, MOTION_TICK_MS, WINDOW_MS,
};
use openplay_abilities::platform::InputEvent;
use openplay_abilities::Ability;
use serde_json::{json, Value};
use std::path::PathBuf;

// ── Writing and comparing ──────────────────────────────────────────────────────

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities fixtures";
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fresh).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let saved: Value = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/{name} ({e}). Write it with: {regenerate}")
        });
    if saved == fresh {
        return;
    }
    let (saved_cases, fresh_cases) = (&saved["cases"], &fresh["cases"]);
    // Bounded: when only something outside "cases" differs, every index
    // compares equal and an open range would never end.
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    let first = (0..len(saved_cases).max(len(fresh_cases)))
        .find(|&i| saved_cases.get(i) != fresh_cases.get(i))
        .filter(|_| saved_cases.is_array());
    let detail = match first {
        Some(i) if saved_cases.get(i).is_some() || fresh_cases.get(i).is_some() => format!(
            "first difference in case {i}:\n  saved: {}\n  now:   {}",
            saved_cases.get(i).unwrap_or(&Value::Null),
            fresh_cases.get(i).unwrap_or(&Value::Null)
        ),
        _ => "the difference is outside \"cases\"".to_string(),
    };
    panic!(
        "fixtures/{name} no longer matches what the Rust code does; {detail}\n\
         If the change is intended, regenerate with\n  {regenerate}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

// ── Shapes (test notation, not a wire format) ──────────────────────────────────

fn event_json(e: InputEvent) -> Value {
    match e {
        InputEvent::Key { code, pressed } => {
            json!({"kind": "key", "code": code, "pressed": pressed})
        }
        InputEvent::Button { code, pressed } => {
            json!({"kind": "button", "code": code, "pressed": pressed})
        }
        InputEvent::PointerMotion { dx, dy } => {
            json!({"kind": "pointer_motion", "dx": dx, "dy": dy})
        }
        InputEvent::Scroll { dx, dy } => json!({"kind": "scroll", "dx": dx, "dy": dy}),
    }
}

fn reject_name(r: Reject) -> &'static str {
    match r {
        Reject::OutOfRange => "out_of_range",
        Reject::NotAllowed => "not_allowed",
        Reject::BlockedChord => "blocked_chord",
    }
}

fn state_name(s: SenderState) -> &'static str {
    match s {
        SenderState::Idle => "idle",
        SenderState::Armed => "armed",
        SenderState::Capturing => "capturing",
        SenderState::Released => "released",
    }
}

fn error_name(e: SenderError) -> &'static str {
    match e {
        SenderError::NotArmed => "not_armed",
        SenderError::AlreadyArmed => "already_armed",
    }
}

fn ability_named(name: &str) -> Ability {
    match name {
        "input" => Ability::Input,
        "cast" => Ability::Cast,
        "clipboard" => Ability::Clipboard,
        other => panic!("no ability {other} in these scripts"),
    }
}

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const KEY_A: u32 = 30;
const KEY_LEFTCTRL: u32 = 29;

fn key(code: u32, pressed: bool) -> InputEvent {
    InputEvent::Key { code, pressed }
}
fn button(code: u32, pressed: bool) -> InputEvent {
    InputEvent::Button { code, pressed }
}

// ── limits.json ────────────────────────────────────────────────────────────────

#[test]
fn input_limits_fixtures() {
    let config = InputConfig::default();
    let mut codes: Vec<u32> = vec![0, 1, 0x10F];
    codes.extend(BTN_FIRST..=BTN_LAST);
    codes.extend([0x118, 0x14A, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF]);
    let buttons: Vec<Value> = codes
        .into_iter()
        .map(|code| match check_button(code) {
            Ok(()) => json!({"code": code, "expect": "ok"}),
            Err(r) => json!({"code": code, "expect": "rejected", "reject": reject_name(r)}),
        })
        .collect();
    check_fixture(
        "input/limits.json",
        json!({
            "limits": {
                "max_held": MAX_HELD,
                "window_ms": WINDOW_MS,
                "motion_budget": MOTION_BUDGET,
                "key_budget": KEY_BUDGET,
                "button_budget": BUTTON_BUDGET,
                "motion_tick_ms": MOTION_TICK_MS,
                "max_motion_per_event": MAX_MOTION_PER_EVENT,
                "max_motion_per_tick": MAX_MOTION_PER_TICK,
                "max_scroll_per_event": MAX_SCROLL_PER_EVENT,
                "btn_first": BTN_FIRST,
                "btn_last": BTN_LAST,
            },
            "config_default": {
                "watchdog_release_ms": config.watchdog_release_ms,
                "watchdog_end_ms": config.watchdog_end_ms,
                "idle_end_ms": config.idle_end_ms,
                "start_timeout_ms": config.start_timeout_ms,
                "flood_windows": config.flood_windows,
            },
            "cases": buttons,
        }),
    );
}

// ── sender.json ────────────────────────────────────────────────────────────────

enum Op {
    Arm(&'static str, bool),
    Begin,
    Capture(InputEvent),
    Release,
}

/// Runs a script through a real `SenderInput`, recording each step's result
/// and the state after it.
fn run_sender(name: &str, ops: Vec<Op>) -> Value {
    let mut s = SenderInput::new();
    let steps: Vec<Value> = ops
        .into_iter()
        .map(|op| {
            let (input, result) = match op {
                Op::Arm(ability, proof) => {
                    let input = json!({"op": "arm", "ability": ability, "proof_verified": proof});
                    let result = match AuthenticatedGranted::new(ability_named(ability), proof) {
                        None => json!({"expect": "no_grant"}),
                        Some(g) => match s.arm(g) {
                            Ok(()) => json!({"expect": "ok"}),
                            Err(e) => json!({"expect": "error", "error": error_name(e)}),
                        },
                    };
                    (input, result)
                }
                Op::Begin => (
                    json!({"op": "begin_capture"}),
                    match s.begin_capture() {
                        Ok(()) => json!({"expect": "ok"}),
                        Err(e) => json!({"expect": "error", "error": error_name(e)}),
                    },
                ),
                Op::Capture(e) => (
                    json!({"op": "capture", "event": event_json(e)}),
                    match s.capture(e) {
                        Some(out) => json!({"expect": "send", "event": event_json(out.event())}),
                        None => json!({"expect": "none"}),
                    },
                ),
                Op::Release => (
                    json!({"op": "release"}),
                    json!({
                        "expect": "release",
                        "events": s.release().into_iter().map(|o| event_json(o.event())).collect::<Vec<_>>(),
                    }),
                ),
            };
            let mut step = input;
            step["result"] = result;
            step["state"] = json!(state_name(s.state()));
            step
        })
        .collect();
    json!({"name": name, "steps": steps})
}

fn capturing() -> Vec<Op> {
    vec![Op::Arm("input", true), Op::Begin]
}

fn with(mut head: Vec<Op>, tail: Vec<Op>) -> Vec<Op> {
    head.extend(tail);
    head
}

fn sender_cases() -> Vec<Value> {
    let mut cases = vec![
        run_sender(
            "arms_only_with_an_authenticated_input_grant",
            vec![
                Op::Arm("input", false),
                Op::Arm("cast", true),
                Op::Begin,
                Op::Capture(key(KEY_A, true)),
                Op::Arm("input", true),
                Op::Capture(key(KEY_A, true)),
                Op::Begin,
                Op::Capture(key(KEY_A, true)),
                Op::Arm("input", true),
                Op::Begin,
                Op::Release,
                Op::Capture(key(KEY_A, true)),
                Op::Release,
                Op::Begin,
                Op::Arm("input", true),
                Op::Begin,
                Op::Capture(key(KEY_A, true)),
                Op::Release,
            ],
        ),
        run_sender(
            "releases_what_it_sent_down",
            with(
                capturing(),
                vec![
                    Op::Capture(key(KEY_LEFTCTRL, true)),
                    Op::Capture(key(KEY_A, true)),
                    Op::Capture(key(KEY_A, false)),
                    Op::Capture(button(BTN_LEFT, true)),
                    Op::Capture(InputEvent::PointerMotion { dx: 1.0, dy: 1.0 }),
                    Op::Release,
                    Op::Release,
                ],
            ),
        ),
        run_sender(
            "keys_before_buttons_each_by_unsigned_code",
            with(
                capturing(),
                vec![
                    Op::Capture(button(BTN_RIGHT, true)),
                    Op::Capture(key(0xFFFF_FFFF, true)),
                    Op::Capture(button(BTN_LEFT, true)),
                    Op::Capture(key(0x8000_0000, true)),
                    Op::Capture(key(KEY_A, true)),
                    Op::Capture(button(0, true)),
                    Op::Capture(key(KEY_LEFTCTRL, true)),
                    Op::Release,
                ],
            ),
        ),
        run_sender(
            "motion_and_scroll_pass_unchanged_and_are_not_held",
            with(
                capturing(),
                vec![
                    Op::Capture(InputEvent::PointerMotion {
                        dx: -12.5,
                        dy: 3000.25,
                    }),
                    Op::Capture(InputEvent::Scroll {
                        dx: 0.0,
                        dy: -250.75,
                    }),
                    Op::Capture(InputEvent::PointerMotion { dx: 0.0, dy: 0.0 }),
                    Op::Release,
                ],
            ),
        ),
        run_sender(
            "a_release_of_something_never_pressed_is_sent_and_forgotten",
            with(
                capturing(),
                vec![
                    Op::Capture(button(BTN_LEFT, false)),
                    Op::Capture(key(KEY_A, false)),
                    Op::Capture(button(BTN_LEFT, true)),
                    Op::Capture(button(BTN_LEFT, true)),
                    Op::Capture(button(BTN_LEFT, false)),
                    Op::Release,
                ],
            ),
        ),
        run_sender(
            "release_while_armed_or_idle",
            vec![
                Op::Release,
                Op::Arm("input", true),
                Op::Release,
                Op::Capture(key(KEY_A, true)),
                Op::Arm("input", true),
                Op::Begin,
                Op::Capture(button(BTN_LEFT, true)),
                Op::Release,
            ],
        ),
    ];
    // MAX_HELD distinct presses are sent, the next new one is not, a repeat
    // of one already held still is, and a release makes room again.
    let mut ops = capturing();
    for i in 0..MAX_HELD as u32 {
        ops.push(Op::Capture(key(KEY_A + i, true)));
    }
    ops.push(Op::Capture(key(200, true)));
    ops.push(Op::Capture(button(BTN_LEFT, true)));
    ops.push(Op::Capture(key(KEY_A, true)));
    ops.push(Op::Capture(key(KEY_A, false)));
    ops.push(Op::Capture(button(BTN_LEFT, true)));
    ops.push(Op::Capture(key(200, true)));
    ops.push(Op::Release);
    cases.push(run_sender("stops_sending_new_presses_at_max_held", ops));
    cases
}

#[test]
fn input_sender_fixtures() {
    check_fixture(
        "input/sender.json",
        json!({
            "event_notation": "test notation only; input events have no wire format yet",
            "cases": sender_cases(),
        }),
    );
}

// ── The host plays what the sender releases ───────────────────────────────────

/// Not a fixture: the releases `SenderInput` gives for a held left button and
/// key are each played by a host session that holds them, so the phone's
/// release on Stop really frees the computer.
#[test]
fn the_host_plays_every_release_the_sender_gives() {
    let mut host = InputSession::start(
        SessionToken::new(7),
        Epoch::new(1),
        "phone-1",
        "Phone",
        InputConfig::default(),
        Millis(0),
    )
    .unwrap();
    host.granted(Millis(0));
    host.backend_result(true, Millis(0));
    assert_eq!(
        host.indicator_result(true, Millis(0)).outcome,
        Outcome::Started
    );

    let mut s = SenderInput::new();
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    s.begin_capture().unwrap();
    for e in [
        button(BTN_LEFT, true),
        key(KEY_A, true),
        button(BTN_RIGHT, true),
    ] {
        let out = s.capture(e).unwrap();
        let step = host.process(InboundInput::untrusted(out.event()), Millis(10));
        assert_eq!(step.outcome, Outcome::Forwarded);
    }
    let releases = s.release();
    assert_eq!(releases.len(), 3);
    for r in releases {
        let step = host.process(InboundInput::untrusted(r.event()), Millis(20));
        assert_eq!(step.outcome, Outcome::Forwarded);
        assert_eq!(step.inject, vec![r.event()]);
    }
    assert!(host.held().is_empty());
}

// ── The `input` channel's bytes (fixtures/input/wire.json) ─────────────────────

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// A delta as JSON: a number, or "NaN" / "Infinity" / "-Infinity".
fn delta_json(v: f64) -> Value {
    if v.is_finite() {
        json!(v)
    } else if v.is_nan() {
        json!("NaN")
    } else if v > 0.0 {
        json!("Infinity")
    } else {
        json!("-Infinity")
    }
}

fn wire_event_json(e: InputEvent) -> Value {
    match e {
        InputEvent::PointerMotion { dx, dy } => {
            json!({"kind": "motion", "dx": delta_json(dx), "dy": delta_json(dy)})
        }
        InputEvent::Scroll { dx, dy } => {
            json!({"kind": "scroll", "dx": delta_json(dx), "dy": delta_json(dy)})
        }
        other => event_json(other),
    }
}

/// The event as the sender would put it out: through a capturing `SenderInput`.
fn outbound(e: InputEvent) -> openplay_abilities::input::OutboundInput {
    let mut s = SenderInput::new();
    s.arm(AuthenticatedGranted::new(Ability::Input, true).unwrap())
        .unwrap();
    s.begin_capture().unwrap();
    s.capture(e).unwrap()
}

fn input_wire_error(e: openplay_abilities::input::InputWireError) -> &'static str {
    use openplay_abilities::input::InputWireError as E;
    match e {
        E::Empty => "empty",
        E::UnknownKind => "unknown_kind",
        E::BadLength => "bad_length",
        E::BadFlag => "bad_flag",
        E::TooManyControl => "too_many_control",
    }
}

/// The message as JSON. An inbound event cannot be read from outside the
/// crate, so the event is worked out from the bytes here and checked equal
/// to what the reader made of them.
fn input_message_json(m: openplay_abilities::input::InputMessage, bytes: &[u8]) -> Value {
    use openplay_abilities::input::InputMessage as M;
    match m {
        M::Heartbeat => json!({"kind": "heartbeat"}),
        M::ReleaseAll => json!({"kind": "release_all"}),
        M::Event(e) => {
            let code = || u32::from(u16::from_be_bytes([bytes[1], bytes[2]]));
            let d = |i: usize| f64::from(i16::from_be_bytes([bytes[i], bytes[i + 1]])) / 64.0;
            let expected = match bytes[0] {
                1 => key(code(), bytes[3] == 1),
                2 => button(code(), bytes[3] == 1),
                3 => InputEvent::PointerMotion { dx: d(1), dy: d(3) },
                _ => InputEvent::Scroll { dx: d(1), dy: d(3) },
            };
            assert!(e == InboundInput::untrusted(expected), "{}", hex(bytes));
            wire_event_json(expected)
        }
    }
}

#[test]
fn input_wire_fixtures() {
    use openplay_abilities::input::{
        encode_event, encode_heartbeat, encode_release_all, EncodeError, InputReader,
        HEARTBEAT_INTERVAL_MS, INPUT_CHANNEL_LABEL, MAX_CONTROL_PER_WINDOW,
        MAX_INPUT_MESSAGE_BYTES, UNITS_PER_PIXEL,
    };

    let motion = |dx, dy| InputEvent::PointerMotion { dx, dy };
    let scroll = |dx, dy| InputEvent::Scroll { dx, dy };
    let encode_inputs: Vec<(&str, InputEvent)> = vec![
        ("key_a_pressed", key(30, true)),
        ("key_a_released", key(30, false)),
        ("key_largest_code", key(0xffff, true)),
        ("key_code_too_large", key(0x1_0000, true)),
        ("key_code_u32_max", key(u32::MAX, false)),
        ("button_left_pressed", button(0x110, true)),
        ("button_task_released", button(0x117, false)),
        ("button_outside_range_still_encodes", button(0x200, true)),
        ("motion_zero", motion(0.0, 0.0)),
        ("motion_negative_zero", motion(-0.0, -0.0)),
        ("motion_one_pixel", motion(1.0, -1.0)),
        ("motion_smallest_unit", motion(1.0 / 64.0, -1.0 / 64.0)),
        (
            "motion_half_unit_rounds_away",
            motion(0.5 / 64.0, -0.5 / 64.0),
        ),
        (
            "motion_just_under_half_unit",
            motion(0.49 / 64.0, -0.49 / 64.0),
        ),
        (
            "motion_one_and_a_half_units",
            motion(1.5 / 64.0, -1.5 / 64.0),
        ),
        ("motion_fraction", motion(3.3, -7.77)),
        ("motion_at_clamp", motion(500.0, -500.0)),
        ("motion_over_clamp", motion(500.01, -1e300)),
        ("motion_huge", motion(f64::MAX, f64::MIN)),
        ("motion_nan", motion(f64::NAN, 0.0)),
        ("motion_infinite", motion(0.0, f64::INFINITY)),
        ("motion_negative_infinite", motion(f64::NEG_INFINITY, 1.0)),
        ("scroll_down", scroll(0.0, 20.0)),
        ("scroll_fraction", scroll(-0.3, 12.345)),
        ("scroll_at_clamp", scroll(100.0, -100.0)),
        ("scroll_over_clamp", scroll(100.5, -250.0)),
        ("scroll_nan", scroll(0.0, f64::NAN)),
    ];
    let mut encode = Vec::new();
    for (name, e) in encode_inputs {
        let mut case = json!({"name": name, "event": wire_event_json(e)});
        match encode_event(&outbound(e)) {
            Ok(bytes) => case["wire"] = json!(hex(&bytes)),
            Err(EncodeError::CodeTooLarge) => case["error"] = json!("code_too_large"),
            Err(EncodeError::NotFinite) => case["error"] = json!("not_finite"),
        }
        encode.push(case);
    }
    encode.push(json!({"name": "heartbeat", "event": {"kind": "heartbeat"}, "wire": hex(&encode_heartbeat())}));
    encode.push(json!({"name": "release_all", "event": {"kind": "release_all"}, "wire": hex(&encode_release_all())}));

    // Decoding one message on a fresh reader. Events in the result are what
    // the bytes say; the decode cases pick keys and buttons the host plays and
    // deltas inside the clamps, so the session reads them back unchanged.
    let decode_inputs: Vec<(&str, &str)> = vec![
        ("key_pressed", "01001e01"),
        ("key_released", "01001e00"),
        ("button_pressed", "02011001"),
        ("button_released", "02011700"),
        ("motion", "030040ffe0"),
        ("motion_smallest", "030001ffff"),
        ("motion_at_clamp", "037d0083 00"),
        ("scroll", "0400000500"),
        ("scroll_negative", "04ffc0fe70"),
        ("heartbeat", "05"),
        ("release_all", "06"),
        ("empty", ""),
        ("kind_zero", "00"),
        ("kind_seven", "07"),
        ("kind_ff", "ff00000000"),
        ("key_short", "01001e"),
        ("key_long", "01001e0100"),
        ("key_flag_two", "01001e02"),
        ("button_flag_ff", "021110ff"),
        ("button_short", "0201"),
        ("motion_short", "03000000"),
        ("motion_long", "030000000000"),
        ("scroll_short", "04"),
        ("heartbeat_long", "0500"),
        ("release_all_long", "06ff"),
    ];
    let mut decode = Vec::new();
    for (name, text) in decode_inputs {
        let text = text.replace(' ', "");
        let bytes = unhex(&text);
        let mut case = json!({"name": name, "wire": text});
        match InputReader::new(Millis(0)).read(&bytes, Millis(0)) {
            Ok(m) => case["read"] = input_message_json(m, &bytes),
            Err(e) => case["error"] = json!(input_wire_error(e)),
        }
        decode.push(case);
    }
    // Every i16 edge reads as a finite delta: a port must agree on each.
    for (name, units) in [
        ("units_min", i16::MIN),
        ("units_minus_one", -1i16),
        ("units_max", i16::MAX),
    ] {
        let b = units.to_be_bytes();
        let bytes = [0x03, b[0], b[1], b[0], b[1]];
        let m = InputReader::new(Millis(0)).read(&bytes, Millis(0)).unwrap();
        decode.push(
            json!({"name": name, "wire": hex(&bytes), "read": input_message_json(m, &bytes)}),
        );
    }

    // Heartbeats and release-alls counted in fixed windows.
    let mut reader = InputReader::new(Millis(0));
    let mut control = Vec::new();
    let steps: Vec<(u64, Vec<u8>)> = (0..MAX_CONTROL_PER_WINDOW as u64)
        .map(|n| (n * 10, encode_heartbeat()))
        .chain([
            (500, vec![0x03, 0, 1, 0, 1]),
            (999, encode_release_all()),
            (1_000, encode_heartbeat()),
        ])
        .collect();
    for (now, bytes) in steps {
        let result = match reader.read(&bytes, Millis(now)) {
            Ok(m) => input_message_json(m, &bytes),
            Err(e) => json!({"error": input_wire_error(e)}),
        };
        control.push(json!({"now": now, "wire": hex(&bytes), "result": result}));
    }

    check_fixture(
        "input/wire.json",
        json!({
            "label": INPUT_CHANNEL_LABEL,
            "heartbeat_interval_ms": HEARTBEAT_INTERVAL_MS,
            "units_per_pixel": UNITS_PER_PIXEL,
            "max_message_bytes": MAX_INPUT_MESSAGE_BYTES,
            "max_control_per_window": MAX_CONTROL_PER_WINDOW,
            "window_ms": WINDOW_MS,
            "encode": encode,
            "decode": decode,
            "control_script": control,
        }),
    );
}
