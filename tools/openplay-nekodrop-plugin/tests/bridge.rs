//! The plugin between two pipes that stand in for NekoDrop, and a real
//! endpoint of `openplay-local-send` whose question the test answers. One
//! process: no NekoDrop, no OpenPlay window, no receiver.

use std::io::{BufRead, BufReader, PipeWriter, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use openplay_local_send::{Endpoint, Peer, Question, Report, Token};
use serde_json::{json, Value};
use tokio::runtime::Runtime;

/// How long a test waits for something that must happen.
const PATIENCE: Duration = Duration::from_secs(20);

/// The OpenPlay app's part: the endpoint, and the person who answers.
struct OpenPlay {
    // Dropped first: the endpoint lives on the runtime.
    endpoint: Option<Endpoint<()>>,
    token: Token,
    port: u16,
    root: tempfile::TempDir,
    _runtime: Runtime,
}

fn board() -> Vec<Peer<()>> {
    vec![Peer {
        key: "board".into(),
        name: "Board".into(),
        target: (),
    }]
}

fn openplay() -> OpenPlay {
    openplay_on(0, Token::generate())
}

fn openplay_on(port: u16, token: Token) -> OpenPlay {
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::start(
        runtime.handle(),
        port,
        token.clone(),
        root.path().to_path_buf(),
        || {},
    )
    .unwrap();
    endpoint.set_peers(board());
    OpenPlay {
        port: endpoint.port(),
        endpoint: Some(endpoint),
        token,
        root,
        _runtime: runtime,
    }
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

impl OpenPlay {
    fn endpoint(&self) -> &Endpoint<()> {
        self.endpoint.as_ref().unwrap()
    }

    fn question(&self) -> Question<()> {
        until("a question", || self.endpoint().question())
    }

    fn config(&self) -> Value {
        json!({"do": "config", "values": {"token": self.token.expose(), "port": self.port}})
    }

    /// A plugin that has this endpoint's token and port.
    fn plugin(&self) -> Plugin {
        let mut plugin = Plugin::start(vec![self.token.expose().to_string()]);
        plugin.say(&self.config());
        plugin
    }

    /// No copy of a file is left with the endpoint.
    fn nothing_is_left(&self) {
        until("the copies to be deleted", || {
            let left = std::fs::read_dir(self.root.path()).unwrap().count();
            (left == 0).then_some(())
        });
    }
}

/// NekoDrop's part: writes the plugin's stdin and reads its stdout.
struct Plugin {
    input: Option<PipeWriter>,
    lines: Receiver<String>,
    /// What must never be in a line the plugin writes.
    secrets: Vec<String>,
}

impl Plugin {
    fn start(secrets: Vec<String>) -> Self {
        let (stdin, input) = std::io::pipe().unwrap();
        let (output, stdout) = std::io::pipe().unwrap();
        std::thread::spawn(move || openplay_nekodrop_plugin::run(BufReader::new(stdin), stdout));
        let (found, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if found.send(line.unwrap()).is_err() {
                    return;
                }
            }
        });
        Self {
            input: Some(input),
            lines,
            secrets,
        }
    }

    fn say_bytes(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(bytes).unwrap();
        input.write_all(b"\n").unwrap();
    }

    fn say(&mut self, line: &Value) {
        self.say_bytes(line.to_string().as_bytes());
    }

    fn send(&mut self, id: Value, peer: &str, files: &[&Path]) {
        let files: Vec<&str> = files.iter().map(|path| path.to_str().unwrap()).collect();
        self.say(&json!({"do": "send", "id": id, "peer": peer, "files": files}));
    }

    /// The next event. Whatever the plugin writes must be one of the three
    /// events of the documentation, with no secret in it.
    fn next(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(PATIENCE)
            .expect("the plugin wrote nothing more");
        for secret in &self.secrets {
            assert!(!line.contains(secret.as_str()), "a secret in: {line}");
        }
        let event: Value = serde_json::from_str(&line).expect("a line that is not JSON");
        let fields: Vec<&str> = event
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        match event["event"].as_str() {
            Some("peer") => assert_eq!(fields, ["event", "id", "model", "name"]),
            Some("peer_gone") => assert_eq!(fields, ["event", "id"]),
            Some("send") => {
                let state = event["state"].as_str().unwrap();
                assert!(
                    ["sending", "sent", "declined", "cancelled", "failed"].contains(&state),
                    "{line}"
                );
                assert!(event["done"].is_u64() && event["total"].is_u64(), "{line}");
                assert_eq!(event.get("reason").is_some(), state == "failed", "{line}");
            }
            _ => panic!("not an event of the documentation: {line}"),
        }
        event
    }

    /// The next event that fits. Others before it are passed over.
    fn find(&self, fits: impl Fn(&Value) -> bool) -> Value {
        loop {
            let event = self.next();
            if fits(&event) {
                return event;
            }
        }
    }

    /// The id of the receiver "Board", as NekoDrop would have it.
    fn board(&mut self) -> String {
        self.say(&json!({"do": "look", "on": true}));
        let peer = self.find(|e| e["event"] == "peer");
        assert_eq!(peer["name"], "Board");
        peer["id"].as_str().unwrap().to_string()
    }

    /// The next news of the send `id`, in the given state.
    fn state(&self, id: &Value, state: &str) -> Value {
        // Whatever ends the send is found too, so that a wrong end is seen.
        let event = self.find(|e| {
            e["event"] == "send"
                && e["id"] == *id
                && (e["state"] == state || e["state"] != "sending")
        });
        assert_eq!(event["state"], state, "{event}");
        event
    }

    fn failed(&self, id: &Value) -> String {
        self.state(id, "failed")["reason"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The plugin is gone: it closed its stdout.
    fn is_over(&self) {
        let end = Instant::now() + PATIENCE;
        loop {
            match self
                .lines
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => panic!("the plugin did not stop"),
            }
        }
    }

    /// The plugin stops without another line.
    fn is_over_with_no_more_events(&self) {
        match self.lines.recv_timeout(PATIENCE) {
            Err(RecvTimeoutError::Disconnected) => {}
            other => panic!("not the end: {other:?}"),
        }
    }

    /// Ends it as NekoDrop does when it goes away: stdin closes.
    fn end(mut self) {
        self.input = None;
        self.is_over();
    }
}

fn file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A port on which nothing listens.
fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[test]
fn look_lists_the_receivers_of_openplay_and_tells_when_one_goes() {
    let openplay = openplay();
    let mut plugin = openplay.plugin();
    let id = plugin.board();
    assert_eq!(
        plugin.lines.try_recv().ok(),
        None,
        "one receiver, one event"
    );

    let mut two = board();
    two.push(Peer {
        key: "tv".into(),
        name: "TV".into(),
        target: (),
    });
    openplay.endpoint().set_peers(two);
    let tv = plugin.find(|e| e["event"] == "peer" && e["name"] == "TV");
    assert_eq!(tv["model"], "OpenPlay");
    assert_ne!(tv["id"], id.as_str());

    openplay.endpoint().set_peers(Vec::new());
    let mut gone = [plugin.next(), plugin.next()].map(|e| {
        assert_eq!(e["event"], "peer_gone");
        e["id"].as_str().unwrap().to_string()
    });
    gone.sort();
    let mut both = [id, tv["id"].as_str().unwrap().to_string()];
    both.sort();
    assert_eq!(gone, both);

    plugin.say(&json!({"do": "quit"}));
    plugin.is_over();
}

#[test]
fn an_accepted_send_delivers_the_bytes_and_reports_sent() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    // More than two pieces, so the file is streamed.
    let big: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    let paths = [
        file(dir.path(), "photo.jpg", &big),
        file(dir.path(), "empty.txt", b""),
        file(dir.path(), "note.txt", b"hello"),
    ];
    let mut plugin = openplay.plugin();
    plugin
        .secrets
        .push(dir.path().to_str().unwrap().to_string());
    let board = plugin.board();

    let id = json!("send-b");
    plugin.send(id.clone(), &board, &[&paths[0], &paths[1], &paths[2]]);
    let total = big.len() as u64 + 5;
    let waiting = plugin.state(&id, "sending");
    assert_eq!(
        (&waiting["done"], &waiting["total"]),
        (&json!(0), &json!(total))
    );

    let question = openplay.question();
    let asked: Vec<(&str, u64)> = question
        .files
        .iter()
        .map(|f| (f.name.as_str(), f.size))
        .collect();
    assert_eq!(
        asked,
        [
            ("photo.jpg", big.len() as u64),
            ("empty.txt", 0),
            ("note.txt", 5)
        ]
    );
    // No byte goes before the person pressed Send.
    assert!(openplay.endpoint().incoming().is_none());
    openplay.endpoint().answer(question.ticket, true);
    let arrived = until("the files", || openplay.endpoint().take_arrived());
    let got: Vec<Vec<u8>> = arrived
        .files
        .paths()
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert!(got == [big.clone(), Vec::new(), b"hello".to_vec()]);

    openplay
        .endpoint()
        .report(arrived.ticket, Report::Progress(700_000));
    let going = plugin.find(|e| e["event"] == "send" && e["done"] == 700_000);
    assert_eq!(
        (&going["state"], &going["id"], &going["total"]),
        (&json!("sending"), &id, &json!(total))
    );
    openplay.endpoint().report(arrived.ticket, Report::Sent);
    let sent = plugin.state(&id, "sent");
    assert_eq!(
        (&sent["done"], &sent["total"]),
        (&json!(total), &json!(total))
    );
    drop(arrived);
    openplay.nothing_is_left();

    // A second send on the same connection, with an id that sorts lower and
    // is a number: OpenPlay's own ids keep going up.
    let id = json!(3);
    plugin.send(id.clone(), &board, &[&paths[2]]);
    let question = openplay.question();
    openplay.endpoint().answer(question.ticket, true);
    let arrived = until("the file", || openplay.endpoint().take_arrived());
    openplay.endpoint().report(arrived.ticket, Report::Sent);
    plugin.state(&id, "sent");
    plugin.end();
}

#[test]
fn a_refusal_in_openplay_reports_declined_and_no_byte_went() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    let id = json!("one");
    plugin.send(id.clone(), &board, &[&path]);
    let question = openplay.question();
    openplay.endpoint().answer(question.ticket, false);
    plugin.state(&id, "declined");
    openplay.nothing_is_left();

    // Asked again at once, OpenPlay makes the plugin wait: a failure in words.
    let id = json!("two");
    plugin.send(id.clone(), &board, &[&path]);
    assert!(plugin.failed(&id).contains("refused"));
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn a_cancel_takes_the_question_back() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    let id = json!(41);
    plugin.send(id.clone(), &board, &[&path]);
    openplay.question();
    // A cancel for a send that is not there does nothing.
    plugin.say(&json!({"do": "cancel", "id": 42}));
    plugin.say(&json!({"do": "cancel", "id": "41"}));
    assert!(openplay.endpoint().question().is_some());
    plugin.say(&json!({"do": "cancel", "id": 41}));
    plugin.state(&id, "cancelled");
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn a_file_that_shrinks_after_the_question_fails_the_send() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.bin", &[7; 300_000]);
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    let id = json!("shrinks");
    plugin.send(id.clone(), &board, &[&path]);
    let question = openplay.question();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(10)
        .unwrap();
    openplay.endpoint().answer(question.ticket, true);
    assert!(plugin.failed(&id).contains("could not be read"));
    // OpenPlay was told, and keeps nothing.
    until("the send to be over", || {
        openplay.endpoint().incoming().is_none().then_some(())
    });
    assert!(openplay.endpoint().take_arrived().is_none());
    openplay.nothing_is_left();
    plugin.end();
}

#[test]
fn with_openplay_absent_a_send_fails_in_plain_words_and_the_plugin_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let token = Token::generate();
    let port = free_port();
    let mut plugin = Plugin::start(vec![token.expose().to_string()]);

    // Before the settings came there is no token.
    plugin.send(json!(1), "x", &[&path]);
    assert!(plugin.failed(&json!(1)).contains("token"));
    plugin.say(&json!({"do": "config", "values": {"token": "not a token", "port": port}}));
    plugin.send(json!(2), "x", &[&path]);
    assert!(plugin.failed(&json!(2)).contains("token"));

    plugin.say(&json!({"do": "config", "values": {"token": token.expose(), "port": port}}));
    plugin.send(json!(3), "x", &[&path]);
    assert!(plugin.failed(&json!(3)).contains("Start OpenPlay"));
    plugin.say(&json!({"do": "look", "on": true}));
    plugin.send(json!(4), "x", &[&path]);
    assert!(plugin.failed(&json!(4)).contains("Start OpenPlay"));

    // OpenPlay is started later: the plugin finds it by itself.
    let openplay = openplay_on(port, token);
    let peer = plugin.find(|e| e["event"] == "peer");
    assert_eq!(peer["name"], "Board");
    let board = peer["id"].as_str().unwrap().to_string();

    // And when OpenPlay is switched off, its receivers and sends go with it.
    plugin.send(json!(5), &board, &[&path]);
    plugin.state(&json!(5), "sending");
    openplay.question();
    drop(openplay);
    let mut seen = [plugin.next(), plugin.next()].map(|e| e["event"].as_str().unwrap().to_string());
    seen.sort();
    assert_eq!(seen, ["peer_gone", "send"]);
    plugin.send(json!(6), &board, &[&path]);
    assert!(plugin.failed(&json!(6)).contains("Start OpenPlay"));
    plugin.end();
}

#[test]
fn another_token_than_openplays_is_told_and_nothing_is_listed() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let other = Token::generate();
    let mut plugin = Plugin::start(vec![other.expose().to_string()]);
    plugin
        .say(&json!({"do": "config", "values": {"token": other.expose(), "port": openplay.port}}));
    plugin.say(&json!({"do": "look", "on": true}));
    plugin.send(json!("a"), "x", &[&path]);
    assert!(plugin
        .failed(&json!("a"))
        .contains("not the one OpenPlay shows"));
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn hostile_lines_are_passed_over_and_a_send_with_an_id_is_always_answered() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    plugin
        .secrets
        .push(dir.path().to_str().unwrap().to_string());
    let board = plugin.board();

    let long = vec![b'a'; 5 * 1024 * 1024];
    let nested = "[".repeat(200_000);
    let lines: [&[u8]; 14] = [
        b"",
        b"\r",
        b"hello",
        b"{",
        b"null",
        b"[1,2,3]",
        &[0xff, 0xfe, 0x00, 0x80],
        &long,
        nested.as_bytes(),
        br#"{"do":"send"}"#,
        br#"{"do":"send","id":[1],"peer":"x","files":[]}"#,
        br#"{"do":"reply","seq":1,"ok":false,"error":"permission: notify"}"#,
        br#"{"do":"answer","id":"x","accept":true}"#,
        br#"{"do":"look","on":1}"#,
    ];
    for line in lines {
        plugin.say_bytes(line);
    }

    let missing = dir.path().join("missing.txt");
    let refused = [
        (json!({"do": "send", "id": "r1"}), "could not be read"),
        (
            json!({"do": "send", "id": "r2", "peer": 7, "files": []}),
            "could not be read",
        ),
        (
            json!({"do": "send", "id": "r3", "peer": board, "files": "a.txt"}),
            "could not be read",
        ),
        (
            json!({"do": "send", "id": "r4", "peer": board, "files": [{"path": "a"}]}),
            "could not be read",
        ),
        (
            json!({"do": "send", "id": "r5", "peer": board, "files": [dir.path()]}),
            "Only files",
        ),
        (
            json!({"do": "send", "id": "r6", "peer": board, "files": [path, missing]}),
            "Only files",
        ),
        (
            json!({"do": "send", "id": "r7", "peer": board, "files": [""]}),
            "Only files",
        ),
        (
            json!({"do": "send", "id": "r8", "peer": board, "files": []}),
            "no file",
        ),
        (
            json!({"do": "send", "id": "r9", "peer": "nobody", "files": [path]}),
            "no longer there",
        ),
    ];
    for (line, reason) in &refused {
        plugin.say(line);
        let said = plugin.failed(&line["id"]);
        assert!(said.contains(reason), "{said}");
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        plugin.send(json!("link"), &board, &[&link]);
        assert!(plugin.failed(&json!("link")).contains("Only files"));
    }
    // Nobody was asked about any of it, and the plugin still works.
    assert!(openplay.endpoint().question().is_none());
    plugin.send(json!("good"), &board, &[&path]);
    let question = openplay.question();
    openplay.endpoint().answer(question.ticket, true);
    let arrived = until("the file", || openplay.endpoint().take_arrived());
    openplay.endpoint().report(arrived.ticket, Report::Sent);
    plugin.state(&json!("good"), "sent");
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn a_file_list_over_the_limits_is_refused_before_openplay_is_asked() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();

    // 101 files, and 20,000: no file is opened, and OpenPlay hears nothing.
    for (id, count) in [(json!("101"), 101), (json!("many"), 20_000)] {
        let files = vec![path.to_str().unwrap(); count];
        plugin.say(&json!({"do": "send", "id": id, "peer": board, "files": files}));
        assert!(plugin.failed(&id).contains("Too many files"));
    }
    // 100 is allowed as far as the plugin goes.
    let files = vec![path.as_path(); 100];
    plugin.send(json!("100"), &board, &files);
    assert_eq!(openplay.question().files.len(), 100);
    plugin.say(&json!({"do": "cancel", "id": "100"}));
    plugin.state(&json!("100"), "cancelled");

    // More than 2 GiB together. A file with a hole: nothing is written.
    #[cfg(unix)]
    {
        let huge = dir.path().join("huge.bin");
        let made = std::fs::File::create(&huge).unwrap();
        made.set_len(2 * 1024 * 1024 * 1024 + 1).unwrap();
        plugin.send(json!("huge"), &board, &[&path, &huge]);
        assert!(plugin.failed(&json!("huge")).contains("too big"));
    }
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn the_plugin_stops_on_quit_and_when_stdin_ends() {
    let mut plugin = Plugin::start(Vec::new());
    plugin.say(&json!({"do": "config", "values": {}}));
    plugin.say(&json!({"do": "quit"}));
    plugin.is_over();

    // With a send open and nothing said first.
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    plugin.send(json!(1), &board, &[&path]);
    openplay.question();
    plugin.end();
    // The question goes with the plugin.
    until("the question to go", || {
        openplay.endpoint().question().is_none().then_some(())
    });
}

#[test]
fn lines_that_come_faster_than_they_are_answered_wait_outside_the_plugin() {
    const LINES: usize = 200_000;
    let (stdin, mut input) = std::io::pipe().unwrap();
    let (output, stdout) = std::io::pipe().unwrap();
    std::thread::spawn(move || openplay_nekodrop_plugin::run(BufReader::new(stdin), stdout));
    // Each line gets an answer, and nobody reads the answers yet.
    let writing = std::thread::spawn(move || {
        for id in 0..LINES {
            let line = format!("{}\n", json!({"do": "send", "id": id}));
            input.write_all(line.as_bytes()).unwrap();
        }
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        !writing.is_finished(),
        "the plugin took in lines that it could not answer"
    );
    // Once NekoDrop reads, every line is answered.
    assert_eq!(BufReader::new(output).lines().count(), LINES);
    writing.join().unwrap();
}

#[test]
fn sends_do_not_knock_on_openplay_more_often_than_the_wait_allows() {
    // Something that takes every caller and hangs up.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (told, callers) = mpsc::channel();
    std::thread::spawn(move || {
        for caller in listener.incoming() {
            drop(caller);
            if told.send(()).is_err() {
                return;
            }
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let token = Token::generate();
    let mut plugin = Plugin::start(vec![token.expose().to_string()]);
    plugin.say(&json!({"do": "config", "values": {"token": token.expose(), "port": port}}));
    for id in 0..30 {
        plugin.send(json!(id), "x", &[&path]);
        assert!(plugin.failed(&json!(id)).contains("Start OpenPlay"));
    }
    assert_eq!(callers.try_iter().count(), 1);
    plugin.end();
}

#[test]
fn one_send_at_a_time_and_one_cancel_for_each() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    plugin.send(json!("first"), &board, &[&path]);
    let question = openplay.question();

    // While it is open, others are refused here: no file of theirs is opened
    // and OpenPlay hears nothing of them.
    for id in 0..200 {
        plugin.send(json!(id), &board, &[&path]);
        assert!(plugin.failed(&json!(id)).contains("One send at a time"));
    }
    assert_eq!(openplay.question().ticket, question.ticket);

    // However often NekoDrop cancels, OpenPlay is told once. More would be a
    // flood, for which OpenPlay hangs up.
    for _ in 0..200 {
        plugin.say(&json!({"do": "cancel", "id": "first"}));
    }
    plugin.state(&json!("first"), "cancelled");
    assert!(openplay.endpoint().question().is_none());
    plugin.end();
}

#[test]
fn receivers_are_few_and_their_names_short_and_plain() {
    let openplay = openplay();
    let mut many: Vec<Peer<()>> = (0..100)
        .map(|n| Peer {
            key: format!("k{n}"),
            name: format!("Board {n}"),
            target: (),
        })
        .collect();
    many[0].name = format!("Bo\u{7}ard\r\n\u{1b}[31m{}", "é".repeat(300));
    openplay.endpoint().set_peers(many);
    let mut plugin = openplay.plugin();
    plugin.say(&json!({"do": "look", "on": true}));

    let first = plugin.next();
    let name = first["name"].as_str().unwrap();
    assert!(name.starts_with("Board[31mééé"), "{name}");
    assert_eq!(name.chars().count(), 64);
    let mut shown = vec![first["id"].as_str().unwrap().to_string()];
    for _ in 1..64 {
        let peer = plugin.next();
        assert_eq!(peer["event"], "peer");
        shown.push(peer["id"].as_str().unwrap().to_string());
    }

    // The 36 others were not shown, and nothing is said when they go.
    openplay.endpoint().set_peers(Vec::new());
    let mut gone: Vec<String> = (0..64)
        .map(|_| {
            let event = plugin.next();
            assert_eq!(event["event"], "peer_gone");
            event["id"].as_str().unwrap().to_string()
        })
        .collect();
    shown.sort();
    gone.sort();
    assert_eq!(shown, gone);
    plugin.say(&json!({"do": "quit"}));
    plugin.is_over();
}

#[test]
fn an_id_used_again_while_its_send_is_open_ends_that_send_with_an_answer() {
    let openplay = openplay();
    let dir = tempfile::tempdir().unwrap();
    let path = file(dir.path(), "a.txt", b"hello");
    let mut plugin = openplay.plugin();
    let board = plugin.board();
    let id = json!("twice");
    plugin.send(id.clone(), &board, &[&path]);
    plugin.state(&id, "sending");
    openplay.question();
    plugin.send(id.clone(), &board, &[&path]);
    // One id cannot be two sends: NekoDrop is told it failed, and OpenPlay
    // that it is taken back, so that both know the same.
    assert!(plugin.failed(&id).contains("used twice"));
    until("the question to go", || {
        openplay.endpoint().question().is_none().then_some(())
    });
    // Nothing more is said about it.
    plugin.say(&json!({"do": "cancel", "id": "twice"}));
    plugin.say(&json!({"do": "look", "on": false}));
    plugin.say(&json!({"do": "quit"}));
    plugin.is_over_with_no_more_events();
}
