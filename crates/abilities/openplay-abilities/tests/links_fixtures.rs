//! The data channel vectors in `fixtures/links/`, which the Kotlin port
//! (`android/core-links`) replays (`fixtures/README.md`).
//!
//! Every answer here comes from the real code: the frames Shared Clipboard and
//! Quick Send write, how they read a frame, how a file name is sanitised, and
//! whole transfers between a real `Sender` and a real `Receiver`.
//!
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test links_fixtures`
//! writes the files. Without the variable the same tests compare, and fail
//! when the Rust behaviour changed.

use std::fs;
use std::path::{Path, PathBuf};

use openplay_abilities::clipboard::{
    request_clipboard, Arrived, ClipboardItem, ClipboardLink, ClipboardMode, SourceHints,
    CLIPBOARD_CHANNEL_LABEL, ECHO_MEMORY, MAX_CLIPBOARD_BYTES, RATE_MAX_ITEMS, RATE_WINDOW_MS,
};
use openplay_abilities::input::Millis;
use openplay_abilities::quick_send::{
    sanitize_file_name, Control, FailCode, FileEntry, Frame, Limits, QuickSend, Receiver,
    ReceiverEvent, SendPlan, Sender, SenderEvent, ACK_EVERY_BYTES, BLOCK_BYTES, BLOCK_FRAME_TYPE,
    COMPRESSION_NAME, FILES_CHANNEL_LABEL, FRAME_VERSION, MAX_DATA_BYTES, MAX_FRAME_BYTES,
    MAX_NAME_BYTES, MAX_OFFER_BYTES, WINDOW_BYTES,
};
use openplay_abilities::{Abilities, Ability, Scope};
use openplay_crypto::pairing::PairedStore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const DEVICE: &str = "dev";
const NAME: &str = "Laptop";
const REGENERATE: &str =
    "OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-abilities --test links_fixtures";

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/links")
        .join(name)
}

/// Writes `fresh` when regenerating, otherwise checks it against the file.
fn write_or_compare(name: &str, fresh: Value) {
    let file = path(name);
    if std::env::var_os("OPENPLAY_WRITE_FIXTURES").is_some() {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
        return;
    }
    let saved: Value = fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            panic!("cannot read fixtures/links/{name} ({e}). Write it with: {REGENERATE}")
        });
    assert!(
        saved == fresh,
        "fixtures/links/{name} no longer matches what the Rust code does.\n\
         If the change is intended, regenerate with\n  {REGENERATE}\n\
         commit the new file, and change the Kotlin port to match (fixtures/README.md)."
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bytes for the JSON files. Long runs are written short, so the files stay
/// small: `{"prefix": hex, "repeat": hex, "length": n}` is `prefix` followed
/// by `n` bytes of `repeat` over and over (the last copy may be cut short).
/// Anything else is plain lower-case hex.
fn blob(bytes: &[u8]) -> Value {
    if bytes.len() > 256 {
        for prefix in [0usize, 1] {
            let rest = &bytes[prefix..];
            for unit in 1..=4 {
                if rest.iter().enumerate().all(|(i, b)| *b == rest[i % unit]) {
                    return json!({ "prefix": hex(&bytes[..prefix]), "repeat": hex(&rest[..unit]), "length": rest.len() });
                }
            }
        }
    }
    json!(hex(bytes))
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn store() -> PairedStore {
    PairedStore::new(PathBuf::from("/nonexistent/openplay-links-fixtures.json"))
}

fn grants(ability: Option<Ability>) -> Abilities {
    let mut abilities = Abilities::new(store());
    if let Some(ability) = ability {
        let id = abilities
            .request(DEVICE, NAME, ability, Scope::Session)
            .unwrap()
            .id();
        abilities.decide(id, true);
    }
    abilities
}

fn clipboard_grants(granted: bool) -> Abilities {
    let mut abilities = Abilities::new(store());
    if granted {
        let id = request_clipboard(&mut abilities, DEVICE, NAME)
            .unwrap()
            .id();
        abilities.decide(id, true);
    }
    abilities
}

fn mode_of(name: &str) -> ClipboardMode {
    match name {
        "off" => ClipboardMode::Off,
        "auto" => ClipboardMode::Auto,
        "on_demand" => ClipboardMode::OnDemand,
        other => panic!("{other}"),
    }
}

fn start(json: &str) -> Vec<u8> {
    let mut frame = vec![0x01];
    frame.extend_from_slice(json.as_bytes());
    frame
}

fn data(bytes: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x02];
    frame.extend_from_slice(bytes);
    frame
}

fn arrived(a: Arrived) -> Value {
    match a {
        Arrived::Nothing => json!("nothing"),
        Arrived::Text(text) => json!({ "text": blob(text.as_bytes()) }),
        Arrived::Refused(why) => json!({ "refused": format!("{why:?}") }),
        Arrived::CloseChannel => json!("close_channel"),
    }
}

/// (name, mode, granted, pressed, mime, bytes, hints).
type SendCase = (
    &'static str,
    &'static str,
    bool,
    bool,
    &'static str,
    Vec<u8>,
    SourceHints,
);
/// (name, mode, granted, [(frame, now)]).
type ReceiveCase = (&'static str, &'static str, bool, Vec<(Vec<u8>, u64)>);
/// (name, [(folders then file name, size)]).
type OfferCase = (&'static str, Vec<(Vec<String>, u64)>);

// ── Shared Clipboard ──

#[test]
fn clipboard_fixtures() {
    // What leaves: (name, mode, granted, pressed, mime, bytes, hints).
    let hints = |kde: bool, concealed: bool, exclude: bool| SourceHints {
        kde_password_manager_secret: kde,
        concealed,
        exclude_from_history: exclude,
    };
    let none = hints(false, false, false);
    let edge = "x".repeat(MAX_DATA_BYTES_CLIP);
    let over_edge = "y".repeat(MAX_DATA_BYTES_CLIP + 1);
    let biggest = "é".repeat(MAX_CLIPBOARD_BYTES / 2);
    let too_big = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
    let send_cases: Vec<SendCase> = vec![
        (
            "hi_pressed",
            "on_demand",
            true,
            true,
            "text/plain;charset=utf-8",
            b"hi".to_vec(),
            none,
        ),
        (
            "unicode_pressed",
            "auto",
            true,
            true,
            "text/plain;charset=utf-8",
            "ünï¢ødé 🙂\r\n\tline".as_bytes().to_vec(),
            none,
        ),
        (
            "copy_in_auto",
            "auto",
            true,
            false,
            "text/plain",
            b"copied".to_vec(),
            none,
        ),
        (
            "copy_in_on_demand",
            "on_demand",
            true,
            false,
            "text/plain",
            b"copied".to_vec(),
            none,
        ),
        ("off", "off", true, true, "text/plain", b"x".to_vec(), none),
        (
            "off_copy",
            "off",
            true,
            false,
            "text/plain",
            b"x".to_vec(),
            none,
        ),
        (
            "no_grant",
            "auto",
            false,
            true,
            "text/plain",
            b"x".to_vec(),
            none,
        ),
        (
            "kde_secret",
            "auto",
            true,
            true,
            "text/plain",
            b"hunter2".to_vec(),
            hints(true, false, false),
        ),
        (
            "concealed",
            "on_demand",
            true,
            true,
            "text/plain",
            b"hunter2".to_vec(),
            hints(false, true, false),
        ),
        (
            "exclude_from_history",
            "auto",
            true,
            false,
            "text/plain",
            b"hunter2".to_vec(),
            hints(false, false, true),
        ),
        (
            "one_full_data_frame",
            "auto",
            true,
            true,
            "text/plain",
            edge.into_bytes(),
            none,
        ),
        (
            "one_byte_over_a_frame",
            "auto",
            true,
            true,
            "text/plain",
            over_edge.into_bytes(),
            none,
        ),
        (
            "largest",
            "auto",
            true,
            true,
            "text/plain",
            biggest.into_bytes(),
            none,
        ),
        (
            "too_large",
            "auto",
            true,
            true,
            "text/plain",
            too_big.into_bytes(),
            none,
        ),
        ("empty", "auto", true, true, "text/plain", Vec::new(), none),
        (
            "not_utf8",
            "auto",
            true,
            true,
            "text/plain",
            vec![0xff, 0xfe, b'a'],
            none,
        ),
        (
            "escape_char",
            "auto",
            true,
            true,
            "text/plain",
            b"ls\x1b[31m".to_vec(),
            none,
        ),
        (
            "del_char",
            "auto",
            true,
            true,
            "text/plain",
            b"a\x7fb".to_vec(),
            none,
        ),
        (
            "c1_char",
            "auto",
            true,
            true,
            "text/plain",
            "a\u{9b}b".as_bytes().to_vec(),
            none,
        ),
        (
            "bidi_and_joiners_are_text",
            "auto",
            true,
            true,
            "text/plain",
            "a\u{200d}\u{200f}\u{a0}".as_bytes().to_vec(),
            none,
        ),
        (
            "mime_png",
            "auto",
            true,
            true,
            "image/png",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_html",
            "auto",
            true,
            true,
            "text/html",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_latin1",
            "auto",
            true,
            true,
            "text/plain;charset=iso-8859-1",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_upper_case",
            "auto",
            true,
            true,
            " TEXT/PLAIN ; CHARSET=\"UTF-8\" ",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_utf8_string",
            "auto",
            true,
            true,
            "UTF8_STRING",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_charset_utf8",
            "auto",
            true,
            true,
            "text/plain;charset=utf8",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_charset_with_spaces_is_ignored",
            "auto",
            true,
            true,
            "text/plain; charset = latin1",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_other_parameter",
            "auto",
            true,
            true,
            "text/plain;format=flowed",
            b"x".to_vec(),
            none,
        ),
        (
            "mime_text_plain_prefix",
            "auto",
            true,
            true,
            "text/plainx",
            b"x".to_vec(),
            none,
        ),
    ];
    let send: Vec<Value> = send_cases
        .into_iter()
        .map(|(name, mode, granted, pressed, mime, bytes, hints)| {
            let abilities = clipboard_grants(granted);
            let mut link = ClipboardLink::new(DEVICE, mode_of(mode));
            let item = ClipboardItem {
                mime: mime.to_string(),
                bytes: bytes.clone(),
                hints,
            };
            let out = if pressed {
                link.send_now(&abilities, &item, Millis(0))
            } else {
                link.local_copy(&abilities, &item, Millis(0))
            };
            let result = match out {
                Ok(frames) => {
                    json!({ "frames": frames.iter().map(|f| blob(f)).collect::<Vec<_>>() })
                }
                Err(why) => json!({ "refused": format!("{why:?}") }),
            };
            json!({
                "name": name, "mode": mode, "granted": granted, "pressed": pressed,
                "mime": mime, "bytes": blob(&bytes),
                "hints": { "kde_password_manager_secret": hints.kde_password_manager_secret,
                           "concealed": hints.concealed,
                           "exclude_from_history": hints.exclude_from_history },
                "result": result,
            })
        })
        .collect();

    // What arrives: (name, mode, granted, [(frame, now)]).
    let item = |text: &[u8]| {
        let mut frames = vec![start(&format!(
            r#"{{"t":"text","v":1,"bytes":{}}}"#,
            text.len()
        ))];
        frames.extend(text.chunks(MAX_DATA_BYTES_CLIP).map(data));
        frames
    };
    let at =
        |frames: Vec<Vec<u8>>, now: u64| frames.into_iter().map(|f| (f, now)).collect::<Vec<_>>();
    let over = format!(
        r#"{{"t":"text","v":1,"bytes":{}}}"#,
        MAX_CLIPBOARD_BYTES + 1
    );
    let mut rate: Vec<(Vec<u8>, u64)> = Vec::new();
    for n in 0..=RATE_MAX_ITEMS as u64 {
        rate.extend(at(item(format!("item {n}").as_bytes()), n));
    }
    rate.extend(at(item(b"later"), RATE_WINDOW_MS + 1));
    let mut echo_then_copy = at(item(b"ping"), 0);
    echo_then_copy.extend(at(item(b"ping"), 1));
    let big_text = "z".repeat(MAX_DATA_BYTES_CLIP * 2 + 10);
    let mut not_utf8_bad = at(item(&[0xff, 0xfe]), 0);
    not_utf8_bad.extend(at(item(b"ok"), 1));
    let receive_cases: Vec<ReceiveCase> = vec![
        ("hi", "auto", true, at(item(b"hi"), 0)),
        (
            "unicode",
            "on_demand",
            true,
            at(item("ünï 🙂\n".as_bytes()), 0),
        ),
        (
            "three_frames",
            "auto",
            true,
            at(item(big_text.as_bytes()), 0),
        ),
        (
            "largest",
            "auto",
            true,
            at(item("é".repeat(MAX_CLIPBOARD_BYTES / 2).as_bytes()), 0),
        ),
        ("off_refuses_whole_item", "off", true, at(item(b"hi"), 0)),
        (
            "no_grant_refuses_whole_item",
            "auto",
            false,
            at(item(b"hi"), 0),
        ),
        (
            "not_utf8_refused_then_next_item_ok",
            "auto",
            true,
            not_utf8_bad,
        ),
        ("control_char_refused", "auto", true, at(item(b"a\x1bb"), 0)),
        (
            "c1_refused",
            "auto",
            true,
            at(item("a\u{85}b".as_bytes()), 0),
        ),
        (
            "overlong_utf8_refused",
            "auto",
            true,
            at(item(&[0xc0, 0xaf]), 0),
        ),
        (
            "surrogate_utf8_refused",
            "auto",
            true,
            at(item(&[0xed, 0xa0, 0x80]), 0),
        ),
        (
            "above_max_code_point_refused",
            "auto",
            true,
            at(item(&[0xf4, 0x90, 0x80, 0x80]), 0),
        ),
        (
            "tab_and_line_ends_ok",
            "auto",
            true,
            at(item(b"a\tb\r\nc"), 0),
        ),
        ("rate_limited_then_window_passes", "auto", true, rate),
        ("arrived_text_twice_is_fine", "auto", true, echo_then_copy),
        ("empty_frame", "auto", true, vec![(vec![], 0)]),
        ("unknown_type", "auto", true, vec![(vec![0x09, 1, 2], 0)]),
        ("type_zero", "auto", true, vec![(vec![0x00], 0)]),
        ("data_without_start", "auto", true, vec![(data(b"x"), 0)]),
        ("start_without_body", "auto", true, vec![(vec![0x01], 0)]),
        ("start_not_json", "auto", true, vec![(start("not json"), 0)]),
        (
            "start_image",
            "auto",
            true,
            vec![(start(r#"{"t":"image","v":1,"bytes":4}"#), 0)],
        ),
        (
            "start_version_2",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":2,"bytes":4}"#), 0)],
        ),
        (
            "start_version_256",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":256,"bytes":4}"#), 0)],
        ),
        (
            "start_zero_bytes",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":0}"#), 0)],
        ),
        (
            "start_unknown_field",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4,"run":"x"}"#), 0)],
        ),
        (
            "start_negative",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":-1}"#), 0)],
        ),
        (
            "start_float",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4.0}"#), 0)],
        ),
        (
            "start_exponent",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4e0}"#), 0)],
        ),
        (
            "start_negative_zero_version",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":-0,"bytes":4}"#), 0)],
        ),
        (
            "start_string_number",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":"4"}"#), 0)],
        ),
        (
            "start_null",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":null}"#), 0)],
        ),
        (
            "start_missing_bytes",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1}"#), 0)],
        ),
        (
            "start_missing_tag",
            "auto",
            true,
            vec![(start(r#"{"v":1,"bytes":4}"#), 0)],
        ),
        (
            "start_duplicate_field",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4,"bytes":4}"#), 0)],
        ),
        (
            "start_duplicate_tag",
            "auto",
            true,
            vec![(start(r#"{"t":"text","t":"text","v":1,"bytes":4}"#), 0)],
        ),
        (
            "start_tag_last_and_spaces",
            "auto",
            true,
            vec![
                (start(" {\n\"bytes\" : 1 , \"v\":1,\t\"t\":\"text\"} "), 0),
                (data(b"k"), 0),
            ],
        ),
        (
            "start_trailing_garbage",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4}x"#), 0)],
        ),
        (
            "start_trailing_comma",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":4,}"#), 0)],
        ),
        (
            "start_tag_upper_case",
            "auto",
            true,
            vec![(start(r#"{"t":"Text","v":1,"bytes":4}"#), 0)],
        ),
        (
            "start_escaped_tag",
            "auto",
            true,
            vec![
                (start(r#"{"t":"\u0074ext","v":1,"bytes":1}"#), 0),
                (data(b"k"), 0),
            ],
        ),
        (
            "start_leading_zero",
            "auto",
            true,
            vec![(start(r#"{"t":"text","v":1,"bytes":04}"#), 0)],
        ),
        (
            "start_over_the_limit",
            "auto",
            true,
            vec![(start(&over), 0)],
        ),
        (
            "start_at_the_limit",
            "auto",
            true,
            vec![(
                start(&format!(
                    r#"{{"t":"text","v":1,"bytes":{MAX_CLIPBOARD_BYTES}}}"#
                )),
                0,
            )],
        ),
        (
            "start_u64_overflow",
            "auto",
            true,
            vec![(
                start(r#"{"t":"text","v":1,"bytes":18446744073709551616}"#),
                0,
            )],
        ),
        (
            "start_as_array_rust_quirk",
            "auto",
            true,
            vec![(start(r#"["text",1,1]"#), 0), (data(b"k"), 0)],
        ),
        (
            "frame_over_16_kib",
            "auto",
            true,
            vec![(vec![0x02; MAX_FRAME_BYTES + 1], 0)],
        ),
        (
            "more_than_announced",
            "auto",
            true,
            vec![
                (start(r#"{"t":"text","v":1,"bytes":2}"#), 0),
                (data(b"abc"), 0),
                (data(b"a"), 0),
            ],
        ),
        (
            "empty_data_frame",
            "auto",
            true,
            vec![
                (start(r#"{"t":"text","v":1,"bytes":2}"#), 0),
                (vec![0x02], 0),
            ],
        ),
        (
            "second_start",
            "auto",
            true,
            vec![
                (start(r#"{"t":"text","v":1,"bytes":2}"#), 0),
                (start(r#"{"t":"text","v":1,"bytes":2}"#), 0),
            ],
        ),
        (
            "in_two_pieces",
            "auto",
            true,
            vec![
                (start(r#"{"t":"text","v":1,"bytes":2}"#), 0),
                (data(b"a"), 0),
                (data(b"b"), 0),
            ],
        ),
    ];
    let receive: Vec<Value> = receive_cases
        .into_iter()
        .map(|(name, mode, granted, frames)| {
            let abilities = clipboard_grants(granted);
            let mut link = ClipboardLink::new(DEVICE, mode_of(mode));
            let steps: Vec<Value> = frames
                .iter()
                .map(|(frame, now)| {
                    json!({
                        "frame": blob(frame),
                        "now_ms": now,
                        "result": arrived(link.on_frame(&abilities, frame, Millis(*now))),
                    })
                })
                .collect();
            json!({ "name": name, "mode": mode, "granted": granted, "steps": steps })
        })
        .collect();

    // An item sent here in Auto is not sent again, but text that arrived and
    // is then copied here is refused as an echo.
    let abilities = clipboard_grants(true);
    let mut link = ClipboardLink::new(DEVICE, ClipboardMode::Auto);
    let mut echo = Vec::new();
    for frame in item(b"from peer") {
        echo.push(json!({ "frame": blob(&frame), "result": arrived(link.on_frame(&abilities, &frame, Millis(0))) }));
    }
    for (text, now) in [("from peer", 1u64), ("mine", 2), ("mine", 3)] {
        let out = link.local_copy(&abilities, &ClipboardItem::text(text), Millis(now));
        echo.push(json!({
            "copy": text, "now_ms": now,
            "result": match out {
                Ok(frames) => json!({ "frames": frames.iter().map(|f| blob(f)).collect::<Vec<_>>() }),
                Err(why) => json!({ "refused": format!("{why:?}") }),
            },
        }));
    }

    let mime_hints: Vec<Value> = [
        ("kde_secret", vec![("text/plain", b"pw".to_vec()), ("x-kde-passwordManagerHint", b"secret".to_vec())]),
        ("kde_secret_with_whitespace", vec![("x-kde-passwordManagerHint", b" \tsecret\r\n".to_vec())]),
        ("kde_secret_vertical_tab_is_not_trimmed", vec![("x-kde-passwordManagerHint", b"\x0bsecret".to_vec())]),
        ("kde_other_value", vec![("x-kde-passwordManagerHint", b"other".to_vec())]),
        ("kde_upper_case_value", vec![("x-kde-passwordManagerHint", b"SECRET".to_vec())]),
        ("mac_concealed", vec![("org.nspasteboard.ConcealedType", Vec::new())]),
        ("windows_exclude", vec![("ExcludeClipboardContentFromMonitorProcessing", Vec::new())]),
        ("mac_transient", vec![("org.nspasteboard.TransientType", Vec::new())]),
        ("mime_names_are_case_sensitive", vec![("org.nspasteboard.concealedtype", Vec::new())]),
        ("plain", vec![("text/plain", b"x".to_vec())]),
    ]
    .into_iter()
    .map(|(name, entries)| {
        let h = SourceHints::from_mime_entries(entries.iter().map(|(m, d)| (*m, d.as_slice())));
        json!({
            "name": name,
            "entries": entries.iter().map(|(m, d)| json!({ "mime": m, "data": blob(d) })).collect::<Vec<_>>(),
            "kde_password_manager_secret": h.kde_password_manager_secret,
            "concealed": h.concealed,
            "exclude_from_history": h.exclude_from_history,
            "sensitive": h.is_sensitive(),
        })
    })
    .collect();

    write_or_compare(
        "clipboard.json",
        json!({
            "about": "Bytes are lower-case hex, or {prefix, repeat, length} for long runs: prefix, then length bytes of repeat over and over. Shared Clipboard on the `clipboard` data channel (crates/abilities/openplay-abilities/src/clipboard.rs and clipboard/link.rs). \
                      `send`: a fresh ClipboardLink in `mode` gets one item, by send_now (`pressed`) or local_copy, at time 0; `result` is the frames \
                      it writes or the Refused reason. `receive`: a fresh link is given `steps` in order; each result is nothing, close_channel, \
                      {text} or {refused}. Case names ending in _rust_quirk are inputs serde reads that no OpenPlay build sends; a port may close \
                      the channel on them instead. `echo`: one link in Auto, an item arrives, then three copies. `mime_hints`: SourceHints::from_mime_entries.",
            "label": CLIPBOARD_CHANNEL_LABEL,
            "constants": {
                "max_clipboard_bytes": MAX_CLIPBOARD_BYTES,
                "max_frame_bytes": MAX_FRAME_BYTES,
                "echo_memory": ECHO_MEMORY,
                "rate_max_items": RATE_MAX_ITEMS,
                "rate_window_ms": RATE_WINDOW_MS,
            },
            "send": send,
            "receive": receive,
            "echo": echo,
            "mime_hints": mime_hints,
        }),
    );
}

/// The most text in one clipboard data frame (`MAX_DATA_BYTES` in clipboard/link.rs, private).
const MAX_DATA_BYTES_CLIP: usize = MAX_FRAME_BYTES - 1;

// ── Quick Send frames ──

fn entry(path: &[&str], size: u64, fill: u8) -> FileEntry {
    FileEntry {
        path: path.iter().map(|p| p.to_string()).collect(),
        size,
        sha256: [fill; 32],
    }
}

#[test]
fn files_frame_fixtures() {
    let encode_cases: Vec<(&str, Control)> = vec![
        (
            "offer_part",
            Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: 0,
                files: vec![
                    entry(&["a.txt"], 5, 0xab),
                    entry(&["Photos", "2026", "b.jpg"], 0, 0x00),
                ],
            },
        ),
        (
            "offer_part_empty",
            Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: 7,
                files: vec![],
            },
        ),
        (
            "offer_part_escapes",
            Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: u32::MAX,
                files: vec![entry(
                    &["q\"b\\s/\n\t\r\u{8}\u{c}\u{1}\u{1f}\u{7f}é🙂\u{2028}"],
                    u64::MAX,
                    0x5a,
                )],
            },
        ),
        ("offer_end", Control::OfferEnd { count: 2, total: 5 }),
        (
            "offer_end_max",
            Control::OfferEnd {
                count: u32::MAX,
                total: u64::MAX,
            },
        ),
        ("accept", Control::Accept { z: None }),
        ("decline", Control::Decline),
        ("file_begin", Control::FileBegin { index: 3 }),
        ("file_end", Control::FileEnd { index: 0 }),
        ("ack", Control::Ack { bytes: 4096 }),
        ("ack_max", Control::Ack { bytes: u64::MAX }),
        ("file_ok", Control::FileOk { index: 1 }),
        ("done", Control::Done),
        ("cancel", Control::Cancel),
        (
            "fail_offer",
            Control::Fail {
                reason: FailCode::Offer,
            },
        ),
        (
            "fail_busy",
            Control::Fail {
                reason: FailCode::Busy,
            },
        ),
        (
            "fail_overrun",
            Control::Fail {
                reason: FailCode::Overrun,
            },
        ),
        (
            "fail_short",
            Control::Fail {
                reason: FailCode::Short,
            },
        ),
        (
            "fail_bad_checksum",
            Control::Fail {
                reason: FailCode::BadChecksum,
            },
        ),
        (
            "fail_stalled",
            Control::Fail {
                reason: FailCode::Stalled,
            },
        ),
        (
            "fail_disk",
            Control::Fail {
                reason: FailCode::Disk,
            },
        ),
        (
            "fail_protocol",
            Control::Fail {
                reason: FailCode::Protocol,
            },
        ),
        (
            "fail_other",
            Control::Fail {
                reason: FailCode::Other,
            },
        ),
    ];
    let encode: Vec<Value> = encode_cases
        .into_iter()
        .map(|(name, control)| {
            let bytes = Frame::Control(control.clone()).encode().unwrap();
            json!({ "name": name, "meaning": serde_json::to_value(&control).unwrap(), "hex": hex(&bytes) })
        })
        .collect();

    let digest = "ab".repeat(32);
    let part = |inner: &str| format!(r#"{{"t":"offer_part","v":1,"seq":0,"files":[{inner}]}}"#);
    let file = |extra: &str| format!(r#"{{"path":["a"],"size":1,"sha256":"{digest}"{extra}}}"#);
    let mut long_data = vec![0x02];
    long_data.extend(vec![7u8; MAX_DATA_BYTES]);
    let mut too_long = long_data.clone();
    too_long.push(7);
    let nested = format!("{}{}", "[".repeat(200), "]".repeat(200));
    let decode_raw: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("type_zero", b"\x00{}".to_vec()),
        ("type_three", b"\x03abc".to_vec()),
        ("type_ff", b"\xffabc".to_vec()),
        ("data_empty", b"\x02".to_vec()),
        ("data_bytes", b"\x02\x00\x01\xff".to_vec()),
        ("data_largest", long_data),
        ("frame_too_long", too_long),
        ("control_empty", b"\x01".to_vec()),
        ("control_not_json", b"\x01not json".to_vec()),
        ("control_empty_object", b"\x01{}".to_vec()),
        ("control_unknown_name", b"\x01{\"t\":\"reboot\"}".to_vec()),
        (
            "control_missing_field",
            b"\x01{\"t\":\"file_begin\"}".to_vec(),
        ),
        (
            "control_negative",
            b"\x01{\"t\":\"file_begin\",\"index\":-1}".to_vec(),
        ),
        ("control_not_utf8", b"\x01\xff\xfe".to_vec()),
        (
            "control_u32_max",
            b"\x01{\"t\":\"file_begin\",\"index\":4294967295}".to_vec(),
        ),
        (
            "control_u32_overflow",
            b"\x01{\"t\":\"file_begin\",\"index\":4294967296}".to_vec(),
        ),
        (
            "control_u64_max",
            b"\x01{\"t\":\"ack\",\"bytes\":18446744073709551615}".to_vec(),
        ),
        (
            "control_u64_overflow",
            b"\x01{\"t\":\"ack\",\"bytes\":18446744073709551616}".to_vec(),
        ),
        (
            "control_float",
            b"\x01{\"t\":\"ack\",\"bytes\":1.0}".to_vec(),
        ),
        (
            "control_exponent",
            b"\x01{\"t\":\"ack\",\"bytes\":1e3}".to_vec(),
        ),
        (
            "control_negative_zero",
            b"\x01{\"t\":\"ack\",\"bytes\":-0}".to_vec(),
        ),
        (
            "control_leading_zero",
            b"\x01{\"t\":\"ack\",\"bytes\":01}".to_vec(),
        ),
        (
            "control_number_as_string",
            b"\x01{\"t\":\"ack\",\"bytes\":\"1\"}".to_vec(),
        ),
        (
            "control_null_field",
            b"\x01{\"t\":\"ack\",\"bytes\":null}".to_vec(),
        ),
        (
            "control_bool_field",
            b"\x01{\"t\":\"ack\",\"bytes\":true}".to_vec(),
        ),
        (
            "control_unknown_field_is_ignored",
            b"\x01{\"t\":\"ack\",\"bytes\":1,\"x\":[1,{\"y\":null}]}".to_vec(),
        ),
        (
            "control_unknown_field_on_unit",
            b"\x01{\"t\":\"accept\",\"x\":1}".to_vec(),
        ),
        (
            "control_duplicate_field",
            b"\x01{\"t\":\"ack\",\"bytes\":1,\"bytes\":2}".to_vec(),
        ),
        (
            "control_duplicate_unknown_field",
            b"\x01{\"t\":\"ack\",\"bytes\":1,\"x\":1,\"x\":2}".to_vec(),
        ),
        (
            "control_duplicate_tag",
            b"\x01{\"t\":\"accept\",\"t\":\"accept\"}".to_vec(),
        ),
        (
            "control_tag_last",
            b"\x01{\"index\":2,\"t\":\"file_end\"}".to_vec(),
        ),
        (
            "control_whitespace",
            b"\x01 \r\n\t{ \"t\" : \"done\" } \n".to_vec(),
        ),
        (
            "control_trailing_garbage",
            b"\x01{\"t\":\"done\"}x".to_vec(),
        ),
        ("control_two_objects", b"\x01{\"t\":\"done\"}{}".to_vec()),
        ("control_tag_not_string", b"\x01{\"t\":1}".to_vec()),
        ("control_tag_upper_case", b"\x01{\"t\":\"Accept\"}".to_vec()),
        (
            "control_tag_escaped",
            b"\x01{\"t\":\"\\u0061ccept\"}".to_vec(),
        ),
        ("control_top_level_string", b"\x01\"accept\"".to_vec()),
        ("control_top_level_null", b"\x01null".to_vec()),
        (
            "control_array_form_rust_quirk",
            b"\x01[\"file_begin\",3]".to_vec(),
        ),
        (
            "control_unit_array_form_rust_quirk",
            b"\x01[\"accept\"]".to_vec(),
        ),
        (
            "control_deep_nesting",
            format!("\x01{{\"t\":\"done\",\"x\":{nested}}}").into_bytes(),
        ),
        ("control_bom", b"\x01\xef\xbb\xbf{\"t\":\"done\"}".to_vec()),
        (
            "control_raw_control_char_in_string",
            b"\x01{\"t\":\"done\",\"x\":\"a\x01b\"}".to_vec(),
        ),
        (
            "control_lone_surrogate_escape",
            b"\x01{\"t\":\"done\",\"x\":\"\\ud800\"}".to_vec(),
        ),
        (
            "control_surrogate_pair_escape",
            b"\x01{\"t\":\"done\",\"x\":\"\\ud83d\\ude42\"}".to_vec(),
        ),
        (
            "control_bad_escape",
            b"\x01{\"t\":\"done\",\"x\":\"\\x\"}".to_vec(),
        ),
        (
            "fail_known",
            b"\x01{\"t\":\"fail\",\"reason\":\"stalled\"}".to_vec(),
        ),
        (
            "fail_unknown_reason",
            b"\x01{\"t\":\"fail\",\"reason\":\"quota\"}".to_vec(),
        ),
        (
            "fail_reason_upper_case",
            b"\x01{\"t\":\"fail\",\"reason\":\"BUSY\"}".to_vec(),
        ),
        (
            "fail_reason_number",
            b"\x01{\"t\":\"fail\",\"reason\":1}".to_vec(),
        ),
        (
            "fail_reason_null",
            b"\x01{\"t\":\"fail\",\"reason\":null}".to_vec(),
        ),
        ("fail_reason_missing", b"\x01{\"t\":\"fail\"}".to_vec()),
        ("offer_ok", format!("\x01{}", part(&file(""))).into_bytes()),
        (
            "offer_version_2",
            b"\x01{\"t\":\"offer_part\",\"v\":2,\"seq\":0,\"files\":[]}".to_vec(),
        ),
        (
            "offer_version_0",
            b"\x01{\"t\":\"offer_part\",\"v\":0,\"seq\":0,\"files\":[]}".to_vec(),
        ),
        (
            "offer_version_and_bad_field",
            b"\x01{\"t\":\"offer_part\",\"v\":2,\"seq\":-1,\"files\":[]}".to_vec(),
        ),
        (
            "offer_files_null",
            b"\x01{\"t\":\"offer_part\",\"v\":1,\"seq\":0,\"files\":null}".to_vec(),
        ),
        (
            "offer_files_object",
            b"\x01{\"t\":\"offer_part\",\"v\":1,\"seq\":0,\"files\":{}}".to_vec(),
        ),
        (
            "offer_entry_unknown_field",
            format!("\x01{}", part(&file(",\"mode\":420"))).into_bytes(),
        ),
        (
            "offer_entry_duplicate_field",
            format!("\x01{}", part(&file(",\"size\":2"))).into_bytes(),
        ),
        (
            "offer_entry_missing_sha",
            format!("\x01{}", part(r#"{"path":["a"],"size":1}"#)).into_bytes(),
        ),
        (
            "offer_entry_path_string",
            format!(
                "\x01{}",
                part(&format!(r#"{{"path":"a","size":1,"sha256":"{digest}"}}"#))
            )
            .into_bytes(),
        ),
        (
            "offer_entry_path_empty",
            format!(
                "\x01{}",
                part(&format!(r#"{{"path":[],"size":1,"sha256":"{digest}"}}"#))
            )
            .into_bytes(),
        ),
        (
            "offer_entry_path_number",
            format!(
                "\x01{}",
                part(&format!(r#"{{"path":[1],"size":1,"sha256":"{digest}"}}"#))
            )
            .into_bytes(),
        ),
        (
            "offer_entry_as_array_rust_quirk",
            format!("\x01{}", part(&format!(r#"[["a"],1,"{digest}"]"#))).into_bytes(),
        ),
        (
            "offer_entry_path_escaped_name",
            format!(
                "\x01{}",
                part(&format!(
                    r#"{{"path":["\u00e9\ud83d\ude42/..\u0000"],"size":1,"sha256":"{digest}"}}"#
                ))
            )
            .into_bytes(),
        ),
        (
            "sha_upper_case",
            format!(
                "\x01{}",
                part(&format!(
                    r#"{{"path":["a"],"size":1,"sha256":"{}"}}"#,
                    "AB".repeat(32)
                ))
            )
            .into_bytes(),
        ),
        (
            "sha_short",
            format!(
                "\x01{}",
                part(&format!(
                    r#"{{"path":["a"],"size":1,"sha256":"{}"}}"#,
                    "ab".repeat(31)
                ))
            )
            .into_bytes(),
        ),
        (
            "sha_long",
            format!(
                "\x01{}",
                part(&format!(
                    r#"{{"path":["a"],"size":1,"sha256":"{}"}}"#,
                    "ab".repeat(33)
                ))
            )
            .into_bytes(),
        ),
        (
            "sha_not_hex",
            format!(
                "\x01{}",
                part(&format!(
                    r#"{{"path":["a"],"size":1,"sha256":"{}"}}"#,
                    "zz".repeat(32)
                ))
            )
            .into_bytes(),
        ),
        (
            "sha_empty",
            format!("\x01{}", part(r#"{"path":["a"],"size":1,"sha256":""}"#)).into_bytes(),
        ),
        (
            "sha_number",
            format!("\x01{}", part(r#"{"path":["a"],"size":1,"sha256":1}"#)).into_bytes(),
        ),
    ];
    let decode: Vec<Value> = decode_raw
        .into_iter()
        .map(|(name, raw)| {
            let expect = match Frame::decode(&raw) {
                Ok(Frame::Control(control)) => json!({
                    "control_hex": hex(&Frame::Control(control.clone()).encode().unwrap()),
                    "name": control.name(),
                }),
                Ok(Frame::Data(bytes)) => json!({ "data": blob(bytes) }),
                Err(error) => json!({ "error": format!("{error:?}") }),
            };
            json!({ "name": name, "frame": blob(&raw), "expect": expect })
        })
        .collect();

    // Writing: what cannot be written.
    let many = Control::OfferPart {
        z: Vec::new(),
        v: FRAME_VERSION,
        seq: 0,
        files: (0..400)
            .map(|n| entry(&[&format!("file-{n}.bin")], 1, 1))
            .collect(),
    };
    let encode_errors = json!([
        { "name": "data_empty", "data_len": 0, "error": format!("{:?}", Frame::Data(&[]).encode().unwrap_err()) },
        { "name": "data_one_byte_too_many", "data_len": MAX_DATA_BYTES + 1, "error": format!("{:?}", Frame::Data(&vec![7u8; MAX_DATA_BYTES + 1]).encode().unwrap_err()) },
        { "name": "offer_part_400_files", "files": 400, "error": format!("{:?}", Frame::Control(many).encode().unwrap_err()) },
    ]);

    write_or_compare(
        "files_frames.json",
        json!({
            "about": "Bytes are lower-case hex, or {prefix, repeat, length} for long runs. Quick Send frames on the `files` data channel (crates/abilities/openplay-abilities/src/quick_send/frame.rs). \
                      `encode`: a control (`meaning` is its JSON) and the exact frame bytes. `decode`: Frame::decode of `hex`: \
                      `control_hex` is the same control written back by Rust, `data` the data, or `error` (a FrameError). \
                      Case names ending in _rust_quirk are inputs serde reads that no OpenPlay build sends; a port may refuse them \
                      with BadControl instead. `encode_errors`: frames Frame::encode refuses.",
            "label": FILES_CHANNEL_LABEL,
            "constants": {
                "frame_version": FRAME_VERSION,
                "max_frame_bytes": MAX_FRAME_BYTES,
                "max_data_bytes": MAX_DATA_BYTES,
                "max_offer_bytes": MAX_OFFER_BYTES,
                "ack_every_bytes": ACK_EVERY_BYTES,
                "window_bytes": WINDOW_BYTES,
                "max_name_bytes": MAX_NAME_BYTES,
            },
            "encode": encode,
            "decode": decode,
            "encode_errors": encode_errors,
        }),
    );
}

// ── File names ──

#[test]
fn file_name_fixtures() {
    let long_ok = "a".repeat(MAX_NAME_BYTES);
    let long_bad = "a".repeat(MAX_NAME_BYTES + 1);
    let long_utf8 = "é".repeat(MAX_NAME_BYTES / 2 + 1);
    let long_utf8_ok = "é".repeat(MAX_NAME_BYTES / 2);
    let huge = "a".repeat(MAX_NAME_BYTES * 4 + 1);
    let huge_hostile = format!("{}/", "a".repeat(MAX_NAME_BYTES * 4));
    let trimmed_to_fit = format!("  {}. . ", "b".repeat(MAX_NAME_BYTES));
    let inputs: Vec<&str> = vec![
        // Path-like.
        "../../etc/passwd",
        "/etc/passwd",
        "C:\\x",
        "C:x",
        "a\\b",
        "a/b",
        "..",
        ".",
        "...",
        ". .",
        " .. ",
        ".. x",
        "a:stream",
        "C:",
        "/",
        "\\",
        "x/..",
        // Hidden and control characters.
        "a\0b",
        "a\nb",
        "a\tb",
        "a\u{7f}b",
        "a\u{85}b",
        "a\u{9f}b",
        "a\u{ad}b",
        "a\u{61c}b",
        "a\u{180e}b",
        "a\u{200b}b",
        "a\u{200f}b",
        "a\u{2028}b",
        "a\u{202e}txt.exe",
        "a\u{2060}b",
        "a\u{206f}b",
        "a\u{feff}b",
        "a\u{fff9}b",
        "a\u{fffb}b",
        "a\u{e000}b",
        "a\u{f8ff}b",
        "a\u{e0001}b",
        "a\u{f0000}b",
        "a\u{10ffff}b",
        "a\u{2029}b",
        "a\u{200a}b",
        "a\u{fffc}b",
        // Characters Windows does not allow.
        "a<b",
        "a>b",
        "a\"b",
        "a|b",
        "a?b",
        "a*b",
        // Our own temporary names.
        ".openplay-1-0.part",
        "  .OpenPlay-7-2.part",
        "\u{3000}.openplay-x",
        "\u{a0}.openplay-x",
        ".openplay",
        ".openplayx",
        "x.openplay-1",
        // Empty after trimming.
        "",
        "   ",
        " ",
        "\u{3000}",
        // Reserved names.
        "CON",
        "con",
        "con.txt",
        "Nul",
        "nul.tar.gz",
        "PRN",
        "AUX",
        "COM1",
        "com9",
        "lpt9.log",
        "COM0",
        "COM10",
        "LPT",
        "COM\u{b9}",
        "lpt\u{b2}",
        "COM\u{b3}.txt",
        "COM\u{b4}",
        "CONIN$",
        "conout$.x",
        "CONIN",
        "con .txt",
        "con  ",
        "co\u{1e9b}n",
        "con\u{131}n$",
        "CON\u{131}N$",
        "AUX.",
        " AUX",
        "console.txt",
        "nul-x",
        "COM1x",
        // Plain and trimmed names.
        "photo.jpg",
        "my file (2).txt",
        ".bashrc",
        "日本語.txt",
        "  a.txt. . ",
        "a.",
        "a..",
        "a .",
        " a",
        "a ",
        ".a.",
        "\u{3000}a",
        "a\u{3000}",
        "ß",
        "🙂.png",
        "a%2e%2e",
        "~user",
        "$HOME",
        "a;b",
        "a'b",
        "a#b",
        &long_ok,
        &long_bad,
        &long_utf8,
        &long_utf8_ok,
        &huge,
        &huge_hostile,
        &trimmed_to_fit,
    ];
    let cases: Vec<Value> = inputs
        .into_iter()
        .map(|input| match sanitize_file_name(input) {
            Ok(name) => json!({ "input": input, "ok": name }),
            Err(error) => json!({ "input": input, "error": format!("{error:?}") }),
        })
        .collect();

    // Whole offers: the limits on one offer, before anyone is asked.
    let digest = [0u8; 32];
    let long = "n".repeat(MAX_NAME_BYTES);
    let offers: Vec<OfferCase> = vec![
        ("one_file", vec![(vec!["a.txt".into()], 1)]),
        ("no_files", vec![]),
        (
            "hundred_files",
            (0..100).map(|n| (vec![format!("f{n}")], 1)).collect(),
        ),
        (
            "hundred_and_one_files",
            (0..101).map(|n| (vec![format!("f{n}")], 1)).collect(),
        ),
        (
            "exactly_2_gib",
            vec![(vec!["a".into()], 1 << 30), (vec!["b".into()], 1 << 30)],
        ),
        (
            "over_2_gib",
            vec![
                (vec!["a".into()], 1 << 30),
                (vec!["b".into()], (1 << 30) + 1),
            ],
        ),
        (
            "sizes_overflow",
            vec![(vec!["a".into()], u64::MAX), (vec!["b".into()], u64::MAX)],
        ),
        ("hostile_file_name", vec![(vec!["..".into()], 1)]),
        (
            "hostile_folder_name",
            vec![(vec!["ok".into(), "..".into(), "a".into()], 1)],
        ),
        (
            "reserved_folder_name",
            vec![(vec!["nul.txt".into(), "a".into()], 1)],
        ),
        (
            "names_are_trimmed",
            vec![(vec![" Photos.".into(), "a.txt ".into()], 1)],
        ),
        (
            "seven_folders",
            vec![(
                (0..7)
                    .map(|n| format!("d{n}"))
                    .chain(["f".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "eight_folders",
            vec![(
                (0..8)
                    .map(|n| format!("d{n}"))
                    .chain(["f".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "path_too_long",
            vec![(
                vec![long.clone(); 6]
                    .into_iter()
                    .chain(["f.txt".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "path_just_fits",
            vec![(
                vec![long.clone(); 5]
                    .into_iter()
                    .chain(["f.txt".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "too_big_before_bad_name",
            vec![(vec!["..".into()], 3 << 30)],
        ),
        (
            "bad_name_before_too_deep",
            vec![(
                (0..8)
                    .map(|n| format!("d{n}"))
                    .chain(["..".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "too_deep_before_bad_folder",
            vec![(
                (0..8)
                    .map(|_| "..".to_string())
                    .chain(["f".to_string()])
                    .collect(),
                1,
            )],
        ),
        (
            "two_files_same_name",
            vec![(vec!["a.txt".into()], 3), (vec!["a.txt".into()], 3)],
        ),
        (
            "folder_and_file",
            vec![
                (vec!["top.txt".into()], 1),
                (vec!["Photos".into(), "2026".into(), "a.jpg".into()], 2),
            ],
        ),
    ];
    let offer_cases: Vec<Value> = offers
        .into_iter()
        .map(|(name, files)| {
            let abilities = grants(Some(Ability::Files));
            let mut rules = QuickSend::new(Limits::default());
            let offered: Vec<_> = files
                .iter()
                .map(|(path, size)| {
                    let mut dir = path.clone();
                    let file_name = dir.pop().unwrap();
                    openplay_abilities::quick_send::FileOffer { dir, name: file_name, size: *size, sha256: digest }
                })
                .collect();
            let result = match rules.offer(&abilities, DEVICE, NAME, &offered, Millis(0)) {
                Ok(offer) => json!({
                    "text": offer.text,
                    "files": offer.files.iter().map(|(p, s)| json!([p, s])).collect::<Vec<_>>(),
                    "total_bytes": offer.total_bytes,
                }),
                Err(error) => json!({ "error": format!("{error:?}") }),
            };
            json!({
                "name": name,
                "files": files.iter().map(|(p, s)| json!({ "path": p, "size": s })).collect::<Vec<_>>(),
                "result": result,
            })
        })
        .collect();

    let limits = Limits::default();
    write_or_compare(
        "file_names.json",
        json!({
            "about": "sanitize_file_name (crates/abilities/openplay-abilities/src/quick_send/name.rs): `ok` is the name kept, `error` the NameError. \
                      `offers`: QuickSend::offer with Limits::default() for a device that holds the Files grant, display name \"Laptop\"; \
                      each `path` is folders then the file name; every sha256 is zero. `result` is the prompt (text, shown paths, total) \
                      or the OfferError, written as Rust's Debug (FileName(PathLike)).",
            "max_name_bytes": MAX_NAME_BYTES,
            "limits": {
                "max_files": limits.max_files,
                "max_total_bytes": limits.max_total_bytes,
                "max_name_bytes": limits.max_name_bytes,
                "max_depth": limits.max_depth,
                "max_path_bytes": limits.max_path_bytes,
                "stall_ms": limits.stall_ms,
            },
            "cases": cases,
            "offers": offer_cases,
        }),
    );
}

// ── Whole transfers ──

fn receiver_event(event: ReceiverEvent) -> Value {
    match event {
        ReceiverEvent::Nothing => json!("nothing"),
        ReceiverEvent::Offer(offer) => json!({ "offer": {
            "text": offer.text,
            "files": offer.files.iter().map(|(p, s)| json!([p, s])).collect::<Vec<_>>(),
            "total_bytes": offer.total_bytes,
        }}),
        ReceiverEvent::FileSaved { index } => json!({ "file_saved": index }),
        ReceiverEvent::Done { files } => json!({ "done": files }),
        ReceiverEvent::Cancelled => json!("cancelled"),
        ReceiverEvent::Failed(code) => json!({ "failed": serde_json::to_value(code).unwrap() }),
        ReceiverEvent::CloseChannel => json!("close_channel"),
    }
}

fn sender_event(event: SenderEvent) -> Value {
    match event {
        SenderEvent::Nothing => json!("nothing"),
        SenderEvent::Accepted => json!("accepted"),
        SenderEvent::Declined => json!("declined"),
        SenderEvent::Done => json!("done"),
        SenderEvent::Cancelled => json!("cancelled"),
        SenderEvent::Failed(code) => json!({ "failed": serde_json::to_value(code).unwrap() }),
        SenderEvent::CloseChannel => json!("close_channel"),
    }
}

/// Every name in `dir`, relative to it, sorted, with the contents' SHA-256.
fn listing(dir: &Path) -> Vec<Value> {
    fn walk(root: &Path, at: &Path, out: &mut Vec<(String, Option<String>)>) {
        for entry in fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let shown = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                out.push((format!("{shown}/"), None));
                walk(root, &path, out);
            } else {
                out.push((shown, Some(hex(&Sha256::digest(fs::read(&path).unwrap())))));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out.into_iter()
        .map(|(name, sha)| match sha {
            Some(sha) => json!({ "name": name, "sha256": sha }),
            None => json!({ "name": name }),
        })
        .collect()
}

/// Bytes that are not all the same, so a shifted or repeated chunk shows.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) ^ (i >> 8) as u8)
        .collect()
}

/// A real Sender against a real Receiver. Every frame each end writes is
/// handed to the other at once, in order. `allow` is the person's answer.
fn transfer(name: &str, tree: &[(&str, Vec<u8>)], allow: bool) -> Value {
    let source = tempfile::tempdir().unwrap();
    let mut tops: Vec<PathBuf> = Vec::new();
    for (rel, bytes) in tree {
        let path = source.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let top = source.path().join(rel.split('/').next().unwrap());
        if !tops.contains(&top) {
            tops.push(top);
        }
    }
    let plan = SendPlan::from_paths(&tops).unwrap();
    let mut sender = Sender::new(plan);
    let target = tempfile::tempdir().unwrap();
    let abilities = grants(Some(Ability::Files));
    let mut rules = QuickSend::new(Limits::default());
    let mut receiver = Receiver::new(target.path(), DEVICE, NAME);
    let mut log: Vec<Value> = Vec::new();
    while let Some(frame) = sender.next_frame().unwrap() {
        let event = receiver.on_frame(&mut rules, &abilities, &frame, Millis(0));
        let offered = matches!(event, ReceiverEvent::Offer(_));
        log.push(json!({ "from": "sender", "frame": blob(&frame), "receiver_event": receiver_event(event) }));
        if offered {
            let event = receiver.decide(&mut rules, &abilities, allow, Millis(0));
            log.push(json!({ "decide": allow, "receiver_event": receiver_event(event) }));
        }
        for back in receiver.take_outgoing() {
            let event = sender.on_frame(&back);
            log.push(json!({ "from": "receiver", "frame": blob(&back), "sender_event": sender_event(event) }));
        }
    }
    json!({
        "name": name,
        "allow": allow,
        "files": tree.iter().map(|(rel, bytes)| json!({ "path": rel, "content": blob(bytes) })).collect::<Vec<_>>(),
        "log": log,
        "sender_over": sender.is_over(),
        "receiver_over": receiver.is_over(),
        "saved": listing(target.path()),
    })
}

enum Step {
    Frame(Vec<u8>),
    Decide(bool),
    Tick(u64),
    Cancel,
}

/// A Receiver given frames by hand, as a peer that does not keep the rules would.
fn receiver_script(name: &str, steps: Vec<Step>) -> Value {
    let target = tempfile::tempdir().unwrap();
    let abilities = grants(Some(Ability::Files));
    let mut rules = QuickSend::new(Limits::default());
    let mut receiver = Receiver::new(target.path(), DEVICE, NAME);
    let mut now = 0u64;
    let log: Vec<Value> = steps
        .into_iter()
        .map(|step| {
            let (input, event) = match step {
                Step::Frame(frame) => {
                    let event = receiver.on_frame(&mut rules, &abilities, &frame, Millis(now));
                    (json!({ "frame": blob(&frame) }), receiver_event(event))
                }
                Step::Decide(allow) => (
                    json!({ "decide": allow }),
                    receiver_event(receiver.decide(&mut rules, &abilities, allow, Millis(now))),
                ),
                Step::Tick(at) => {
                    now = at;
                    (
                        json!({ "tick_ms": at }),
                        receiver_event(receiver.tick(&mut rules, Millis(now))),
                    )
                }
                Step::Cancel => {
                    receiver.cancel(&mut rules);
                    (json!({ "cancel": true }), json!("nothing"))
                }
            };
            let out: Vec<Value> = receiver.take_outgoing().iter().map(|f| blob(f)).collect();
            json!({ "input": input, "event": event, "outgoing": out })
        })
        .collect();
    json!({
        "name": name,
        "log": log,
        "receiver_over": receiver.is_over(),
        "busy": rules.is_busy(),
        "saved": listing(target.path()),
    })
}

fn control(control: Control) -> Vec<u8> {
    Frame::Control(control).encode().unwrap()
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn one_file_offer(path: &[&str], content: &[u8]) -> Vec<Step> {
    vec![
        Step::Frame(control(Control::OfferPart {
            z: Vec::new(),
            v: FRAME_VERSION,
            seq: 0,
            files: vec![FileEntry {
                path: path.iter().map(|p| p.to_string()).collect(),
                size: content.len() as u64,
                sha256: sha(content),
            }],
        })),
        Step::Frame(control(Control::OfferEnd {
            count: 1,
            total: content.len() as u64,
        })),
    ]
}

fn with(mut first: Vec<Step>, rest: Vec<Step>) -> Vec<Step> {
    first.extend(rest);
    first
}

#[test]
fn files_transfer_fixtures() {
    let many: Vec<(String, Vec<u8>)> = (0..90)
        .map(|n| {
            (
                format!("many/{n:03}-{}.bin", "n".repeat(150)),
                vec![n as u8],
            )
        })
        .collect();
    let many_ref: Vec<(&str, Vec<u8>)> =
        many.iter().map(|(p, b)| (p.as_str(), b.clone())).collect();
    let transfers = vec![
        transfer(
            "one_small_file",
            &[("hello.txt", b"hello world".to_vec())],
            true,
        ),
        transfer("an_empty_file", &[("empty.bin", Vec::new())], true),
        transfer(
            "files_and_a_folder",
            &[
                ("a.txt", pattern(MAX_DATA_BYTES + 100, 1)),
                ("Photos/2026/b.jpg", pattern(MAX_DATA_BYTES + 5, 2)),
                ("Photos/c.txt", b"c".to_vec()),
            ],
            true,
        ),
        transfer(
            "acks_on_a_bigger_file",
            &[("big.bin", vec![b'z'; ACK_EVERY_BYTES as usize * 2 + 3])],
            true,
        ),
        transfer("declined", &[("no.txt", b"no".to_vec())], false),
        transfer("an_offer_in_two_parts", &many_ref, true),
    ];

    let content = b"12345";
    let digest = sha(content);
    let entry_for = |path: &str, size: u64| FileEntry {
        path: vec![path.to_string()],
        size,
        sha256: digest,
    };
    let accept_and_begin = || {
        vec![
            Step::Decide(true),
            Step::Frame(control(Control::FileBegin { index: 0 })),
        ]
    };
    let scripts = vec![
        receiver_script(
            "happy",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"123")),
                        Step::Frame(data(b"45")),
                        Step::Frame(control(Control::FileEnd { index: 0 })),
                    ],
                ),
            ),
        ),
        receiver_script(
            "overrun",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"123")),
                        Step::Frame(data(b"456")),
                        Step::Frame(data(b"x")),
                    ],
                ),
            ),
        ),
        receiver_script(
            "short",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"123")),
                        Step::Frame(control(Control::FileEnd { index: 0 })),
                    ],
                ),
            ),
        ),
        receiver_script(
            "bad_checksum",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"12346")),
                        Step::Frame(control(Control::FileEnd { index: 0 })),
                    ],
                ),
            ),
        ),
        receiver_script(
            "data_before_accept",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Frame(data(b"1"))],
            ),
        ),
        receiver_script(
            "file_begin_before_accept",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Frame(control(Control::FileBegin { index: 0 }))],
            ),
        ),
        receiver_script(
            "data_before_file_begin",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Decide(true), Step::Frame(data(b"1"))],
            ),
        ),
        receiver_script(
            "wrong_file_index",
            with(
                one_file_offer(&["a.txt"], content),
                vec![
                    Step::Decide(true),
                    Step::Frame(control(Control::FileBegin { index: 1 })),
                ],
            ),
        ),
        receiver_script(
            "wrong_file_end_index",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(content)),
                        Step::Frame(control(Control::FileEnd { index: 1 })),
                    ],
                ),
            ),
        ),
        receiver_script(
            "second_file_begin",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![Step::Frame(control(Control::FileBegin { index: 0 }))],
                ),
            ),
        ),
        receiver_script(
            "file_end_without_begin",
            with(
                one_file_offer(&["a.txt"], content),
                vec![
                    Step::Decide(true),
                    Step::Frame(control(Control::FileEnd { index: 0 })),
                ],
            ),
        ),
        receiver_script(
            "declined",
            with(
                one_file_offer(&["a.txt"], content),
                vec![
                    Step::Decide(false),
                    Step::Frame(control(Control::FileBegin { index: 0 })),
                ],
            ),
        ),
        receiver_script(
            "decide_twice",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Decide(true), Step::Decide(false)],
            ),
        ),
        receiver_script("decide_before_offer", vec![Step::Decide(true)]),
        receiver_script(
            "hostile_name",
            one_file_offer(&["../../etc/passwd"], content),
        ),
        receiver_script("hostile_folder", one_file_offer(&["..", "a.txt"], content)),
        receiver_script("reserved_name", one_file_offer(&["CON"], content)),
        receiver_script(
            "empty_path",
            vec![Step::Frame(control(Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: 0,
                files: vec![FileEntry {
                    path: vec![],
                    size: 1,
                    sha256: digest,
                }],
            }))],
        ),
        receiver_script(
            "count_mismatch",
            vec![
                Step::Frame(control(Control::OfferPart {
                    z: Vec::new(),
                    v: FRAME_VERSION,
                    seq: 0,
                    files: vec![entry_for("a", 5)],
                })),
                Step::Frame(control(Control::OfferEnd { count: 2, total: 5 })),
            ],
        ),
        receiver_script(
            "total_mismatch",
            vec![
                Step::Frame(control(Control::OfferPart {
                    z: Vec::new(),
                    v: FRAME_VERSION,
                    seq: 0,
                    files: vec![entry_for("a", 5)],
                })),
                Step::Frame(control(Control::OfferEnd { count: 1, total: 6 })),
            ],
        ),
        receiver_script(
            "total_overflow",
            vec![
                Step::Frame(control(Control::OfferPart {
                    z: Vec::new(),
                    v: FRAME_VERSION,
                    seq: 0,
                    files: vec![entry_for("a", u64::MAX), entry_for("b", 1)],
                })),
                Step::Frame(control(Control::OfferEnd { count: 2, total: 0 })),
            ],
        ),
        receiver_script(
            "empty_offer",
            vec![Step::Frame(control(Control::OfferEnd {
                count: 0,
                total: 0,
            }))],
        ),
        receiver_script(
            "seq_skipped",
            vec![Step::Frame(control(Control::OfferPart {
                z: Vec::new(),
                v: FRAME_VERSION,
                seq: 1,
                files: vec![entry_for("a", 5)],
            }))],
        ),
        receiver_script(
            "offer_part_after_end",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Frame(control(Control::OfferPart {
                    z: Vec::new(),
                    v: FRAME_VERSION,
                    seq: 1,
                    files: vec![],
                }))],
            ),
        ),
        receiver_script(
            "sender_sends_accept",
            vec![Step::Frame(control(Control::Accept { z: None }))],
        ),
        receiver_script(
            "sender_sends_fail",
            vec![Step::Frame(control(Control::Fail {
                reason: FailCode::Disk,
            }))],
        ),
        receiver_script("unreadable_frame", vec![Step::Frame(b"\x01{}".to_vec())]),
        receiver_script(
            "cancel_while_offered",
            with(
                one_file_offer(&["a.txt"], content),
                vec![
                    Step::Frame(control(Control::Cancel)),
                    Step::Frame(control(Control::Cancel)),
                ],
            ),
        ),
        receiver_script(
            "cancel_while_receiving",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"12")),
                        Step::Frame(control(Control::Cancel)),
                    ],
                ),
            ),
        ),
        receiver_script(
            "cancel_here",
            with(
                one_file_offer(&["a.txt"], content),
                with(accept_and_begin(), vec![Step::Cancel, Step::Cancel]),
            ),
        ),
        receiver_script(
            "stalled",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(b"1")),
                        Step::Tick(59_999),
                        Step::Tick(60_000),
                        Step::Frame(data(b"2")),
                    ],
                ),
            ),
        ),
        receiver_script(
            "offer_waits_for_ever",
            with(
                one_file_offer(&["a.txt"], content),
                vec![Step::Tick(u64::MAX), Step::Decide(true)],
            ),
        ),
        receiver_script(
            "frames_after_done",
            with(
                one_file_offer(&["a.txt"], content),
                with(
                    accept_and_begin(),
                    vec![
                        Step::Frame(data(content)),
                        Step::Frame(control(Control::FileEnd { index: 0 })),
                        Step::Frame(control(Control::Cancel)),
                    ],
                ),
            ),
        ),
    ];

    write_or_compare(
        "files_transfer.json",
        json!({
            "about": "Bytes are lower-case hex, or {prefix, repeat, length} for long runs. Whole Quick Send transfers (quick_send/send.rs, receive.rs, transfer.rs). `transfers`: SendPlan::from_paths over the top \
                      names of `files` (folders sorted by name), a Sender and a Receiver (Limits::default(), device \"dev\", display name \
                      \"Laptop\", time 0). The driver: take the sender's next frame until there is none; give each to the receiver; on \
                      an offer, decide `allow` at once; then give every frame the receiver wrote back to the sender, in order. `saved` lists \
                      the receiving folder afterwards (folders end in /). `scripts`: a Receiver given steps by hand; `outgoing` is what it \
                      wrote back after each step; `tick_ms` sets the clock (it stays for later steps).",
            "transfers": transfers,
            "scripts": scripts,
        }),
    );
}

#[test]
fn blob_round_trips() {
    let unblob = |v: &Value| match v {
        Value::String(text) => unhex(text),
        _ => {
            let mut out = unhex(v["prefix"].as_str().unwrap());
            let unit = unhex(v["repeat"].as_str().unwrap());
            out.extend(
                unit.iter()
                    .cycle()
                    .take(v["length"].as_u64().unwrap() as usize),
            );
            out
        }
    };
    let mut framed = vec![0x02];
    framed.extend(vec![b'x'; 1000]);
    for bytes in [
        vec![0, 1, 254, 255],
        vec![7; 300],
        framed,
        "é".repeat(200).into_bytes(),
        pattern(500, 1),
    ] {
        assert_eq!(unblob(&blob(&bytes)), bytes);
    }
}

/// The compressed format (`docs/quick-send-compression.md`): what a
/// compressing `Sender` writes for one small block, and what a `Receiver`
/// does with frames it must refuse. In its own file: the Kotlin port does not
/// read it until it can unpack.
#[test]
fn compressed_block_fixtures() {
    let plain: Vec<u8> = b"the quick brown fox jumps over the lazy dog\n".repeat(20);
    let source = tempfile::tempdir().unwrap();
    let file = source.path().join("a.txt");
    fs::write(&file, &plain).unwrap();
    let mut sender = Sender::compressing(SendPlan::from_paths(&[file]).unwrap());
    let mut offer = Vec::new();
    while let Some(frame) = sender.next_frame().unwrap() {
        offer.push(frame);
    }
    let accept = Frame::Control(Control::Accept {
        z: Some(COMPRESSION_NAME.into()),
    })
    .encode()
    .unwrap();
    assert_eq!(sender.on_frame(&accept), SenderEvent::Accepted);
    let begin = sender.next_frame().unwrap().unwrap();
    assert!(sender.next_frame().unwrap().is_none());
    let job = sender.take_block().unwrap();
    sender.block_ready(job.compress());
    let block = sender.next_frame().unwrap().unwrap();
    assert_eq!(block[0], BLOCK_FRAME_TYPE);

    // What a receiver that agreed, or did not, does with one frame.
    let answer = |agreed: bool, frame: &[u8]| -> String {
        let dir = tempfile::tempdir().unwrap();
        let abilities = grants(Some(Ability::Files));
        let mut rules = QuickSend::new(Limits::default());
        let mut receiver = Receiver::new(dir.path(), DEVICE, NAME);
        for part in &offer {
            let mut part = part.clone();
            if !agreed {
                let text = String::from_utf8(part).unwrap();
                part = text.replace(r#","z":["ppmo2"]"#, "").into_bytes();
            }
            receiver.on_frame(&mut rules, &abilities, &part, Millis(0));
        }
        receiver.decide(&mut rules, &abilities, true, Millis(0));
        receiver.on_frame(&mut rules, &abilities, &begin, Millis(0));
        let event = receiver.on_frame(&mut rules, &abilities, frame, Millis(0));
        format!("{event:?}")
    };
    let changed = |at: usize, value: u8| {
        let mut frame = block.clone();
        frame[at] = value;
        frame
    };
    let cases = [
        ("whole", true, block.clone()),
        ("not_agreed", false, block.clone()),
        ("unknown_kind", true, changed(1, 2)),
        ("plain_len_over_the_file", true, changed(5, 4)),
        ("cut_short", true, block[..block.len() - 1].to_vec()),
        ("damaged", true, changed(10, !block[10])),
    ];
    let cases: Vec<Value> = cases
        .iter()
        .map(|(name, agreed, frame)| {
            json!({ "name": name, "agreed": agreed, "frame": hex(frame), "event": answer(*agreed, frame) })
        })
        .collect();

    write_or_compare(
        "files_blocks.json",
        json!({
            "name": COMPRESSION_NAME,
            "frame_type": BLOCK_FRAME_TYPE,
            "block_bytes": BLOCK_BYTES,
            "offer": offer.iter().map(|f| hex(f)).collect::<Vec<_>>(),
            "accept": hex(&accept),
            "plain": blob(&plain),
            "cases": cases,
        }),
    );
}
