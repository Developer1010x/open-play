//! Shared Reach vectors in `fixtures/reach/`, which the Kotlin port
//! (`android/core-reach`) must also pass (see `fixtures/README.md`).
//!
//! Each test builds its file from what the code does now and compares it with
//! the saved one, so a change to the ID, the relay messages or the relay address
//! without new fixtures fails here.
//! `OPENPLAY_WRITE_FIXTURES=1 cargo test -p openplay-reach fixtures` writes the
//! files instead.

use crate::id::ReachId;
use crate::message::{
    ConnectRequest, Refusal, RelayMessage, CONNECT_PATH, MAX_FRAME_BYTES, MAX_ID_TTL, PARK_PATH,
    PING_INTERVAL,
};
use crate::RelayAddress;
use serde_json::{json, Value};
use std::path::PathBuf;

/// Writes `fixtures/<name>` in regenerate mode, else fails if it differs from `fresh`.
fn check_fixture(name: &str, fresh: Value) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures")
        .join(name);
    let regenerate = format!(
        "OPENPLAY_WRITE_FIXTURES=1 cargo test -p {} fixtures",
        env!("CARGO_PKG_NAME")
    );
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
    let detail = match (0..).find(|&i| saved_cases.get(i) != fresh_cases.get(i)) {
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

/// A fixed sequence of IDs from a tiny generator, so the file never changes by chance.
fn fixed_ids() -> Vec<[u8; 10]> {
    let mut ids = vec![
        [0; 10],
        [31; 10],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 16],
        [1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        [0, 1, 10, 11, 0, 1, 12, 13, 0, 1],
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        [22, 23, 24, 25, 26, 27, 28, 29, 30, 31],
    ];
    let mut state: u32 = 0x1234_5678;
    for _ in 0..40 {
        ids.push(std::array::from_fn(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            u8::try_from((state >> 16) & 31).unwrap()
        }));
    }
    ids
}

#[test]
fn fixtures_ids() {
    let mut cases = Vec::new();
    for values in fixed_ids() {
        let id = ReachId(values);
        cases.push(json!({ "values": values.to_vec(), "text": id.to_text() }));
    }

    let good = ReachId([0, 1, 10, 11, 0, 1, 12, 13, 0, 1]).to_text();
    let other = ReachId([7, 3, 30, 2, 19, 5, 0, 31, 8, 14]).to_text();
    let mut typed: Vec<String> = vec![
        good.clone(),
        good.to_lowercase(),
        good.replace('-', ""),
        good.replace('-', " "),
        format!("  {good}\t\n"),
        good.replace('0', "O"),
        good.replace('0', "o"),
        good.replace('1', "I"),
        good.replace('1', "l"),
        good.replace('1', "L"),
        good.replace('-', "--"),
        format!("-{good}-"),
        good.replace('-', "\u{a0}"),
        good.replace('-', "\u{2003}"),
        good.replace('-', "\u{2010}"),
        // Rust's `char::is_whitespace` (Unicode White_Space), edge by edge.
        good.replace('-', "\u{b}"),
        good.replace('-', "\u{85}"),
        good.replace('-', "\u{1680}"),
        good.replace('-', "\u{2000}"),
        good.replace('-', "\u{200a}"),
        good.replace('-', "\u{2028}"),
        good.replace('-', "\u{2029}"),
        good.replace('-', "\u{202f}"),
        good.replace('-', "\u{205f}"),
        good.replace('-', "\u{3000}"),
        good.replace('-', "\u{180e}"),
        good.replace('-', "\u{200b}"),
        good.replace('-', "\u{feff}"),
        good.replace('-', "\u{1c}"),
        // Not ASCII, but upper or lower case of an ASCII letter in some table.
        good.replace('1', "\u{131}"),
        good.replace('1', "\u{130}"),
        good.replace('A', "\u{ff21}"),
        good.replace('-', "_"),
        good.replace('-', "."),
        other.clone(),
        String::new(),
        "-".into(),
        "   ".into(),
        "0000-0000-000".into(),
        "0000-0000-001".into(),
        "0000-0000-00".into(),
        "0000-0000-0000".into(),
        "UUUU-UUUU-UUU".into(),
        "uuuu-uuuu-uuu".into(),
        "éééé-éééé-ééé".into(),
        "０000-0000-000".into(),
        format!("{good}0"),
        good[1..].to_string(),
        "ZZZZ-ZZZZ-ZZZ".into(),
        "0000-0000-0G5".into(),
        "0000-0000-0g5".into(),
        "0000-0000-0G6".into(),
    ];
    // Every single wrong character and one swap, at each position, of one ID.
    let plain: Vec<char> = other.replace('-', "").chars().collect();
    for at in 0..plain.len() {
        let mut wrong = plain.clone();
        wrong[at] = if wrong[at] == 'Z' { 'Y' } else { 'Z' };
        typed.push(wrong.into_iter().collect());
        if at > 0 && plain[at] != plain[at - 1] {
            let mut swapped = plain.clone();
            swapped.swap(at, at - 1);
            typed.push(swapped.into_iter().collect());
        }
    }
    let parsed: Vec<Value> = typed
        .into_iter()
        .map(|text| match text.parse::<ReachId>() {
            Ok(id) => json!({ "typed": text, "ok": id.to_text() }),
            Err(e) => json!({ "typed": text, "error": e.to_string() }),
        })
        .collect();

    check_fixture(
        "reach/ids.json",
        json!({
            "about": "Reach IDs: `cases` gives the 10 values (0..31) and to_text(); \
                      `parsed` gives ReachId::from_str of typed text, `ok` with to_text() \
                      or `error` with Rust's message.",
            "alphabet": "0123456789ABCDEFGHJKMNPQRSTVWXYZ",
            "debug_of_first_case": format!("{:?}", ReachId(fixed_ids()[0])),
            "cases": cases,
            "parsed": parsed,
        }),
    );
}

#[test]
fn fixtures_messages() {
    let written: Vec<Value> = [
        RelayMessage::Parked {
            id: "0000-0000-000".into(),
            ttl_secs: 900,
        },
        RelayMessage::Parked {
            id: ReachId([0, 1, 10, 11, 0, 1, 12, 13, 0, 1]).to_text(),
            ttl_secs: MAX_ID_TTL.as_secs(),
        },
        RelayMessage::Paired(true),
        RelayMessage::Paired(false),
        RelayMessage::Error(Refusal::No),
        RelayMessage::Error(Refusal::Busy),
        RelayMessage::Error(Refusal::Expired),
    ]
    .iter()
    .map(|m| json!({ "wire": serde_json::to_string(m).unwrap(), "message": describe(m) }))
    .collect();

    let inputs = [
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":900}}"#,
        r#" { "parked" : { "ttl_secs" : 1 , "id" : "x" } } "#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":900,"extra":1}}"#,
        r#"{"parked":{"id":"0000-0000-000"}}"#,
        r#"{"parked":{"ttl_secs":900}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":-1}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":1.0}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":1e3}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":"900"}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":18446744073709551615}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":18446744073709551616}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":86401}}"#,
        r#"{"parked":{"id":"0000-0000-000","id":"0000-0000-000","ttl_secs":9}}"#,
        r#"{"parked":{"id":null,"ttl_secs":900}}"#,
        r#"{"parked":["0000-0000-000",900]}"#,
        r#"{"parked":null}"#,
        r#"{"parked":["0000-0000-000",900,1]}"#,
        r#"{"parked":["0000-0000-000"]}"#,
        r#"{"parked":[]}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":900,"ttl_secs":900}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":0}}"#,
        r#"{"parked":{"id":"","ttl_secs":900}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":900,"extra":{"deep":[1,2,{"a":null}]}}}"#,
        r#"{"parked":{"id":"0000-0000-000","ttl_secs":0900}}"#,
        r#"{"paired":true}"#,
        r#"{"paired":false}"#,
        r#"{"paired":1}"#,
        r#"{"paired":"true"}"#,
        r#"{"paired":null}"#,
        r#"{"paired":true,"paired":true}"#,
        r#"{"paired":true,"error":"no"}"#,
        r#"{"error":"no"}"#,
        r#"{"error":"busy"}"#,
        r#"{"error":"expired"}"#,
        r#"{"error":"No"}"#,
        r#"{"error":"nope"}"#,
        r#"{"error":0}"#,
        r#"{"error":{"no":null}}"#,
        r#"{"error":{"no":null,"busy":null}}"#,
        r#"{"error":{"no":1}}"#,
        r#"{"error":{}}"#,
        r#"{"error":["no"]}"#,
        r#"{"paired":true,"paired":false}"#,
        r#"{"paired":{"true":null}}"#,
        r#"{"paired":[true]}"#,
        "{\"paired\":true}\n",
        "{\"paired\":true}\u{b}",
        r#""paired""#,
        r#"{"unknown":true}"#,
        r#"{}"#,
        r#"[]"#,
        r#"null"#,
        r#""#,
        r#"{"paired":true} x"#,
        r#"{"paired":true,}"#,
        "{\"error\":\"n\\u006f\"}",
        "\u{feff}{\"paired\":true}",
    ];
    let read: Vec<Value> = inputs
        .iter()
        .map(|input| match serde_json::from_str::<RelayMessage>(input) {
            Ok(m) => json!({ "input": input, "ok": describe(&m) }),
            Err(_) => json!({ "input": input, "ok": null }),
        })
        .collect();

    let good = ReachId([0, 1, 10, 11, 0, 1, 12, 13, 0, 1]).to_text();
    let request = serde_json::to_string(&ConnectRequest { id: good.clone() }).unwrap();
    let requests: Vec<Value> = [
        request.clone(),
        format!(r#"{{"id":"{}"}}"#, good.to_lowercase()),
        format!(r#"{{"id":"{}","more":1}}"#, good),
        format!(r#"{{"id":"{}","id":"{}"}}"#, good, good),
        r#"{"id":"0000-0000-001"}"#.into(),
        r#"{"id":7}"#.into(),
        r#"{}"#.into(),
        "0000-0000-000".into(),
        String::new(),
    ]
    .into_iter()
    .map(|input| {
        let id = ConnectRequest::parse(&input).map(|id| id.to_text());
        json!({ "input": input, "id": id })
    })
    .collect();

    check_fixture(
        "reach/messages.json",
        json!({
            "about": "Relay control messages. `written`: serde_json::to_string of each \
                      RelayMessage. `read`: serde_json::from_str::<RelayMessage>, `ok` null \
                      when refused. `connect_request`: what a sender sends, and \
                      ConnectRequest::parse of inputs (`id` null when refused).",
            "park_path": PARK_PATH,
            "connect_path": CONNECT_PATH,
            "max_frame_bytes": MAX_FRAME_BYTES,
            "max_id_ttl_secs": MAX_ID_TTL.as_secs(),
            "ping_interval_secs": PING_INTERVAL.as_secs(),
            "written": written,
            "read": read,
            "connect_request": { "for": good, "wire": request, "parse": requests },
        }),
    );
}

#[test]
fn fixtures_addresses() {
    let typed = [
        "relay.example.org",
        " relay.example.org:8443 ",
        "wss://relay.example.org/",
        "wss://relay.example.org",
        "wss://relay.example.org:443",
        "WSS://Relay.Example.ORG",
        "relay.example.org:0",
        "relay.example.org:65535",
        "relay.example.org:65536",
        "ws://127.0.0.1:9000",
        "ws://127.0.0.1",
        "ws://127.0.0.1:80",
        "ws://127.255.255.254:9000",
        "ws://[::1]:9000",
        "ws://[0:0:0:0:0:0:0:1]:9000",
        "wss://[::1]",
        "wss://192.168.1.4",
        "",
        "   ",
        "ws://relay.example.org",
        "ws://localhost:9000",
        "ws://192.168.1.4:9000",
        "ws://127.0.0.1.example.org",
        "ws://[::2]:9000",
        "https://relay.example.org",
        "http://127.0.0.1:9000",
        "wss://user:secret@relay.example.org",
        "wss://user@relay.example.org",
        "wss://relay.example.org/park",
        "wss://relay.example.org?x=1",
        "wss://relay.example.org/?x=1",
        "wss://relay.example.org#top",
        "wss://",
        "wss:///path",
        "relay example.org",
        "relay.example.org:port",
    ];
    let cases: Vec<Value> = typed
        .iter()
        .map(|text| match text.parse::<RelayAddress>() {
            Ok(address) => json!({ "typed": text, "ok": address.to_string() }),
            Err(e) => json!({ "typed": text, "error": e.to_string() }),
        })
        .collect();
    check_fixture(
        "reach/addresses.json",
        json!({
            "about": "RelayAddress::from_str of what a user types: `ok` with the address \
                      shown, or `error` with Rust's message. A port may refuse more than \
                      Rust only for the inputs it names.",
            "cases": cases,
        }),
    );
}

fn describe(message: &RelayMessage) -> Value {
    match message {
        RelayMessage::Parked { id, ttl_secs } => {
            json!({ "kind": "parked", "id": id, "ttl_secs": ttl_secs })
        }
        RelayMessage::Paired(value) => json!({ "kind": "paired", "value": value }),
        RelayMessage::Error(refusal) => json!({
            "kind": "error",
            "refusal": serde_json::to_value(refusal).unwrap(),
        }),
    }
}
