//! The whole receiver over loopback TCP: a test device pairs with Allow and
//! the code, verifies, sets up FairPlay and the stream, and sends a mirror
//! stream; the sink must get the frames. No Apple device involved, so this
//! proves the receiver agrees with itself and with UxPlay's C (the parts
//! checked elsewhere), not with an iPhone.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use plist::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};

use crate::conn::Display;
use crate::fairplay::FairPlay;
use crate::gate::{Admission, Ask, Gate};
use crate::mirror::{MirrorCipher, HEADER_LEN};
use crate::pairing::pin::client_step3;
use crate::pairing::srp::client;
use crate::pairing::verify;
use crate::pairing::{stream_key, Identity};
use crate::server::{serve, Receiver, VideoSink, MAX_CONNECTIONS};
use crate::txt::ServiceInfo;

struct Fake {
    asks: mpsc::UnboundedSender<oneshot::Sender<bool>>,
    code: Mutex<Option<String>>,
    log: Mutex<Vec<String>>,
}

impl Admission for Fake {
    fn ask(&self, _ask: Ask, reply: oneshot::Sender<bool>) {
        let _ = self.asks.send(reply);
    }
    fn show_code(&self, _ticket: u64, code: &str) {
        *self.code.lock().unwrap() = Some(code.into());
    }
    fn clear(&self, _ticket: u64) {}
    fn remembered(&self, _: &[u8; 32]) -> Option<String> {
        None
    }
    fn remember(&self, _: &[u8; 32], name: &str) {
        self.log.lock().unwrap().push(format!("remember {name}"));
    }
    fn cast_started(&self, _: u64, _: &str) {
        self.log.lock().unwrap().push("started".into());
    }
    fn cast_ended(&self, _: u64) {
        self.log.lock().unwrap().push("cast ended".into());
    }
}

#[derive(Default)]
struct Sink {
    frames: Mutex<Vec<(Vec<u8>, bool)>>,
    log: Mutex<Vec<String>>,
}

impl VideoSink for Sink {
    fn format(&self, w: f32, h: f32) {
        self.log.lock().unwrap().push(format!("format {w}x{h}"));
    }
    fn frame(&self, d: Vec<u8>, k: bool, _sender_ns: u64) {
        self.frames.lock().unwrap().push((d, k));
    }
    fn paused(&self) {}
    fn resumed(&self) {}
    fn ended(&self) {
        self.log.lock().unwrap().push("ended".into());
    }
}

async fn start() -> (
    std::net::SocketAddr,
    Arc<Fake>,
    Arc<Sink>,
    mpsc::UnboundedReceiver<oneshot::Sender<bool>>,
    Identity,
) {
    let (tx, asks) = mpsc::unbounded_channel();
    let fake = Arc::new(Fake {
        asks: tx,
        code: Mutex::new(None),
        log: Mutex::new(Vec::new()),
    });
    let sink = Arc::new(Sink::default());
    let identity = Identity::from_secret([8; 32]);
    let rx = Receiver {
        gate: Gate::new(fake.clone()),
        identity: Arc::new(identity.clone()),
        info: Arc::new(ServiceInfo {
            name: "Test".into(),
            device_id: [1; 6],
            pk: identity.public(),
        }),
        display: Display::default(),
        trace: None,
        sink: sink.clone(),
    };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(serve(l, rx));
    (addr, fake, sink, asks, identity)
}

/// Send a request, read the reply: (status, body).
async fn rtsp(
    s: &mut TcpStream,
    method: &str,
    uri: &str,
    ctype: Option<&str>,
    body: &[u8],
) -> (u16, Vec<u8>) {
    let mut head = format!(
        "{method} {uri} RTSP/1.0\r\nCSeq: 1\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(c) = ctype {
        head.push_str(&format!("Content-Type: {c}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await.unwrap() == 0 {
            return (0, Vec::new());
        }
        buf.push(b[0]);
    }
    let head = String::from_utf8(buf).unwrap();
    let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).await.unwrap();
    (status, body)
}

fn bp(pairs: Vec<(&str, Value)>) -> Vec<u8> {
    let mut d = plist::Dictionary::new();
    for (k, v) in pairs {
        d.insert(k.into(), v);
    }
    crate::bplist::to_bytes(&Value::Dictionary(d))
}

fn get(body: &[u8], k: &str) -> Value {
    crate::bplist::parse(body)
        .unwrap()
        .as_dictionary()
        .unwrap()
        .get(k)
        .unwrap()
        .clone()
}

const BP: Option<&str> = Some("application/x-apple-binary-plist");

#[tokio::test]
async fn a_whole_cast_over_loopback() {
    let (addr, fake, sink, mut asks, identity) = start().await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    let device = SigningKey::from_bytes(&[3; 32]);
    let x = [4u8; 32];
    let user = "AA:BB:CC:00:11:22";

    // Not verified yet: SETUP is refused and the connection closed.
    let mut probe = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        rtsp(&mut probe, "SETUP", "rtsp://x/1", BP, &bp(vec![]))
            .await
            .0,
        470
    );

    assert_eq!(
        rtsp(&mut s, "POST", "/pair-pin-start", None, b"").await.0,
        200
    );
    asks.recv().await.unwrap().send(true).unwrap();
    let code = loop {
        if let Some(c) = fake.code.lock().unwrap().clone() {
            break c;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    // A second device meanwhile is busy.
    let mut other = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        rtsp(&mut other, "POST", "/pair-pin-start", None, b"")
            .await
            .0,
        409
    );

    let (st, body) = rtsp(
        &mut s,
        "POST",
        "/pair-setup-pin",
        BP,
        &bp(vec![
            ("method", Value::String("pin".into())),
            ("user", Value::String(user.into())),
        ]),
    )
    .await;
    assert_eq!(st, 200);
    let salt = get(&body, "salt").as_data().unwrap().to_vec();
    let b_pub = get(&body, "pk").as_data().unwrap().to_vec();
    let cl = client::respond(user, code.as_bytes(), &salt, &b_pub, &[6; 32]);
    let (st, body) = rtsp(
        &mut s,
        "POST",
        "/pair-setup-pin",
        BP,
        &bp(vec![
            ("pk", Value::Data(cl.a_pub.clone())),
            ("proof", Value::Data(cl.proof.to_vec())),
        ]),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        get(&body, "proof").as_data().unwrap(),
        cl.expected_server_proof
    );
    let (epk, tag) = client_step3(&cl.session_key, &device.verifying_key().to_bytes());
    let (st, _) = rtsp(
        &mut s,
        "POST",
        "/pair-setup-pin",
        BP,
        &bp(vec![
            ("epk", Value::Data(epk.to_vec())),
            ("authTag", Value::Data(tag.to_vec())),
        ]),
    )
    .await;
    assert_eq!(st, 200);

    let (st, body) = rtsp(
        &mut s,
        "POST",
        "/pair-verify",
        None,
        &verify::client::hello(&x, &device),
    )
    .await;
    assert_eq!(st, 200);
    let (step2, secret) =
        verify::client::finish(&x, &device, &identity.public(), &body.try_into().unwrap()).unwrap();
    assert_eq!(
        rtsp(&mut s, "POST", "/pair-verify", None, &step2).await.0,
        200
    );

    let mut fp = FairPlay::new();
    let mut m1 = [0u8; 16];
    m1[4] = 3;
    m1[14] = 2;
    let mut m2 = [9u8; 164];
    m2[4] = 3;
    m2[12] = 2;
    assert_eq!(
        rtsp(&mut s, "POST", "/fp-setup", None, &m1).await.1,
        fp.setup(&m1).unwrap()
    );
    assert_eq!(
        rtsp(&mut s, "POST", "/fp-setup", None, &m2).await.1,
        fp.handshake(&m2).unwrap()
    );
    let ekey = [0x5a; 72];
    let (st, _) = rtsp(
        &mut s,
        "SETUP",
        "rtsp://x/1",
        BP,
        &bp(vec![
            ("ekey", Value::Data(ekey.to_vec())),
            ("eiv", Value::Data(vec![0; 16])),
            ("name", Value::String("Test Phone".into())),
        ]),
    )
    .await;
    assert_eq!(st, 200);
    let mut stream = plist::Dictionary::new();
    stream.insert("type".into(), Value::Integer(110u64.into()));
    stream.insert("streamConnectionID".into(), Value::Integer(77u64.into()));
    let (st, body) = rtsp(
        &mut s,
        "SETUP",
        "rtsp://x/1",
        BP,
        &bp(vec![(
            "streams",
            Value::Array(vec![Value::Dictionary(stream)]),
        )]),
    )
    .await;
    assert_eq!(st, 200);
    let port = get(&body, "streams").as_array().unwrap()[0]
        .as_dictionary()
        .unwrap()
        .get("dataPort")
        .unwrap()
        .as_unsigned_integer()
        .unwrap();

    // The mirror stream: codec packet, then an encrypted IDR frame.
    let key = stream_key(&fp.decrypt(&ekey).unwrap(), Some(&secret));
    let mut tx = MirrorCipher::new(&key, 77);
    let mut m = TcpStream::connect(("127.0.0.1", port as u16))
        .await
        .unwrap();
    let sps = [0x67, 0x42, 0, 0x1f];
    let pps = [0x68, 0xce];
    let mut avcc = vec![1, 0x42, 0, 0x1f, 0xff, 0xe1, 0, 4];
    avcc.extend_from_slice(&sps);
    avcc.extend_from_slice(&[1, 0, 2]);
    avcc.extend_from_slice(&pps);
    let packet = |kind: u8, opt: u8, ts: u64, payload: &[u8]| {
        let mut h = [0u8; HEADER_LEN];
        h[..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        h[4] = kind;
        h[6] = opt;
        h[8..16].copy_from_slice(&ts.to_le_bytes());
        h[56..60].copy_from_slice(&1280f32.to_le_bytes());
        h[60..64].copy_from_slice(&720f32.to_le_bytes());
        let mut p = h.to_vec();
        p.extend_from_slice(payload);
        p
    };
    m.write_all(&packet(1, 0x16, 5, &avcc)).await.unwrap();
    let mut frame = vec![0, 0, 0, 3, 0x65, 0xaa, 0xbb];
    tx.decrypt(&mut frame);
    m.write_all(&packet(0, 0, 5, &frame)).await.unwrap();

    let want = [
        &[0, 0, 0, 1][..],
        &sps,
        &[0, 0, 0, 1],
        &pps,
        &[0, 0, 0, 1, 0x65, 0xaa, 0xbb],
    ]
    .concat();
    for _ in 0..200 {
        if !sink.frames.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(sink.frames.lock().unwrap().as_slice(), &[(want, true)]);
    assert!(sink
        .log
        .lock()
        .unwrap()
        .contains(&"format 1280x720".to_string()));
    assert!(fake
        .log
        .lock()
        .unwrap()
        .contains(&"remember Test Phone".to_string()));

    // The device hangs up: the cast ends.
    drop(s);
    for _ in 0..200 {
        if fake.log.lock().unwrap().contains(&"cast ended".to_string()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.log.lock().unwrap().contains(&"cast ended".to_string()));
    assert!(sink.log.lock().unwrap().contains(&"ended".to_string()));
}

/// When every slot is taken, the oldest unverified connection is closed to
/// make room.
#[tokio::test]
async fn a_full_server_closes_the_oldest_unverified_connection() {
    let (addr, _fake, _sink, mut asks, _id) = start().await;
    let mut conns = Vec::new();
    // The oldest holds the gate (a prompt is up): evicting it must free it.
    let mut first = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        rtsp(&mut first, "POST", "/pair-pin-start", None, b"")
            .await
            .0,
        200
    );
    let _prompt = asks.recv().await.unwrap();
    conns.push(first);
    for _ in 1..MAX_CONNECTIONS {
        let mut c = TcpStream::connect(addr).await.unwrap();
        assert_eq!(rtsp(&mut c, "OPTIONS", "*", None, b"").await.0, 200);
        conns.push(c);
    }
    let mut extra = TcpStream::connect(addr).await.unwrap();
    assert_eq!(rtsp(&mut extra, "OPTIONS", "*", None, b"").await.0, 200);
    let mut b = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(2), conns[0].read(&mut b))
        .await
        .unwrap()
        .unwrap_or(0);
    assert_eq!(n, 0, "the oldest connection is still open");
    // Review blocker 1: the gate is free again, not held by a dead connection.
    let mut next = TcpStream::connect(addr).await.unwrap();
    assert_eq!(
        rtsp(&mut next, "POST", "/pair-pin-start", None, b"")
            .await
            .0,
        200,
        "gate still held by the evicted connection"
    );
}

/// Garbage on the control port closes that connection and nothing else.
#[tokio::test]
async fn garbage_closes_only_its_own_connection() {
    let (addr, ..) = start().await;
    let mut good = TcpStream::connect(addr).await.unwrap();
    let mut bad = TcpStream::connect(addr).await.unwrap();
    bad.write_all(b"\x00\x01\x02 nonsense\r\n\r\n")
        .await
        .unwrap();
    let mut b = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), bad.read(&mut b))
        .await
        .unwrap()
        .unwrap_or(0);
    assert_eq!(n, 0);
    assert_eq!(rtsp(&mut good, "OPTIONS", "*", None, b"").await.0, 200);
}

/// Consent review: a device that is casting asks `/pair-pin-start` again and
/// the answer is Deny (or the prompt is refused). Its attempt released the
/// gate, so it must not go on casting without it: the connection is closed
/// and the cast ends, and another device then finds the gate free.
#[tokio::test]
async fn deny_for_a_casting_connection_ends_its_cast() {
    use crate::test_client::TestDevice;
    let (addr, fake, sink, mut asks, identity) = start().await;
    let mut dev = TestDevice::connect(addr, 1).await.unwrap();
    assert_eq!(dev.pin_start().await.unwrap(), 200);
    asks.recv().await.unwrap().send(true).unwrap();
    let code = loop {
        if let Some(c) = fake.code.lock().unwrap().clone() {
            break c;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(dev.pair(&code).await.unwrap());
    let secret = dev.verify(&identity.public()).await.unwrap().unwrap();
    let _mirror = dev.start_mirror(&secret, "Phone").await.unwrap();
    assert!(fake.log.lock().unwrap().contains(&"started".to_string()));

    assert_eq!(dev.pin_start().await.unwrap(), 200);
    asks.recv().await.unwrap().send(false).unwrap();
    for _ in 0..200 {
        if fake.log.lock().unwrap().contains(&"cast ended".to_string()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        fake.log.lock().unwrap().contains(&"cast ended".to_string()),
        "the cast went on after Deny released the gate"
    );
    let _ = sink;
}
