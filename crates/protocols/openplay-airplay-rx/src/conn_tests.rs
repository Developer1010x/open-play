//! The connection state machine against a test device and a fake Allow
//! screen: the gate's rules, the patch 0003 rules, and hostile requests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ed25519_dalek::SigningKey;
use plist::Value;
use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};
use tokio::sync::oneshot;

use crate::conn::{Conn, Display, Outcome, Ports};
use crate::fairplay::FairPlay;
use crate::gate::{Admission, Ask, Gate};
use crate::pairing::pin::{client_open_step3, client_step3};
use crate::pairing::srp::client;
use crate::pairing::verify;
use crate::pairing::{stream_key, Identity};
use crate::rtsp::{parse, Request, Response};
use crate::txt::ServiceInfo;

#[derive(Default)]
struct Fake {
    events: Mutex<Vec<String>>,
    code: Mutex<Option<String>>,
    remembered: Mutex<HashMap<[u8; 32], String>>,
    cleared: Mutex<Vec<u64>>,
}

impl Admission for Fake {
    fn ask(&self, ask: Ask, _reply: oneshot::Sender<bool>) {
        self.events
            .lock()
            .unwrap()
            .push(format!("ask {:?}", ask.remembered_name));
    }
    fn show_code(&self, _ticket: u64, code: &str) {
        *self.code.lock().unwrap() = Some(code.to_string());
        self.events.lock().unwrap().push("code".into());
    }
    fn clear(&self, ticket: u64) {
        self.events.lock().unwrap().push("clear".into());
        self.cleared.lock().unwrap().push(ticket);
    }
    fn remembered(&self, k: &[u8; 32]) -> Option<String> {
        self.remembered.lock().unwrap().get(k).cloned()
    }
    fn remember(&self, k: &[u8; 32], name: &str) {
        self.remembered.lock().unwrap().insert(*k, name.to_string());
        self.events.lock().unwrap().push(format!("remember {name}"));
    }
    fn cast_started(&self, _ticket: u64, name: &str) {
        self.events.lock().unwrap().push(format!("started {name}"));
    }
    fn cast_ended(&self, _ticket: u64) {
        self.events.lock().unwrap().push("ended".into());
    }
}

struct NoPorts;
impl Ports for NoPorts {
    fn timing(&mut self) -> std::io::Result<u16> {
        Ok(7011)
    }
    fn mirror(&mut self) -> std::io::Result<u16> {
        Ok(7100)
    }
    fn audio(&mut self) -> std::io::Result<(u16, u16)> {
        Ok((6000, 6001))
    }
}

struct World {
    fake: Arc<Fake>,
    gate: Gate,
    identity: Arc<Identity>,
    info: Arc<ServiceInfo>,
}

impl World {
    fn new() -> Self {
        let fake = Arc::new(Fake::default());
        Self {
            gate: Gate::new(fake.clone()),
            fake,
            identity: Arc::new(Identity::from_secret([5; 32])),
            info: Arc::new(ServiceInfo {
                name: "Board".into(),
                device_id: [1, 2, 3, 4, 5, 6],
                pk: Identity::from_secret([5; 32]).public(),
            }),
        }
    }
    fn conn(&self, id: u64) -> Conn {
        self.conn_from(id, "192.0.2.7")
    }
    fn conn_from(&self, id: u64, peer: &str) -> Conn {
        Conn::new(
            id,
            peer.into(),
            self.gate.clone(),
            self.identity.clone(),
            self.info.clone(),
            Display::default(),
        )
    }
    fn code(&self) -> String {
        self.fake
            .code
            .lock()
            .unwrap()
            .clone()
            .expect("a code was shown")
    }
    fn events(&self) -> Vec<String> {
        self.fake.events.lock().unwrap().clone()
    }
}

fn req(method: &str, uri: &str, ctype: Option<&str>, body: &[u8]) -> Request {
    let mut raw = format!(
        "{method} {uri} RTSP/1.0\r\nCSeq: 1\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(c) = ctype {
        raw.push_str(&format!("Content-Type: {c}\r\n"));
    }
    raw.push_str("\r\n");
    let mut raw = raw.into_bytes();
    raw.extend_from_slice(body);
    parse(&raw).unwrap().unwrap().0
}

fn bp(pairs: Vec<(&str, Value)>) -> Request {
    let mut d = plist::Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.into(), v);
    }
    let body = crate::bplist::to_bytes(&Value::Dictionary(d));
    req(
        "POST",
        "/pair-setup-pin",
        Some("application/x-apple-binary-plist"),
        &body,
    )
}

fn reply(o: Outcome) -> Response {
    match o {
        Outcome::Reply(r) => r,
        other => panic!("expected a reply, got {other:?}"),
    }
}

fn dict_of(r: &Response) -> plist::Dictionary {
    crate::bplist::parse(&r.body)
        .unwrap()
        .into_dictionary()
        .unwrap()
}

fn data(d: &plist::Dictionary, k: &str) -> Vec<u8> {
    d.get(k).and_then(Value::as_data).unwrap().to_vec()
}

/// A test iPhone.
struct Device {
    ed: SigningKey,
    x: [u8; 32],
    user: String,
}

impl Device {
    fn new(seed: u8) -> Self {
        Self {
            ed: SigningKey::from_bytes(&[seed; 32]),
            x: [seed.wrapping_add(100); 32],
            user: format!("AA:BB:CC:DD:EE:{seed:02X}"),
        }
    }

    /// pair-setup-pin steps 1 to 3 with `code`. Ok(()) if all three passed.
    fn pair(&self, c: &mut Conn, code: &str, server_pk: &[u8; 32]) -> Result<(), u16> {
        let r = reply(c.handle(
            &bp(vec![
                ("method", Value::String("pin".into())),
                ("user", Value::String(self.user.clone())),
            ]),
            &mut NoPorts,
        ));
        if r.status != 200 {
            return Err(r.status);
        }
        let d = dict_of(&r);
        let cl = client::respond(
            &self.user,
            code.as_bytes(),
            &data(&d, "salt"),
            &data(&d, "pk"),
            &[9; 32],
        );
        let r = reply(c.handle(
            &bp(vec![
                ("pk", Value::Data(cl.a_pub.clone())),
                ("proof", Value::Data(cl.proof.to_vec())),
            ]),
            &mut NoPorts,
        ));
        if r.status != 200 {
            return Err(r.status);
        }
        assert_eq!(
            data(&dict_of(&r), "proof"),
            cl.expected_server_proof.to_vec()
        );
        let (epk, tag) = client_step3(&cl.session_key, &self.ed.verifying_key().to_bytes());
        let r = reply(c.handle(
            &bp(vec![
                ("epk", Value::Data(epk.to_vec())),
                ("authTag", Value::Data(tag.to_vec())),
            ]),
            &mut NoPorts,
        ));
        if r.status != 200 {
            return Err(r.status);
        }
        let d = dict_of(&r);
        let (e, t): ([u8; 32], [u8; 16]) = (
            data(&d, "epk").try_into().unwrap(),
            data(&d, "authTag").try_into().unwrap(),
        );
        assert_eq!(client_open_step3(&cl.session_key, &e, &t), Some(*server_pk));
        Ok(())
    }

    /// pair-verify step 1; the outcome of step 2 and the shared secret.
    fn verify(&self, c: &mut Conn, server_pk: &[u8; 32]) -> (Outcome, Option<[u8; 32]>) {
        let hello = verify::client::hello(&self.x, &self.ed);
        let r = reply(c.handle(
            &req(
                "POST",
                "/pair-verify",
                Some("application/octet-stream"),
                &hello,
            ),
            &mut NoPorts,
        ));
        if r.body.is_empty() {
            return (Outcome::Reply(r), None);
        }
        let body: [u8; 96] = r.body.as_slice().try_into().unwrap();
        let (step2, secret) =
            verify::client::finish(&self.x, &self.ed, server_pk, &body).expect("server signature");
        (
            c.handle(
                &req(
                    "POST",
                    "/pair-verify",
                    Some("application/octet-stream"),
                    &step2,
                ),
                &mut NoPorts,
            ),
            Some(secret),
        )
    }
}

fn fp_setup(c: &mut Conn) -> Option<[u8; 16]> {
    let mut s = [0u8; 16];
    s[4] = 3;
    s[14] = 1;
    assert_eq!(
        reply(c.handle(&req("POST", "/fp-setup", None, &s), &mut NoPorts)).status,
        200
    );
    let mut h = [7u8; 164];
    h[4] = 3;
    h[12] = 1;
    assert_eq!(
        reply(c.handle(&req("POST", "/fp-setup", None, &h), &mut NoPorts)).status,
        200
    );
    let mut fp = FairPlay::new();
    fp.setup(&s).unwrap();
    fp.handshake(&h).unwrap();
    fp.decrypt(&[3u8; 72]).ok()
}

fn setup_keys(c: &mut Conn, name: &str) -> Response {
    let mut d = plist::Dictionary::new();
    d.insert("ekey".into(), Value::Data(vec![3; 72]));
    d.insert("eiv".into(), Value::Data(vec![4; 16]));
    d.insert("name".into(), Value::String(name.into()));
    let body = crate::bplist::to_bytes(&Value::Dictionary(d));
    reply(c.handle(
        &req(
            "SETUP",
            "rtsp://x/1",
            Some("application/x-apple-binary-plist"),
            &body,
        ),
        &mut NoPorts,
    ))
}

fn setup_mirror(c: &mut Conn, id: u64) -> Outcome {
    let mut s = plist::Dictionary::new();
    s.insert("type".into(), Value::Integer(110u64.into()));
    s.insert("streamConnectionID".into(), Value::Integer(id.into()));
    let mut d = plist::Dictionary::new();
    d.insert("streams".into(), Value::Array(vec![Value::Dictionary(s)]));
    let body = crate::bplist::to_bytes(&Value::Dictionary(d));
    c.handle(
        &req(
            "SETUP",
            "rtsp://x/1",
            Some("application/x-apple-binary-plist"),
            &body,
        ),
        &mut NoPorts,
    )
}

#[test]
fn a_new_device_passes_allow_then_the_code_and_mirrors() {
    let w = World::new();
    let dev = Device::new(1);
    let pk = w.identity.public();
    let mut c = w.conn(1);

    // Unknown key at pair-verify: an empty 200, and no prompt.
    let (o, _) = dev.verify(&mut c, &pk);
    assert_eq!(reply(o).status, 200);
    assert!(w.events().is_empty());

    let o = c.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert!(
        matches!(o, Outcome::ReplyThenAsk(ref r, Ask { remembered_name: None, .. }) if r.status == 200)
    );
    assert_eq!(c.decided(true), None);
    let code = w.code();
    assert_eq!(code.len(), 4);
    dev.pair(&mut c, &code, &pk).expect("right code pairs");
    assert!(c.is_verified());

    // Same connection, straight after pairing: no second Allow.
    let (o, secret) = dev.verify(&mut c, &pk);
    assert_eq!(reply(o).status, 200);
    let fp_key = fp_setup(&mut c).unwrap();
    let r = setup_keys(&mut c, "Kitchen iPhone\u{202e}");
    assert_eq!(r.status, 200);
    assert_eq!(
        dict_of(&r)
            .get("timingPort")
            .and_then(Value::as_unsigned_integer),
        Some(7011)
    );
    let Outcome::Mirror {
        reply: r,
        stream_key: k,
        stream_connection_id: id,
    } = setup_mirror(&mut c, 0xfedc_ba98_7654_3210)
    else {
        panic!("no mirror")
    };
    assert_eq!(r.status, 200);
    assert_eq!(id, 0xfedc_ba98_7654_3210);
    assert_eq!(k, stream_key(&fp_key, Some(&secret.unwrap())));
    let ev = w.events();
    assert!(
        ev.contains(&"remember Kitchen iPhone".to_string()),
        "{ev:?}"
    );
    assert!(ev.contains(&"started Kitchen iPhone".to_string()));
    c.closed();
    assert_eq!(w.events().last().map(String::as_str), Some("clear"));
    assert!(w.events().contains(&"ended".to_string()));
}

#[test]
fn one_guess_per_allow() {
    let w = World::new();
    let dev = Device::new(2);
    let pk = w.identity.public();
    let mut c = w.conn(1);
    c.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    c.decided(true);
    let code = w.code();
    let wrong = format!("{:04}", (code.parse::<u32>().unwrap() + 1) % 10_000);
    assert_eq!(dev.pair(&mut c, &wrong, &pk), Err(470));
    // The right code now is too late: the attempt is over.
    assert_eq!(dev.pair(&mut c, &code, &pk), Err(470));
    // And the gate is free for the next attempt (or someone else).
    assert!(w.gate.claim(99));
}

#[test]
fn deny_or_no_answer_means_no_code() {
    let w = World::new();
    let dev = Device::new(3);
    let pk = w.identity.public();
    let mut c = w.conn(1);
    c.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    // Before any answer, a guess is refused and ends the attempt.
    assert_eq!(dev.pair(&mut c, "0000", &pk), Err(470));
    assert!(w.fake.code.lock().unwrap().is_none());

    let mut c = w.conn(2);
    c.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert_eq!(c.decided(false), None);
    assert!(w.fake.code.lock().unwrap().is_none());
    assert_eq!(dev.pair(&mut c, "0000", &pk), Err(470));
}

#[test]
fn a_second_device_gets_busy_and_cannot_clear_the_first() {
    let w = World::new();
    let mut a = w.conn(1);
    let mut b = w.conn(2);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    let before = w.events().len();
    let r = reply(b.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts));
    assert_eq!((r.status, r.close), (409, true));
    b.closed();
    assert_eq!(w.events().len(), before, "B touched A's prompt");
    assert!(w.gate.owns(1));
    // A remembered device is busy too.
    let dev = Device::new(4);
    w.fake
        .remembered
        .lock()
        .unwrap()
        .insert(dev.ed.verifying_key().to_bytes(), "x".into());
    let mut c = w.conn(3);
    let (o, _) = dev.verify(&mut c, &w.identity.public());
    assert_eq!(reply(o).status, 409);
}

#[test]
fn a_remembered_device_still_needs_allow() {
    let w = World::new();
    let dev = Device::new(5);
    let pk = w.identity.public();
    w.fake
        .remembered
        .lock()
        .unwrap()
        .insert(dev.ed.verifying_key().to_bytes(), "Old\nPhone".into());

    let mut c = w.conn(1);
    let (o, _) = dev.verify(&mut c, &pk);
    assert!(
        matches!(o, Outcome::AskThenReply(Ask { remembered_name: Some(ref n), .. }) if n == "OldPhone")
    );
    // While the prompt is up, nothing else is served.
    assert_eq!(
        reply(c.handle(&req("POST", "/fp-setup", None, &[0; 16]), &mut NoPorts)).status,
        470
    );

    let mut c = w.conn(2);
    let (o, _) = dev.verify(&mut c, &pk);
    assert!(matches!(o, Outcome::AskThenReply(_)));
    assert_eq!(c.decided(false).map(|r| r.status), Some(470));
    assert!(!c.is_verified());

    let mut c = w.conn(3);
    let (o, secret) = dev.verify(&mut c, &pk);
    assert!(matches!(o, Outcome::AskThenReply(_)));
    assert_eq!(c.decided(true).map(|r| r.status), Some(200));
    assert!(c.is_verified());
    let fp_key = fp_setup(&mut c).unwrap();
    assert_eq!(setup_keys(&mut c, "Phone").status, 200);
    let Outcome::Mirror { stream_key: k, .. } = setup_mirror(&mut c, 1) else {
        panic!()
    };
    assert_eq!(k, stream_key(&fp_key, Some(&secret.unwrap())));
}

#[test]
fn a_fresh_pairing_cannot_take_the_gate_from_another_device() {
    let w = World::new();
    let dev = Device::new(6);
    let pk = w.identity.public();
    let mut a = w.conn(1);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    a.decided(true);
    dev.pair(&mut a, &w.code(), &pk).unwrap();
    a.closed(); // before SETUP: not remembered, gate free
    let mut other = w.conn(2);
    other.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert!(w.gate.owns(2));
    let mut a2 = w.conn(3);
    let (o, _) = dev.verify(&mut a2, &pk);
    assert_eq!(reply(o).status, 200); // treated as unknown: empty reply
    assert!(!a2.is_verified());
    assert!(w.gate.owns(2));
}

#[test]
fn unverified_connections_get_470_for_everything_else() {
    let w = World::new();
    for (m, u) in [
        ("POST", "/fp-setup"),
        ("SETUP", "rtsp://x/1"),
        ("RECORD", "rtsp://x/1"),
        ("GET_PARAMETER", "rtsp://x/1"),
        ("SET_PARAMETER", "rtsp://x/1"),
        ("TEARDOWN", "rtsp://x/1"),
        ("POST", "/pair-setup"),
        ("POST", "/feedback"),
        ("GET", "/server-info"),
        ("FLUSH", "rtsp://x/1"),
    ] {
        let mut c = w.conn(1);
        let r = reply(c.handle(&req(m, u, None, b""), &mut NoPorts));
        assert_eq!((r.status, r.close), (470, true), "{m} {u}");
    }
    let mut c = w.conn(1);
    let r = reply(c.handle(&req("GET", "/info", None, b""), &mut NoPorts));
    let d = dict_of(&r);
    assert_eq!(
        d.get("features").and_then(Value::as_unsigned_integer),
        Some(crate::txt::FEATURES)
    );
    assert_eq!(data(&d, "pk"), w.identity.public().to_vec());
}

#[test]
fn method_must_be_pin() {
    let w = World::new();
    for m in ["", "pi", "pinx", "PIN"] {
        let mut c = w.conn(1);
        c.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
        c.decided(true);
        let r = reply(c.handle(
            &bp(vec![
                ("method", Value::String(m.into())),
                ("user", Value::String("u".into())),
            ]),
            &mut NoPorts,
        ));
        assert_eq!(r.status, 470, "{m:?}");
        c.closed();
    }
}

/// Random requests to every endpoint, in every state: no panic.
#[test]
fn hostile_requests_never_panic() {
    let mut r = StdRng::seed_from_u64(70);
    let w = World::new();
    let uris = [
        ("GET", "/info"),
        ("POST", "/pair-pin-start"),
        ("POST", "/pair-setup-pin"),
        ("POST", "/pair-verify"),
        ("POST", "/fp-setup"),
        ("SETUP", "rtsp://x/1"),
        ("TEARDOWN", "rtsp://x/1"),
        ("GET_PARAMETER", "rtsp://x/1"),
    ];
    for round in 0..300 {
        let mut c = w.conn(round);
        for _ in 0..20 {
            let (m, u) = uris[r.gen_range(0..uris.len())];
            let mut body = vec![0u8; [0, 16, 68, 164, r.gen_range(0..400)][r.gen_range(0..5)]];
            r.fill_bytes(&mut body);
            if r.gen_bool(0.3) && !body.is_empty() {
                body[0] = r.gen_range(0..2);
            }
            let ctype = if r.gen_bool(0.5) {
                Some("application/x-apple-binary-plist")
            } else {
                None
            };
            match c.handle(&req(m, u, ctype, &body), &mut NoPorts) {
                Outcome::ReplyThenAsk(..) | Outcome::AskThenReply(..) => {
                    let _ = c.decided(r.gen_bool(0.5));
                }
                _ => {}
            }
        }
        c.closed();
    }
}

/// Review blocker 2a: a device that paired and verified on one connection
/// must not, after that cast ends, start a new session on a new connection
/// without Allow by reusing the 30-second fresh-pairing entry.
#[test]
fn the_fresh_pairing_is_used_up_on_the_same_connection() {
    let w = World::new();
    let dev = Device::new(7);
    let pk = w.identity.public();
    let mut a = w.conn(1);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    a.decided(true);
    dev.pair(&mut a, &w.code(), &pk).unwrap();
    let (o, _) = dev.verify(&mut a, &pk);
    assert_eq!(reply(o).status, 200);
    fp_setup(&mut a).unwrap();
    assert_eq!(setup_keys(&mut a, "Phone").status, 200);
    a.closed();
    // Within 30 s, a new connection: remembered now, so Allow is asked.
    let mut b = w.conn(2);
    let (o, _) = dev.verify(&mut b, &pk);
    assert!(
        matches!(o, Outcome::AskThenReply(_)),
        "a new session without Allow: {o:?}"
    );
    assert!(!b.is_verified());
}

/// A pair-verify step 1 that names a key (sent in clear in the device's own
/// message 1) proves nothing; the gate must not move or be claimed until the
/// signature in step 2 checks.
fn hello_naming(key: &[u8; 32]) -> Vec<u8> {
    let thief = SigningKey::from_bytes(&[0x77; 32]);
    let mut h = verify::client::hello(&[0x66; 32], &thief).to_vec();
    h[36..68].copy_from_slice(key);
    h
}

/// Review blocker 2b.
#[test]
fn an_unproved_fresh_key_does_not_move_the_gate() {
    let w = World::new();
    let dev = Device::new(8);
    let pk = w.identity.public();
    let mut a = w.conn(1);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    a.decided(true);
    dev.pair(&mut a, &w.code(), &pk).unwrap();
    let key = dev.ed.verifying_key().to_bytes();
    let mut thief = w.conn(2);
    let _ = thief.handle(
        &req("POST", "/pair-verify", None, &hello_naming(&key)),
        &mut NoPorts,
    );
    assert!(w.gate.owns(1), "step 1 alone moved the gate");
    // The thief cannot sign: step 2 fails, and the device carries on.
    let _ = thief.handle(&req("POST", "/pair-verify", None, &[0u8; 68]), &mut NoPorts);
    assert!(w.gate.owns(1));
    let (o, _) = dev.verify(&mut a, &pk);
    assert_eq!(reply(o).status, 200);
    assert!(a.is_verified());
}

/// Crypto review 5: same for a remembered key.
#[test]
fn an_unproved_remembered_key_does_not_take_the_gate() {
    let w = World::new();
    let dev = Device::new(9);
    let key = dev.ed.verifying_key().to_bytes();
    w.fake
        .remembered
        .lock()
        .unwrap()
        .insert(key, "Phone".into());
    let mut thief = w.conn(1);
    let _ = thief.handle(
        &req("POST", "/pair-verify", None, &hello_naming(&key)),
        &mut NoPorts,
    );
    assert!(!w.gate.owns(1), "step 1 alone claimed the gate");
    // The real device is not turned away as busy.
    let mut c = w.conn(2);
    let (o, _) = dev.verify(&mut c, &w.identity.public());
    assert!(matches!(o, Outcome::AskThenReply(_)), "{o:?}");
}

/// Review 3: a connection takes down only its own prompt, by ticket, and a
/// connection dropped later does not touch the next device's prompt.
#[test]
fn clear_names_its_own_ticket() {
    let w = World::new();
    let mut a = w.conn(1);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert_eq!(a.decided(false), None);
    let mut b = w.conn(2);
    let o = b.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert!(matches!(o, Outcome::ReplyThenAsk(_, Ask { ticket: 2, .. })));
    drop(a);
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
    assert!(w.gate.owns(2));
}

/// Review 5: the characters openplay-receiver strips from names.
#[test]
fn names_lose_hidden_and_reordering_characters() {
    for c in [
        '\u{2028}',
        '\u{2029}',
        '\u{061C}',
        '\u{200B}',
        '\u{200F}',
        '\u{2060}',
        '\u{2064}',
        '\u{00AD}',
        '\u{FEFF}',
        '\u{202E}',
        '\u{2066}',
        '\u{E0000}',
        '\u{E0041}',
        '\u{E007F}',
        '\n',
        '\u{7}',
    ] {
        assert_eq!(
            crate::conn::sanitize_name(&format!("Ki{c}tchen")),
            "Kitchen",
            "{:04X}",
            c as u32
        );
    }
    assert_eq!(
        crate::conn::sanitize_name("\u{202E}\u{200B}"),
        "Apple device"
    );
    assert_eq!(crate::conn::sanitize_name(&"x".repeat(50)).len(), 40);
}

// ── What a real Apple device does (seen 25 December 2026): it asks for a
// code and closes that connection 5 ms later, then sends the typed code on a
// new connection. ──

const PIN_START: (&str, &str) = ("POST", "/pair-pin-start");

/// Connection 1 asks and closes, as the device does. Returns the serial.
fn ask_and_close(w: &World, id: u64, peer: &str) -> u64 {
    let mut c = w.conn_from(id, peer);
    let o = c.handle(&req(PIN_START.0, PIN_START.1, None, b""), &mut NoPorts);
    assert!(matches!(o, Outcome::ReplyThenAsk(..)));
    let serial = w.gate.attempt_undecided(id).expect("awaiting Allow");
    c.closed();
    serial
}

#[test]
fn the_prompt_and_code_survive_the_asking_connection_closing() {
    let w = World::new();
    let dev = Device::new(21);
    let pk = w.identity.public();
    let serial = ask_and_close(&w, 1, "192.0.2.7");
    // The prompt is still up: nothing was taken down. (The server, not the
    // connection, calls `ask`, so the fake has seen nothing yet.)
    assert!(w.events().is_empty());
    assert!(w.gate.attempt_decided(1, serial, true));
    let code = w.code();
    assert_eq!(w.events(), vec!["code"]);

    // The typed code arrives on a new connection from the same address.
    let mut c2 = w.conn_from(2, "192.0.2.7");
    dev.pair(&mut c2, &code, &pk).expect("the code shown pairs");
    assert!(c2.is_verified());
    assert!(w.gate.owns(2));
    // The code left the screen once, by the ticket it was shown under.
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
}

#[test]
fn only_the_address_that_asked_may_use_the_code_and_others_are_busy() {
    let w = World::new();
    let dev = Device::new(22);
    let pk = w.identity.public();
    let serial = ask_and_close(&w, 1, "192.0.2.7");
    assert!(w.gate.attempt_decided(1, serial, true));
    let code = w.code();

    // Another address knows the code (it saw the screen): still refused,
    // and it cannot take the gate or the prompt.
    let mut other = w.conn_from(2, "192.0.2.99");
    assert_eq!(dev.pair(&mut other, &code, &pk), Err(470));
    let r = reply(other.handle(&req(PIN_START.0, PIN_START.1, None, b""), &mut NoPorts));
    assert_eq!((r.status, r.close), (409, true));
    other.closed();
    assert!(
        w.fake.cleared.lock().unwrap().is_empty(),
        "the code was taken down"
    );

    // The device that asked still pairs.
    let mut c3 = w.conn_from(3, "192.0.2.7");
    dev.pair(&mut c3, &code, &pk).expect("the code shown pairs");
}

#[test]
fn still_one_guess_per_allow_across_connections() {
    let w = World::new();
    let dev = Device::new(23);
    let pk = w.identity.public();
    let serial = ask_and_close(&w, 1, "192.0.2.7");
    assert!(w.gate.attempt_decided(1, serial, true));
    let code = w.code();
    let wrong = if code == "0000" { "0001" } else { "0000" };

    let mut c2 = w.conn_from(2, "192.0.2.7");
    assert_eq!(dev.pair(&mut c2, wrong, &pk), Err(470));
    c2.closed();
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
    // The attempt is over: the right code on a third connection is too late.
    let mut c3 = w.conn_from(3, "192.0.2.7");
    assert_eq!(dev.pair(&mut c3, &code, &pk), Err(470));
    // A connection that took the attempt over and closed without finishing
    // ends it too.
    let serial = ask_and_close(&w, 4, "192.0.2.7");
    assert!(w.gate.attempt_decided(4, serial, true));
    let mut c5 = w.conn_from(5, "192.0.2.7");
    let r = reply(c5.handle(
        &bp(vec![
            ("method", Value::String("pin".into())),
            ("user", Value::String("someone".into())),
        ]),
        &mut NoPorts,
    ));
    assert_eq!(r.status, 200);
    c5.closed();
    let mut c6 = w.conn_from(6, "192.0.2.7");
    assert_eq!(dev.pair(&mut c6, &w.code(), &pk), Err(470));
}

#[test]
fn no_code_before_allow_and_deny_ends_it_after_the_connection_closed() {
    let w = World::new();
    let dev = Device::new(24);
    let pk = w.identity.public();
    let serial = ask_and_close(&w, 1, "192.0.2.7");
    // Not answered yet: a guess from the same address gets nothing.
    let mut c2 = w.conn_from(2, "192.0.2.7");
    assert_eq!(dev.pair(&mut c2, "0000", &pk), Err(470));
    assert!(w.fake.code.lock().unwrap().is_none());
    c2.closed();

    // Deny: the prompt comes down, no code is ever shown, the gate is free.
    assert!(w.gate.attempt_decided(1, serial, false));
    assert!(w.fake.code.lock().unwrap().is_none());
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
    assert!(w.gate.claim(9));
    // A second answer goes nowhere.
    assert!(!w.gate.attempt_decided(1, serial, true));
    assert!(w.fake.code.lock().unwrap().is_none());
}

#[test]
fn an_unused_attempt_is_taken_down_and_a_timer_never_lets_anyone_in() {
    let w = World::new();
    let dev = Device::new(25);
    let pk = w.identity.public();
    let serial = ask_and_close(&w, 1, "192.0.2.7");
    assert!(w.gate.attempt_decided(1, serial, true));
    let code = w.code();
    w.gate.expire_attempt(1, serial);
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
    let mut c2 = w.conn_from(2, "192.0.2.7");
    assert_eq!(dev.pair(&mut c2, &code, &pk), Err(470));
    assert!(!c2.is_verified());

    // While a connection carries the attempt, the timer leaves it alone.
    let serial = ask_and_close(&w, 3, "192.0.2.7");
    assert!(w.gate.attempt_decided(3, serial, true));
    let mut c4 = w.conn_from(4, "192.0.2.7");
    let r = reply(c4.handle(
        &bp(vec![
            ("method", Value::String("pin".into())),
            ("user", Value::String("someone".into())),
        ]),
        &mut NoPorts,
    ));
    assert_eq!(r.status, 200);
    w.gate.expire_attempt(3, serial);
    assert!(w.gate.owns(4));
}

#[test]
fn asking_again_replaces_the_devices_own_attempt_and_voids_the_old_answer() {
    let w = World::new();
    let dev = Device::new(26);
    let pk = w.identity.public();
    let first = ask_and_close(&w, 1, "192.0.2.7");
    assert!(w.gate.attempt_decided(1, first, true));
    let old_code = w.code();
    // The person cancelled on the device and picked the receiver again.
    let second = ask_and_close(&w, 2, "192.0.2.7");
    assert_ne!(first, second);
    assert_eq!(*w.fake.cleared.lock().unwrap(), vec![1]);
    // The old prompt's answer does nothing now, and a guess made before the
    // new Allow gets no code to match.
    assert!(!w.gate.attempt_decided(1, first, true));
    assert!(w.gate.attempt_undecided(2).is_some());
    let mut c3 = w.conn_from(3, "192.0.2.7");
    assert_eq!(dev.pair(&mut c3, &old_code, &pk), Err(470));
    assert!(!c3.is_verified());
    // The new prompt is still the person's to answer.
    assert!(w.gate.attempt_decided(2, second, true));
}

/// Consent re-review follow-up: the device pairs on A, asks again on A with
/// `/pair-pin-start` (a prompt for A goes up), then pair-verifies on B with
/// the fresh key. The gate moves to B, so A's prompt must come down then:
/// `release(A)` no longer owns the gate and would never clear it.
#[test]
fn moving_the_gate_takes_down_what_the_old_connection_showed() {
    let w = World::new();
    let dev = Device::new(10);
    let pk = w.identity.public();
    let mut a = w.conn(1);
    a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    a.decided(true);
    dev.pair(&mut a, &w.code(), &pk).unwrap();
    let o = a.handle(&req("POST", "/pair-pin-start", None, b""), &mut NoPorts);
    assert!(matches!(o, Outcome::ReplyThenAsk(_, Ask { ticket: 1, .. })));
    let before = w.fake.cleared.lock().unwrap().len();
    let mut b = w.conn(2);
    let (o, _) = dev.verify(&mut b, &pk);
    assert_eq!(reply(o).status, 200);
    assert!(w.gate.owns(2));
    let cleared = w.fake.cleared.lock().unwrap()[before..].to_vec();
    assert_eq!(
        cleared,
        [1],
        "A's prompt stayed on screen after the gate moved to B"
    );
    // A going away later touches nothing of B's.
    drop(a);
    let cleared = w.fake.cleared.lock().unwrap()[before..].to_vec();
    assert_eq!(cleared, [1]);
    assert!(w.gate.owns(2));
}
