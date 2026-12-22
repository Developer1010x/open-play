//! A scan of the Shared Keyboard and Mouse source: nothing in it may write
//! a key anywhere. The tests are here, not in the module, so the module's own
//! files contain none of the forbidden text.

use std::path::Path;

const FORBIDDEN: [&str; 12] = [
    ":?}",
    "#?}",
    "format_args",
    "pub fn injector",
    "tracing",
    "log::",
    "println!",
    "eprintln!",
    "dbg!",
    "format!(\"{:?}\"",
    "impl std::fmt::Display",
    "impl fmt::Display",
];

fn sources() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/input");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            out.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
    out
}

#[test]
fn the_module_never_logs_or_displays() {
    let files = sources();
    assert!(files.len() >= 7, "the scan found too few files");
    for (name, text) in files {
        for bad in FORBIDDEN {
            assert!(!text.contains(bad), "{name} contains {bad}");
        }
        // Any format string with a debug placeholder is a way to print an
        // event; none is needed here.
        assert!(!text.contains("{:?}"), "{name} has a debug placeholder");
        assert!(!text.contains("{:#?}"), "{name} has a debug placeholder");
    }
}

#[test]
fn the_module_adds_no_dependency_on_a_logger() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest.split("[dev-dependencies]").next().unwrap();
    assert!(!deps.contains("tracing"));
    assert!(!deps.contains("\nlog"));
}

#[test]
fn types_with_a_derived_debug_hold_no_key_or_delta() {
    use openplay_abilities::input::{
        AuthenticatedGranted, DropReason, EndReason, Epoch, InboundInput, InputConfig,
        InputDecision, InputError, Millis, Outcome, PromptTicket, Reject, SenderError, SenderInput,
        SenderState, SessionState, SuspendReason,
    };
    use openplay_abilities::platform::InputEvent;
    // Marker values: a key code, a delta, a scroll.
    let key = InputEvent::Key {
        code: 0xBEEF,
        pressed: true,
    };
    let motion = InputEvent::PointerMotion {
        dx: 7357.25,
        dy: 7357.25,
    };
    let mut sender = SenderInput::new();
    sender
        .arm(AuthenticatedGranted::new(openplay_abilities::Ability::Input, true).unwrap())
        .unwrap();
    sender.begin_capture().unwrap();
    sender.capture(key).unwrap();
    sender.capture(motion).unwrap();
    let shown = [
        format!("{:?}", sender),
        format!("{:#?}", sender),
        format!("{:?}", InboundInput::untrusted(key)),
        format!("{:?}", InboundInput::untrusted(motion)),
        format!("{:?}", sender.capture(key).unwrap()),
        // Derived Debug on these is safe because they hold no key or delta:
        // fieldless enums, counters and timestamps.
        format!("{:?}", Outcome::Rejected(Reject::OutOfRange)),
        format!("{:?}", Outcome::Dropped(DropReason::Repeat)),
        format!("{:?}", Outcome::Ended(EndReason::RateLimited)),
        format!("{:?}", SessionState::Suspended(SuspendReason::PromptOpen)),
        format!("{:?}", InputDecision::Allowed),
        format!("{:?}", InputError::Busy),
        format!("{:?}", SenderError::NotArmed),
        format!("{:?}", SenderState::Capturing),
        format!("{:?}", InputConfig::default()),
        format!("{:?}", Epoch::new(1)),
        format!("{:?}", Millis(5)),
    ];
    let _ = std::mem::size_of::<PromptTicket>();
    for text in shown {
        for marker in ["48879", "BEEF", "beef", "7357"] {
            assert!(!text.contains(marker), "{text}");
        }
    }
}

/// The `input` channel's reader and what it reads print no code or delta.
#[test]
fn wire_messages_hold_no_key_or_delta_in_debug_output() {
    use openplay_abilities::input::{InputReader, Millis};
    let mut reader = InputReader::new(Millis(0));
    // Key 0xBEEF does not fit a u16: use the largest that does, and a delta.
    let key = reader.read(&[0x01, 0xBE, 0xEF, 1], Millis(0)).unwrap();
    let motion = reader
        .read(&[0x03, 0x73, 0x57, 0x73, 0x57], Millis(0))
        .unwrap();
    let shown = format!("{key:?} {motion:?} {reader:?}");
    for marker in ["48879", "BEEF", "beef", "461", "29527"] {
        assert!(!shown.contains(marker), "{shown}");
    }
}
