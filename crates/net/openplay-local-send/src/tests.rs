//! The endpoint over real sockets, in one process: who gets in, what goes out,
//! and what becomes of the bytes. No helper program and no window.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use openplay_crypto::pairing::{auth_proof, random_hex, Side};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

use crate::client::{self, ClientReader, ClientWriter, ConnectError};
use crate::server::{Endpoint, Timing, MAX_UNPROVEN};
use crate::{FileItem, Peer, Question, Reason, Report, SendState, ServerMessage, Token};

/// What the app knows about the receiver, none of which may get out.
const SECRETS: [&str; 3] = [
    "192.168.77.5",
    "AA:BB:CC:DD",
    "board-7._openplay._tcp.local.",
];

/// How long a test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long one test may take in all. The slowest takes a few seconds.
const TEST_LIMIT: Duration = Duration::from_secs(60);

/// Ends the whole run if the test that holds it is not over in time. Every
/// wait of a test has an end of its own; this is for the one that was missed,
/// so that it costs a minute and not the 40 minutes a stuck run was left for.
struct Watch {
    /// Dropped with the test, which the watching thread hears.
    _over: std::sync::mpsc::Sender<()>,
}

fn watch() -> Watch {
    let test = std::thread::current()
        .name()
        .unwrap_or("a test")
        .to_string();
    let (over, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(TEST_LIMIT) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            // Not `eprintln!`, which the test harness keeps to itself.
            let _ = writeln!(
                std::io::stderr(),
                "\n{test} was not over after {} seconds: the run is ended",
                TEST_LIMIT.as_secs()
            );
            std::process::exit(1);
        }
    });
    Watch { _over: over }
}

struct Rig {
    endpoint: Option<Endpoint<String>>,
    token: Token,
    port: u16,
    root: tempfile::TempDir,
    /// `None` only while the rig is dropped.
    runtime: Option<Runtime>,
    // Dropped last: it watches the end of the rig too.
    _watch: Watch,
}

impl Drop for Rig {
    fn drop(&mut self) {
        // First: the endpoint lives on the runtime.
        self.endpoint = None;
        // Dropping a runtime waits for its threads without an end.
        let started = Instant::now();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(PATIENCE);
        }
        if started.elapsed() >= PATIENCE && !std::thread::panicking() {
            panic!("the tasks of the endpoint did not end after it was switched off");
        }
    }
}

fn rig() -> Rig {
    rig_with(Timing::default())
}

fn rig_with(timing: Timing) -> Rig {
    let watch = watch();
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let endpoint = Endpoint::start_with(
        runtime.handle(),
        0,
        token.clone(),
        root.path().to_path_buf(),
        || {},
        timing,
    )
    .unwrap();
    endpoint.set_peers(board());
    Rig {
        port: endpoint.port(),
        endpoint: Some(endpoint),
        token,
        root,
        runtime: Some(runtime),
        _watch: watch,
    }
}

fn board() -> Vec<Peer<String>> {
    vec![Peer {
        key: SECRETS[2].into(),
        name: "Board".into(),
        target: SECRETS.join(" "),
    }]
}

fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < end, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Rig {
    fn endpoint(&self) -> &Endpoint<String> {
        self.endpoint.as_ref().unwrap()
    }

    fn runtime(&self) -> &Runtime {
        self.runtime.as_ref().unwrap()
    }

    fn raw(&self) -> Raw {
        Raw::open(self.port)
    }

    /// A raw connection that has proved the token.
    fn proven(&self) -> Raw {
        let mut raw = self.raw();
        raw.prove(&self.token, self.port);
        raw
    }

    /// A client whose reads give up, as those of [`Raw`] do: by itself
    /// [`ClientReader::next`] waits as long as a person may take.
    fn connect(&self) -> (ClientWriter, ClientReader) {
        let (writer, reader) = client::connect(self.port, &self.token).unwrap();
        reader.wait_at_most(PATIENCE).unwrap();
        (writer, reader)
    }

    fn question(&self) -> Question<String> {
        until("a question", || self.endpoint().question())
    }

    /// The folders of sends that are on the disk now.
    fn spools(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    }

    fn nothing_is_left(&self) {
        until("the copies to be deleted", || {
            self.spools().is_empty().then_some(())
        });
    }
}

/// A socket that keeps every byte the endpoint sent.
struct Raw {
    stream: TcpStream,
    got: Vec<u8>,
}

impl Raw {
    fn open(port: u16) -> Self {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Self {
            stream,
            got: Vec::new(),
        }
    }

    fn say(&mut self, bytes: &[u8]) {
        // The other end may have hung up already, which the reads will show.
        let _ = self.stream.write_all(bytes);
    }

    fn tell(&mut self, message: &Value) {
        self.say(format!("{message}\n").as_bytes());
    }

    /// The next line, or `None` once the endpoint hung up.
    fn line(&mut self) -> Option<Value> {
        let start = self.got.len();
        loop {
            let mut byte = [0];
            match self.stream.read(&mut byte) {
                Ok(1) => self.got.push(byte[0]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    panic!("the endpoint neither answered nor hung up")
                }
                _ => return None,
            }
            if byte[0] == b'\n' {
                return Some(serde_json::from_slice(&self.got[start..]).unwrap());
            }
        }
    }

    /// Reads to the end and says whether it came with no more lines.
    fn is_closed(&mut self) -> bool {
        let before = self.got.len();
        while self.line().is_some() {}
        self.got.len() == before
    }

    /// The hello exchange. Returns the client's nonce and the server's hello.
    fn greet(&mut self) -> (String, Value) {
        let nonce = random_hex();
        self.tell(&json!({"hello": 1, "nonce": nonce}));
        (nonce, self.line().expect("a server hello"))
    }

    fn prove(&mut self, token: &Token, port: u16) {
        let (nonce, hello) = self.greet();
        let server = hello["nonce"].as_str().unwrap();
        let port = port.to_string();
        let expected = auth_proof(token.expose(), Side::Receiver, server, &nonce, &port);
        assert_eq!(hello["proof"], expected.as_str());
        let proof = auth_proof(token.expose(), Side::Sender, server, &nonce, &port);
        self.tell(&json!({"proof": proof}));
    }

    fn peer(&mut self) -> String {
        self.tell(&json!({"type": "look", "on": true}));
        let peer = self.line().expect("a peer");
        assert_eq!(peer["type"], "peer");
        assert_eq!(peer["name"], "Board");
        peer["id"].as_str().unwrap().to_string()
    }

    fn ask(&mut self, id: u64, files: &Value) {
        let peer = self.peer();
        self.tell(&json!({"type": "send", "id": id, "peer": peer, "files": files}));
    }

    fn data(&mut self, id: u64, file: usize, bytes: &[u8]) {
        self.tell(&json!({"type": "data", "id": id, "file": file, "len": bytes.len()}));
        self.say(bytes);
    }
}

fn item(name: &str, bytes: &[u8]) -> FileItem {
    FileItem {
        name: name.into(),
        size: bytes.len() as u64,
    }
}

/// A raw connection whose send of `files` a person has just allowed.
fn allowed(rig: &Rig, files: &Value) -> Raw {
    let mut raw = rig.proven();
    raw.ask(7, files);
    rig.endpoint().answer(rig.question().ticket, true);
    assert_eq!(raw.line().unwrap(), json!({"type": "ready", "id": 7}));
    raw
}

// ── Who gets in ─────────────────────────────────────────────────────────

/// Whoever does not begin with a hello learns nothing, not even that there is
/// something here.
#[test]
fn a_caller_that_does_not_speak_the_protocol_gets_no_byte() {
    let rig = rig();
    let nonce = random_hex();
    let hello = format!("{{\"hello\":1,\"nonce\":\"{nonce}\"}}\n");
    let post = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:7295\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\n\r\n{hello}",
        hello.len()
    );
    // A TLS 1.2 ClientHello as a browser starts one, with a line feed inside.
    let mut tls = vec![
        0x16, 0x03, 0x01, 0x02, 0x00, 0x01, 0x00, 0x01, 0xfc, 0x03, 0x03,
    ];
    tls.extend((0..506).map(|n| (n % 251) as u8));
    let callers: Vec<(&str, Vec<u8>)> = vec![
        ("GET", b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec()),
        (
            "OPTIONS",
            b"OPTIONS / HTTP/1.1\r\nOrigin: https://example.org\r\n\r\n".to_vec(),
        ),
        ("POST with a hello in it", post.into_bytes()),
        ("TLS", tls),
        ("an empty line first", format!("\n{hello}").into_bytes()),
        ("another version", hello.replace(":1", ":2").into_bytes()),
        (
            "a short nonce",
            hello.replace(&nonce, &nonce[1..]).into_bytes(),
        ),
        (
            "a nonce that is not hex",
            hello.replace(&nonce, &"z".repeat(64)).into_bytes(),
        ),
        (
            "one field more",
            hello.replace('}', ",\"x\":1}").into_bytes(),
        ),
        ("a message", b"{\"type\":\"look\",\"on\":true}\n".to_vec()),
        ("an endless line", vec![b'{'; 1 << 20]),
    ];
    for (what, bytes) in callers {
        let mut raw = rig.raw();
        raw.say(&bytes);
        assert!(raw.is_closed(), "{what}");
        assert!(raw.got.is_empty(), "{what} got an answer");
    }
    assert!(rig.endpoint().question().is_none());
}

#[test]
fn a_replayed_a_reflected_and_a_foreign_proof_are_refused() {
    let rig = rig();
    let port = rig.port.to_string();
    let secret = rig.token.expose();

    // A good exchange, recorded.
    let mut good = rig.raw();
    let (nonce, hello) = good.greet();
    let server = hello["nonce"].as_str().unwrap().to_string();
    let recorded = auth_proof(secret, Side::Sender, &server, &nonce, &port);
    good.tell(&json!({"proof": recorded}));
    good.peer();

    // The same words again: the server's nonce is a new one.
    let mut raw = rig.raw();
    raw.tell(&json!({"hello": 1, "nonce": nonce}));
    let again = raw.line().unwrap();
    assert_ne!(again["nonce"], hello["nonce"]);
    raw.tell(&json!({"proof": recorded}));
    raw.tell(&json!({"type": "look", "on": true}));
    assert!(raw.is_closed(), "a replay got in");

    let refused = |what: &str, proof: &dyn Fn(&str, &str, &Value) -> String| {
        let mut raw = rig.raw();
        let (nonce, hello) = raw.greet();
        let proof = proof(hello["nonce"].as_str().unwrap(), &nonce, &hello);
        raw.tell(&json!({"proof": proof}));
        raw.tell(&json!({"type": "look", "on": true}));
        assert!(raw.is_closed(), "{what} got in");
    };
    refused("the server's own proof", &|_, _, hello| {
        hello["proof"].as_str().unwrap().to_string()
    });
    refused("a proof for another port", &|s, c, _| {
        auth_proof(secret, Side::Sender, s, c, "7296")
    });
    refused("a proof with another token", &|s, c, _| {
        auth_proof(Token::generate().expose(), Side::Sender, s, c, &port)
    });
    refused("a proof with the nonces swapped", &|s, c, _| {
        auth_proof(secret, Side::Sender, c, s, &port)
    });
    refused("no proof", &|_, _, _| String::new());
    refused("half a proof", &|s, c, _| {
        auth_proof(secret, Side::Sender, s, c, &port)[..32].to_string()
    });
}

/// A program that sits on the port with no token: whatever it answers, the
/// client says hello and not one thing more.
#[test]
fn the_client_tells_a_false_server_nothing() {
    let genuine = rig();
    let token = genuine.token.clone();
    let mut recording = genuine.raw();
    let (_, recorded) = recording.greet();
    // The real server's answer to this client's own nonce, but on its port.
    let genuine_port = genuine.port;

    type Answer = Box<dyn Fn(&Value) -> Vec<u8> + Send>;
    let answers: Vec<(&str, Answer)> = vec![
        ("an echo", Box::new(|hello| format!("{hello}\n").into())),
        (
            "a recorded hello",
            Box::new(move |_| format!("{recorded}\n").into()),
        ),
        (
            "a made up proof",
            Box::new(|_| {
                let (nonce, proof) = (random_hex(), random_hex());
                format!("{}\n", json!({"hello": 1, "nonce": nonce, "proof": proof})).into()
            }),
        ),
        (
            "the real server's proof, passed on",
            Box::new(move |hello| {
                let mut real = Raw::open(genuine_port);
                real.tell(hello);
                format!("{}\n", real.line().unwrap()).into()
            }),
        ),
        ("an endless line", Box::new(|_| vec![b'a'; 4096])),
        (
            "a page",
            Box::new(|_| b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec()),
        ),
    ];
    for (what, answer) in answers {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(PATIENCE)).unwrap();
            let mut raw = Raw {
                stream,
                got: Vec::new(),
            };
            let hello = raw.line().unwrap();
            raw.say(&answer(&hello));
            assert!(raw.is_closed(), "the client went on");
            raw.got
        });
        let result = client::connect(port, &token);
        assert!(matches!(result, Err(ConnectError::NotProven)), "{what}");
        drop(result);
        let heard = String::from_utf8(server.join().unwrap()).unwrap();
        assert!(!heard.contains(token.expose()) && !heard.contains("proof"));
    }
}

/// A server that proves the token and then never reads again.
fn deaf_server(token: Token) -> (u16, std::thread::JoinHandle<TcpStream>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut raw = Raw {
            stream,
            got: Vec::new(),
        };
        let hello = raw.line().unwrap();
        let (ours, theirs) = (random_hex(), hello["nonce"].as_str().unwrap());
        let proof = auth_proof(
            token.expose(),
            Side::Receiver,
            &ours,
            theirs,
            &port.to_string(),
        );
        raw.tell(&json!({"hello": 1, "nonce": ours, "proof": proof}));
        raw.line().unwrap();
        // Kept open, and never read.
        raw.stream
    });
    (port, server)
}

#[test]
fn a_server_that_stops_reading_cannot_hold_the_client() {
    // Hanging up is not kept waiting by a write that is stuck.
    let _watch = watch();
    let token = Token::generate();
    let (port, server) = deaf_server(token.clone());
    let (writer, _reader) = client::connect(port, &token).unwrap();
    let writer = std::sync::Arc::new(writer);
    let stuck = {
        let writer = std::sync::Arc::clone(&writer);
        std::thread::spawn(move || while writer.data(1, 0, &[0; 65536]).is_ok() {})
    };
    std::thread::sleep(Duration::from_millis(300));
    assert!(!stuck.is_finished(), "the write was not stuck");
    let (done, hung_up) = std::sync::mpsc::channel();
    {
        let writer = std::sync::Arc::clone(&writer);
        std::thread::spawn(move || {
            writer.disconnect();
            let _ = done.send(());
        });
    }
    hung_up
        .recv_timeout(Duration::from_secs(3))
        .expect("disconnect waited for the stuck write");
    drop(server.join().unwrap());
    stuck.join().unwrap();

    // And a write gives up by itself.
    let (port, server) = deaf_server(token.clone());
    let (writer, _reader) = client::connect_with(port, &token, Duration::from_millis(200)).unwrap();
    let started = Instant::now();
    while writer.data(1, 0, &[0; 65536]).is_ok() {
        assert!(started.elapsed() < PATIENCE, "the write never gave up");
    }
    drop(server.join().unwrap());
}

#[test]
fn a_slow_hello_is_cut_off() {
    let rig = rig_with(Timing {
        handshake: Duration::from_millis(300),
        ..Timing::default()
    });
    let start = Instant::now();
    let mut silent = rig.raw();
    let mut dripping = rig.raw();
    let mut half = rig.raw();
    half.greet();
    for _ in 0..20 {
        dripping.say(b"{");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(silent.is_closed() && silent.got.is_empty());
    assert!(dripping.is_closed() && dripping.got.is_empty());
    assert!(half.is_closed(), "a hello alone is not a proof");
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(
        Timing::default().handshake,
        Duration::from_secs(5),
        "the real limit"
    );
}

#[test]
fn a_flood_of_callers_finds_no_place_and_a_third_client_neither() {
    let rig = rig();
    let mut held: Vec<Raw> = (0..MAX_UNPROVEN).map(|_| rig.raw()).collect();
    // Make sure that each has its place.
    let greeted: Vec<_> = held.iter_mut().map(Raw::greet).collect();
    for _ in 0..50 {
        let mut late = rig.raw();
        late.tell(&json!({"hello": 1, "nonce": random_hex()}));
        assert!(late.is_closed() && late.got.is_empty());
    }
    // Those that were first are not disturbed. A place is free again as soon
    // as one has proved the token.
    let mut clients = Vec::new();
    for (mut raw, (nonce, hello)) in held.drain(..2).zip(greeted) {
        let server = hello["nonce"].as_str().unwrap();
        let port = rig.port.to_string();
        let proof = auth_proof(rig.token.expose(), Side::Sender, server, &nonce, &port);
        raw.tell(&json!({"proof": proof}));
        raw.peer();
        clients.push(raw);
    }
    let mut third = rig.proven();
    third.tell(&json!({"type": "look", "on": true}));
    assert!(third.is_closed(), "a third client got in");
    // When one leaves there is room.
    clients.pop();
    until("a free place", || {
        let mut raw = rig.proven();
        raw.tell(&json!({"type": "look", "on": true}));
        raw.line()
    });
}

#[test]
fn it_listens_on_127_0_0_1_only_and_never_on_another_port() {
    let rig = rig();
    // Any other address of this computer, if it has one.
    let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    if probe.connect("192.0.2.1:9").is_ok() {
        let own = SocketAddr::new(probe.local_addr().unwrap().ip(), rig.port);
        if !own.ip().is_loopback() {
            let reached = TcpStream::connect_timeout(&own, Duration::from_secs(1));
            assert!(reached.is_err(), "reachable from the network");
        }
    }
    assert!(TcpStream::connect(("::1", rig.port)).is_err());

    // The port is taken now: an error, and no second listener.
    let second: Result<Endpoint<String>, _> = Endpoint::start(
        rig.runtime().handle(),
        rig.port,
        Token::generate(),
        rig.root.path().to_path_buf(),
        || {},
    );
    let error = second.err().expect("two endpoints on one port");
    assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse);
    rig.connect();
}

/// Another program that asks to share the port must not get it. Only Windows
/// lets a program ask, so only there does this test anything.
#[cfg(target_os = "windows")]
#[test]
fn no_other_program_can_share_the_port() {
    let rig = rig();
    let _inside = rig.runtime().enter();
    let other = tokio::net::TcpSocket::new_v4().unwrap();
    other.set_reuseaddr(true).unwrap();
    let address = (Ipv4Addr::LOCALHOST, rig.port).into();
    assert!(other.bind(address).is_err(), "two programs on one port");
    rig.connect();
}

/// Two OpenPlay apps with different ports have one data folder.
#[test]
fn another_endpoint_that_starts_leaves_the_bytes_of_this_one() {
    let rig = rig();
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 3}]));
    raw.data(7, 0, b"ab");
    until("the bytes", || {
        rig.endpoint().incoming().filter(|i| i.done == 2)
    });
    let other: Endpoint<String> = Endpoint::start(
        rig.runtime().handle(),
        0,
        Token::generate(),
        rig.root.path().to_path_buf(),
        || {},
    )
    .unwrap();
    assert_ne!(other.port(), rig.port);
    raw.data(7, 0, b"c");
    assert_eq!(raw.line().unwrap()["state"], "sending");
    let arrived = rig.endpoint().take_arrived().unwrap();
    assert_eq!(std::fs::read(&arrived.files.paths()[0]).unwrap(), b"abc");
}

#[test]
fn off_is_off_and_on_again_gets_the_same_port() {
    let mut rig = rig();
    let mut raw = rig.proven();
    raw.ask(7, &json!([{"name": "a.txt", "size": 3}]));
    rig.question();
    let endpoint = rig.endpoint.take().unwrap();
    rig.runtime().block_on(endpoint.stop());
    assert!(raw.is_closed(), "the client is dropped");
    let gone = TcpStream::connect((Ipv4Addr::LOCALHOST, rig.port));
    assert!(gone.is_err(), "still listening");
    assert!(matches!(
        client::connect(rig.port, &rig.token),
        Err(ConnectError::NoAnswer(_))
    ));

    let again: Endpoint<String> = Endpoint::start(
        rig.runtime().handle(),
        rig.port,
        rig.token.clone(),
        rig.root.path().to_path_buf(),
        || {},
    )
    .unwrap();
    assert!(again.question().is_none());
    rig.connect();
    // Dropping it is enough as well.
    drop(again);
    until("the port to close", || {
        TcpStream::connect((Ipv4Addr::LOCALHOST, rig.port)).err()
    });
}

#[test]
fn a_new_token_drops_a_live_client_its_question_and_its_bytes() {
    let mut rig = rig();
    let mut raw = rig.proven();
    raw.ask(7, &json!([{"name": "a.txt", "size": 3}]));
    let question = rig.question();
    let new = Token::generate();
    rig.endpoint().set_token(new.clone());
    assert!(rig.endpoint().question().is_none());
    assert!(raw.is_closed());
    // A click that comes too late starts nothing.
    rig.endpoint().answer(question.ticket, true);
    assert!(rig.endpoint().incoming().is_none());
    assert!(matches!(
        client::connect(rig.port, &rig.token),
        Err(ConnectError::NotProven)
    ));

    // In the middle of the bytes too.
    rig.token = new;
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 3}]));
    raw.data(7, 0, b"ab");
    until("the bytes", || {
        rig.endpoint().incoming().filter(|i| i.done == 2)
    });
    assert_eq!(rig.spools().len(), 1);
    rig.endpoint().set_token(Token::generate());
    assert!(raw.is_closed());
    rig.nothing_is_left();
}

// ── What a client can do ────────────────────────────────────────────────

/// The rule of the whole thing: a client that has the token and does
/// everything right still starts nothing without a click.
#[test]
fn a_full_session_with_no_click_starts_nothing() {
    let rig = rig();
    let mut raw = rig.proven();
    raw.ask(7, &json!([{"name": "a.txt", "size": 3}]));
    let question = rig.question();
    assert_eq!((question.files.len(), question.total), (1, 3));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.question().ticket, question.ticket, "still waiting");
    assert!(rig.endpoint().incoming().is_none());
    assert!(rig.endpoint().take_arrived().is_none());
    assert!(
        rig.spools().is_empty(),
        "nothing is written before the click"
    );

    // Bytes before `ready` end the connection, and the question with it.
    raw.data(7, 0, b"abc");
    assert!(raw.is_closed());
    until("the question to go", || {
        rig.endpoint().question().is_none().then_some(())
    });
    assert!(rig.endpoint().take_arrived().is_none());
    assert!(rig.spools().is_empty());
}

#[test]
fn files_arrive_whole_and_go_when_the_send_is_over() {
    let rig = rig();
    let (writer, mut reader) = rig.connect();
    writer.look(true).unwrap();
    let Some(ServerMessage::Peer { id: peer, name }) = reader.next().unwrap() else {
        panic!("no peer");
    };
    assert_eq!(name, "Board");
    // Larger than one message, an empty one, and two of the same name.
    let big: Vec<u8> = (0..700_000u32).map(|n| (n % 253) as u8).collect();
    let contents: [&[u8]; 5] = [b"", &big, b"", b"hi", b""];
    let names = ["first", "a.bin", "none", "a.bin", "last"];
    let files: Vec<_> = names
        .iter()
        .zip(contents)
        .map(|(name, bytes)| item(name, bytes))
        .collect();
    writer.send(9, &peer, files).unwrap();
    let question = rig.question();
    assert_eq!(question.target, SECRETS.join(" "));
    rig.endpoint().answer(question.ticket, true);
    assert_eq!(reader.next().unwrap(), Some(ServerMessage::Ready { id: 9 }));
    for (file, bytes) in contents.iter().enumerate() {
        writer.data(9, file, bytes).unwrap();
    }
    let total = big.len() as u64 + 2;
    let state = |state, done| ServerMessage::Send {
        id: 9,
        state,
        done,
        total,
        reason: None,
    };
    assert_eq!(reader.next().unwrap(), Some(state(SendState::Sending, 0)));
    let arrived = rig.endpoint().take_arrived().unwrap();
    assert!(rig.endpoint().take_arrived().is_none(), "only once");
    let paths = arrived.files.paths().to_vec();
    for ((path, name), bytes) in paths.iter().zip(names).zip(contents) {
        assert_eq!(path.file_name().unwrap(), name);
        assert!(path.starts_with(rig.root.path()));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    rig.endpoint().report(arrived.ticket, Report::Progress(5));
    assert_eq!(reader.next().unwrap(), Some(state(SendState::Sending, 5)));
    rig.endpoint().report(arrived.ticket, Report::Sent);
    assert_eq!(reader.next().unwrap(), Some(state(SendState::Sent, total)));
    assert_eq!(rig.spools().len(), 1, "the app still has them");
    drop(arrived);
    assert!(rig.spools().is_empty());
}

#[test]
fn only_empty_files_need_no_bytes() {
    let rig = rig();
    let mut raw = allowed(
        &rig,
        &json!([{"name": "a", "size": 0}, {"name": "b", "size": 0}]),
    );
    assert_eq!(raw.line().unwrap()["state"], "sending");
    let arrived = rig.endpoint().take_arrived().unwrap();
    assert_eq!(arrived.files.paths().len(), 2);
}

#[test]
fn bytes_out_of_order_or_too_many_close_the_connection() {
    let files = json!([{"name": "a", "size": 3}, {"name": "b", "size": 3}]);
    let cases: [(&str, u64, usize, usize); 6] = [
        ("the second file first", 7, 1, 3),
        ("more than the file has", 7, 0, 4),
        ("no bytes", 7, 0, 0),
        ("another send", 8, 0, 3),
        ("a file that is not there", 7, 2, 1),
        ("more than one message may hold", 7, 0, 256 * 1024 + 1),
    ];
    for (what, id, file, len) in cases {
        let rig = rig();
        let mut raw = allowed(&rig, &files);
        raw.data(id, file, &vec![0; len]);
        assert!(raw.is_closed(), "{what}");
        until("the send to end", || {
            rig.endpoint().incoming().is_none().then_some(())
        });
        assert!(rig.endpoint().take_arrived().is_none());
        rig.nothing_is_left();
    }
    // Going back to a file, and one byte after the last one.
    for (file, bytes) in [(0, &b"x"[..]), (1, b"x"), (2, b"x")] {
        let rig = rig();
        let mut raw = allowed(&rig, &files);
        raw.data(7, 0, b"abc");
        raw.data(7, 1, b"abc");
        assert_eq!(raw.line().unwrap()["state"], "sending");
        raw.data(7, file, bytes);
        assert!(raw.is_closed());
        until("the send to be withdrawn", || {
            rig.endpoint().take_arrived().is_none().then_some(())
        });
        rig.nothing_is_left();
    }
}

#[test]
fn bytes_that_stop_coming_fail_the_send() {
    let rig = rig_with(Timing {
        stall: Duration::from_millis(200),
        ..Timing::default()
    });
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 3}]));
    raw.data(7, 0, b"ab");
    let end = raw.line().unwrap();
    assert_eq!(
        (&end["state"], &end["reason"]),
        (&json!("failed"), &json!("stalled"))
    );
    assert!(rig.endpoint().take_arrived().is_none());
    rig.nothing_is_left();
    // The connection is still good, and the late byte is thrown away.
    raw.data(7, 0, b"c");
    raw.peer();
    assert_eq!(Timing::default().stall, Duration::from_secs(60));
}

/// With an id used again, bytes for the new send that come before its `ready`
/// would be taken for late ones of the old send, and thrown away.
#[test]
fn an_id_used_again_closes_the_connection() {
    for reused in [7, 6] {
        let rig = rig();
        let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 5}]));
        raw.tell(&json!({"type": "cancel", "id": 7}));
        assert_eq!(raw.line().unwrap()["state"], "cancelled");
        raw.ask(reused, &json!([{"name": "a.txt", "size": 5}]));
        assert!(raw.is_closed(), "{reused}");
        assert!(rig.endpoint().question().is_none());
    }
}

#[test]
fn a_cancel_from_either_side_deletes_the_bytes() {
    let rig = rig();
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 5}]));
    raw.data(7, 0, b"ab");
    until("the bytes", || {
        rig.endpoint().incoming().filter(|i| i.done == 2)
    });
    // By the client.
    raw.tell(&json!({"type": "cancel", "id": 7}));
    assert_eq!(raw.line().unwrap()["state"], "cancelled");
    rig.nothing_is_left();

    // By the person, with bytes on their way that cannot be called back.
    raw.ask(8, &json!([{"name": "a.txt", "size": 5}]));
    rig.endpoint().answer(rig.question().ticket, true);
    assert_eq!(raw.line().unwrap()["type"], "ready");
    let ticket = rig.endpoint().incoming().unwrap().ticket;
    rig.endpoint().report(ticket, Report::Cancelled);
    raw.data(8, 0, b"ab");
    assert_eq!(raw.line().unwrap()["state"], "cancelled");
    raw.data(8, 0, b"cde");
    rig.nothing_is_left();
    raw.peer();

    // By leaving, with the files at the app already.
    raw.ask(9, &json!([{"name": "a.txt", "size": 1}]));
    rig.endpoint().answer(rig.question().ticket, true);
    raw.line();
    raw.data(9, 0, b"x");
    raw.line();
    let arrived = rig.endpoint().take_arrived().unwrap();
    assert!(rig.endpoint().is_wanted(arrived.ticket));
    raw.stream.shutdown(Shutdown::Both).unwrap();
    until("the app to be told", || {
        (!rig.endpoint().is_wanted(arrived.ticket)).then_some(())
    });
    drop(arrived);
    rig.nothing_is_left();
}

#[test]
fn a_client_that_leaves_takes_its_question_with_it() {
    let rig = rig();
    let (writer, mut reader) = rig.connect();
    writer.look(true).unwrap();
    let Some(ServerMessage::Peer { id: peer, .. }) = reader.next().unwrap() else {
        panic!("no peer");
    };
    writer.send(1, &peer, vec![item("a", b"x")]).unwrap();
    let question = rig.question();
    writer.disconnect();
    assert_eq!(reader.next().unwrap(), None);
    until("the question to go", || {
        rig.endpoint().question().is_none().then_some(())
    });
    rig.endpoint().answer(question.ticket, true);
    assert!(rig.endpoint().incoming().is_none());
}

#[test]
fn a_client_that_never_reads_and_one_that_never_stops_are_dropped() {
    let rig = rig();
    let mut deaf = rig.proven();
    deaf.tell(&json!({"type": "look", "on": true}));
    let (writer, mut reader) = rig.connect();
    writer.look(true).unwrap();
    let (read, news) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(Some(message)) = reader.next() {
            if let ServerMessage::Peer { name, .. } = message {
                let _ = read.send(name);
            }
        }
    });
    // 8 MB of news in all, more than the socket and the queue hold together.
    // It waits for the client that reads, however slow the machine is.
    let mut peers = board();
    for round in 0..2000 {
        peers[0].name = format!("{round}{}", "x".repeat(4000));
        rig.endpoint().set_peers(peers.clone());
        if round % 25 == 0 {
            while news.recv().expect("the client that reads was dropped") != peers[0].name {}
        }
    }
    // Once this one has left there is room for two, so the deaf one is gone.
    writer.disconnect();
    until("room for two", || {
        let mut two = [rig.proven(), rig.proven()];
        two.iter_mut()
            .all(|raw| {
                raw.tell(&json!({"type": "look", "on": true}));
                raw.line().is_some()
            })
            .then_some(())
    });

    // Never stops.
    let mut noisy = until("a free place", || {
        let mut raw = rig.proven();
        raw.tell(&json!({"type": "look", "on": true}));
        raw.line().map(|_| raw)
    });
    for _ in 0..200 {
        noisy.tell(&json!({"type": "look", "on": false}));
    }
    assert!(noisy.is_closed());
}

/// Two connections do not get two allowances: it belongs to the token.
#[test]
fn two_clients_share_one_allowance_of_messages() {
    let burst = "{\"type\":\"look\",\"on\":false}\n".repeat(19);
    let closed = |raw: &mut Raw| {
        // A receiver is told to whoever may still speak, a second later.
        std::thread::sleep(Duration::from_millis(1100));
        raw.tell(&json!({"type": "look", "on": true}));
        raw.line().is_none()
    };
    // More than once, in case the second ended between the two bursts.
    until("one of the two to be dropped", || {
        let rig = rig();
        let mut two = [rig.proven(), rig.proven()];
        for raw in &mut two {
            raw.say(burst.as_bytes());
        }
        two.iter_mut().any(closed).then_some(())
    });
}

/// The window draws its progress ten times a second, not once for each piece.
#[test]
fn bytes_that_come_in_do_not_wake_the_window_each_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = std::sync::Arc::new(AtomicUsize::new(0));
    let watch = watch();
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let token = Token::generate();
    let count = std::sync::Arc::clone(&wakes);
    let endpoint = Endpoint::start(
        runtime.handle(),
        0,
        token.clone(),
        root.path().to_path_buf(),
        move || {
            count.fetch_add(1, Ordering::Relaxed);
        },
    )
    .unwrap();
    endpoint.set_peers(board());
    let rig = Rig {
        port: endpoint.port(),
        endpoint: Some(endpoint),
        token,
        root,
        runtime: Some(runtime),
        _watch: watch,
    };
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 500}]));
    let (before, start) = (wakes.load(Ordering::Relaxed), Instant::now());
    for _ in 0..500 {
        raw.data(7, 0, b"x");
    }
    assert_eq!(raw.line().unwrap()["state"], "sending");
    let woken = wakes.load(Ordering::Relaxed) - before;
    let most = start.elapsed().as_millis() / 100 + 5;
    assert!(woken as u128 <= most, "{woken} times, not {most}");
}

#[test]
fn a_control_line_without_end_closes_the_connection() {
    let rig = rig();
    let mut raw = rig.proven();
    raw.peer();
    raw.say(&vec![b' '; 128 * 1024 + 70_000]);
    assert!(raw.is_closed());
}

/// Everything the endpoint says in a whole session, byte by byte.
#[test]
fn nothing_that_goes_out_holds_a_secret_or_an_address() {
    let rig = rig();
    let mut raw = allowed(&rig, &json!([{"name": "a.txt", "size": 1}]));
    raw.data(7, 0, b"x");
    raw.line();
    let arrived = rig.endpoint().take_arrived().unwrap();
    rig.endpoint()
        .report(arrived.ticket, Report::Failed(Reason::NotSent));
    raw.line();
    raw.tell(
        &json!({"type": "send", "id": 8, "peer": "x", "files": [{"name": "../b", "size": 1}]}),
    );
    assert_eq!(raw.line().unwrap()["reason"], "bad_name");
    rig.endpoint().set_peers(vec![]);
    assert_eq!(raw.line().unwrap()["type"], "peer_gone");
    let text = String::from_utf8(raw.got).unwrap();
    assert!(text.contains("\"proof\"") && text.contains("Board"));
    for secret in SECRETS {
        assert!(!text.contains(secret));
    }
    assert!(!text.contains(rig.token.expose()));
    assert!(!text.contains(rig.root.path().to_str().unwrap()));
    // As a value of its own: the digits may turn up inside a random id.
    assert!(!text.contains(&format!(":{}", rig.port)));
}

/// A read of a test must not wait for ever: one that did kept a run on
/// Windows busy for 40 minutes.
#[test]
fn a_read_in_a_test_gives_up_by_itself() {
    let rig = rig();
    let (_writer, mut reader) = rig.connect();
    reader.wait_at_most(Duration::from_millis(200)).unwrap();
    let started = Instant::now();
    // Nothing was asked, so nothing comes, and the endpoint does not hang up.
    let kind = reader.next().unwrap_err().kind();
    assert!(matches!(
        kind,
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
    assert!(started.elapsed() < PATIENCE);
}
