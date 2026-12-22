//! Shared touch-control vectors in `fixtures/input/`, which the Kotlin port of
//! the sending half (`android/core-input`, #199) must also pass (see
//! `fixtures/README.md`).
//!
//! Input events have **no wire format yet** (`InputEvent` has no encoding and
//! no transport carries it), so these pin rules, not bytes: the limits the
//! receiving host enforces, which mouse buttons it plays, and what
//! `SenderInput` does with a scripted run of arm, capture and release. The JSON
//! shape of an event below is a test notation only. Each test builds its file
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
