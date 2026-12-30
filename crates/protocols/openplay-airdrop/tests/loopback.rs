//! The receiver against a minimal sender written for these tests, in one
//! process, over real TLS on the loopback interface. The sender here is
//! built from the same understanding of the protocol as the receiver, so
//! these tests show the receiver's rules hold, not that an Apple device
//! would be understood.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use openplay_airdrop::cpio::write::{end, newc, FILE, FOLDER, SYMLINK};
use openplay_airdrop::{
    gzip, Config, Event, Limits, Question, Receiver, Request, RequestNote, UploadError,
};
use openplay_crypto::CertificateManager;
use plist::{Dictionary, Value};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

// ── The receiver under test ──

struct Rig {
    _receiver: Receiver,
    events: mpsc::Receiver<Event>,
    requests: mpsc::Receiver<RequestNote>,
    dir: tempfile::TempDir,
    addr: SocketAddr,
}

async fn rig(limits: Limits) -> Rig {
    let loopback = if_addrs::get_if_addrs()
        .unwrap()
        .into_iter()
        .find(|i| i.is_loopback() && i.ip().is_ipv4())
        .expect("a loopback interface")
        .name;
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::new(loopback, dir.path());
    config.port = 0;
    config.advertise = false;
    config.computer_name = "Test PC".into();
    config.limits = limits;
    let tls = CertificateManager::generate()
        .unwrap()
        .server_config()
        .unwrap();
    let (receiver, channels) = Receiver::start(config, tls).await.unwrap();
    let addr = *receiver
        .local_addrs()
        .iter()
        .find(|a| a.is_ipv4())
        .expect("an IPv4 loopback address");
    Rig {
        _receiver: receiver,
        events: channels.events,
        requests: channels.requests,
        dir,
        addr,
    }
}

impl Rig {
    /// The next question, skipping any other event.
    async fn question(&mut self) -> Question {
        loop {
            match timeout(Duration::from_secs(10), self.events.recv()).await {
                Ok(Some(Event::Question(q))) => return q,
                Ok(Some(_)) => {}
                other => panic!("no question: {other:?}"),
            }
        }
    }

    /// The next event.
    async fn outcome(&mut self) -> Event {
        match timeout(Duration::from_secs(10), self.events.recv()).await {
            Ok(Some(event)) => event,
            other => panic!("no event: {other:?}"),
        }
    }

    /// Every event already there, without waiting.
    fn drain(&mut self) -> Vec<Event> {
        let mut all = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            all.push(event);
        }
        all
    }

    /// The names in the destination folder, hidden half files included.
    fn saved(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// The shipped limits, without the pause between two questions and with
/// room for the several connections a test opens from one address.
fn quick() -> Limits {
    Limits {
        question_gap: Duration::ZERO,
        max_per_address: 16,
        ..Limits::default()
    }
}

// ── The minimal sender ──

type Client = TlsStream<TcpStream>;

async fn try_connect(addr: SocketAddr) -> std::io::Result<Client> {
    let (config, _seen) = openplay_crypto::client_config_unpinned().unwrap();
    let tcp = TcpStream::connect(addr).await?;
    let name = ServerName::try_from("openplay.local").unwrap();
    TlsConnector::from(config).connect(name, tcp).await
}

async fn connect(addr: SocketAddr) -> Client {
    try_connect(addr).await.unwrap()
}

/// The status and body of one answer.
async fn answer(c: &mut Client) -> std::io::Result<(u16, Vec<u8>)> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(c.read_u8().await?);
    }
    let head = String::from_utf8(head).unwrap();
    let status = head[9..12].parse().unwrap();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .map_or(0, |v| v.trim().parse().unwrap());
    let mut body = vec![0u8; length];
    c.read_exact(&mut body).await?;
    Ok((status, body))
}

/// A request with a body of known length.
async fn post(c: &mut Client, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let head = format!(
        "POST {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    c.write_all(head.as_bytes()).await.unwrap();
    c.write_all(body).await.unwrap();
    c.flush().await.unwrap();
    answer(c).await.unwrap()
}

/// A request with a chunked body, as an upload is sent. The receiver may
/// answer and stop reading before the end, so a failed write is not an
/// error here: the answer is what counts.
async fn post_chunked(c: &mut Client, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let mut out =
        format!("POST {path} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes();
    for piece in body.chunks(1000) {
        out.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        out.extend_from_slice(piece);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    let _ = c.write_all(&out).await;
    let _ = c.flush().await;
    answer(c).await.unwrap()
}

fn bplist(dict: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    Value::Dictionary(dict).to_writer_binary(&mut out).unwrap();
    out
}

/// The body of `/Ask` for these files (`true` marks a folder).
fn ask_body(sender: &str, files: &[(&str, bool)]) -> Vec<u8> {
    let list = files
        .iter()
        .map(|(name, is_folder)| {
            let mut f = Dictionary::new();
            f.insert("FileName".into(), Value::String((*name).into()));
            f.insert("FileBomPath".into(), Value::String(format!("./{name}")));
            f.insert("FileIsDirectory".into(), Value::Boolean(*is_folder));
            Value::Dictionary(f)
        })
        .collect();
    let mut dict = Dictionary::new();
    dict.insert("SenderComputerName".into(), Value::String(sender.into()));
    dict.insert("Files".into(), Value::Array(list));
    bplist(dict)
}

/// A gzip cpio archive of these entries, in the new character format.
fn archive(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut a = Vec::new();
    newc(&mut a, ".", FOLDER, b"");
    for (path, mode, data) in entries {
        newc(&mut a, path, *mode, data);
    }
    end(&mut a, true);
    gzip(&a)
}

/// Asks on `c` and answers the question as told; gives the status.
async fn ask(rig: &mut Rig, c: &mut Client, files: &[(&str, bool)], accept: bool) -> u16 {
    let body = ask_body("Ann's phone", files);
    let (reply, ()) = tokio::join!(post(c, "/Ask", &body), async {
        let q = rig.question().await;
        if accept {
            q.accept();
        } else {
            q.refuse();
        }
    });
    reply.0
}

/// A whole accepted transfer on a new connection: the upload's status and
/// what the receiver reported.
async fn accepted_upload(rig: &mut Rig, files: &[(&str, bool)], packed: &[u8]) -> (u16, Event) {
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(rig, &mut c, files, true).await, 200);
    let (status, _) = post_chunked(&mut c, "/Upload", packed).await;
    (status, rig.outcome().await)
}

/// A binary property list of a few kilobytes whose lists name one another
/// again and again: `n` to the power of `levels` strings once unfolded.
fn bomb(levels: usize, n: usize) -> Vec<u8> {
    let mut out = b"bplist00".to_vec();
    let mut offsets = vec![out.len()];
    out.push(0xd1);
    out.extend_from_slice(&((levels + 1) as u16).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    for level in 1..=levels {
        offsets.push(out.len());
        out.extend_from_slice(&[0xaf, 0x11]);
        out.extend_from_slice(&(n as u16).to_be_bytes());
        for _ in 0..n {
            out.extend_from_slice(&((level + 1) as u16).to_be_bytes());
        }
    }
    offsets.push(out.len());
    out.extend_from_slice(&[0x51, b'k']);
    let table = out.len();
    for o in &offsets {
        out.extend_from_slice(&(*o as u32).to_be_bytes());
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 4, 2]);
    out.extend_from_slice(&(offsets.len() as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&(table as u64).to_be_bytes());
    out
}

fn noise(len: usize) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap()
}

// ── Accept and refuse ──

#[tokio::test(flavor = "multi_thread")]
async fn accept_saves_the_exact_bytes_on_one_connection() {
    let mut rig = rig(quick()).await;
    let mut c = connect(rig.addr).await;

    let (status, body) = post(&mut c, "/Discover", &bplist(Dictionary::new())).await;
    assert_eq!(status, 200);
    let d = Value::from_reader(std::io::Cursor::new(body)).unwrap();
    let d = d.as_dictionary().unwrap();
    assert_eq!(d["ReceiverComputerName"].as_string(), Some("Test PC"));
    assert!(!d.contains_key("ReceiverRecordData"), "no identity is sent");

    let photo = noise(700_000);
    let files = [("photo.jpg", false), ("note.txt", false), ("Trip", true)];
    let body = ask_body("Ann's phone", &files);
    let (reply, ()) = tokio::join!(post(&mut c, "/Ask", &body), async {
        let q = rig.question().await;
        assert!(q.address().is_loopback());
        let text = q.text();
        assert!(text.starts_with("\"Ann's phone\" (name chosen by the sender) at 127.0.0.1"));
        assert!(text.contains("3 items: photo.jpg, note.txt, Trip (folder, contents not listed)"));
        q.accept();
    });
    assert_eq!(reply.0, 200);
    assert!(rig.saved().is_empty(), "nothing is saved by the Ask");

    let packed = archive(&[
        ("./photo.jpg", FILE, &photo),
        ("./note.txt", FILE, b"hello"),
        ("./Trip", FOLDER, b""),
        ("./Trip/day1.jpg", FILE, b"one"),
    ]);
    let (status, _) = post_chunked(&mut c, "/Upload", &packed).await;
    assert_eq!(status, 200);
    let Event::Saved { files: saved, .. } = rig.outcome().await else {
        panic!("not saved");
    };
    assert_eq!(saved.len(), 3);
    assert_eq!(rig.saved(), ["Trip", "note.txt", "photo.jpg"]);
    assert_eq!(read(rig.dir.path(), "photo.jpg"), photo);
    assert_eq!(read(rig.dir.path(), "note.txt"), b"hello");
    assert_eq!(read(rig.dir.path(), "Trip/day1.jpg"), b"one");

    // The permission was for one upload: the same archive again is refused.
    let mut c = connect(rig.addr).await;
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert_eq!(rig.saved(), ["Trip", "note.txt", "photo.jpg"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_question_accepts_nothing() {
    let mut rig = rig(quick()).await;
    let mut c = connect(rig.addr).await;
    let body = ask_body("x", &[("a.txt", false)]);
    let (reply, ()) = tokio::join!(post(&mut c, "/Ask", &body), async {
        drop(rig.question().await);
    });
    assert_eq!(reply.0, 403);
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn refuse_saves_nothing_and_cools_the_address_down() {
    let mut rig = rig(Limits {
        refusal_cooldown: Duration::from_millis(600),
        ..quick()
    })
    .await;
    let files = [("a.txt", false)];
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &files, false).await, 403);

    // The upload is refused before its body is read.
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());

    // Asking again at once raises no question.
    rig.drain();
    let mut c = connect(rig.addr).await;
    assert_eq!(post(&mut c, "/Ask", &ask_body("x", &files)).await.0, 429);
    assert!(!rig.drain().iter().any(|e| matches!(e, Event::Question(_))));

    // After the cooldown the person is asked again.
    sleep(Duration::from_millis(700)).await;
    assert_eq!(ask(&mut rig, &mut c, &files, true).await, 200);
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_offer_is_told_busy_while_a_question_is_open() {
    let mut rig = rig(quick()).await;
    let files = [("a.txt", false)];
    let body = ask_body("first", &files);
    let mut first = connect(rig.addr).await;
    let head = format!(
        "POST /Ask HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    first.write_all(head.as_bytes()).await.unwrap();
    first.write_all(&body).await.unwrap();
    first.flush().await.unwrap();
    let question = rig.question().await;

    let mut second = connect(rig.addr).await;
    assert_eq!(
        post(&mut second, "/Ask", &ask_body("second", &files))
            .await
            .0,
        503
    );
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut second, "/Upload", &packed).await.0, 403);
    assert!(!rig.drain().iter().any(|e| matches!(e, Event::Question(_))));

    // The first question is still the one that counts.
    question.accept();
    assert_eq!(answer(&mut first).await.unwrap().0, 200);
    // And while its upload is awaited, others are still told busy.
    let mut third = connect(rig.addr).await;
    assert_eq!(
        post(&mut third, "/Ask", &ask_body("third", &files)).await.0,
        503
    );
    assert_eq!(post_chunked(&mut first, "/Upload", &packed).await.0, 200);
    assert_eq!(rig.saved(), ["a.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn time_refuses_an_unanswered_question_and_never_accepts() {
    let mut rig = rig(Limits {
        ask_time: Duration::from_millis(400),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    let body = ask_body("x", &[("a.txt", false)]);
    let (reply, question) = tokio::join!(post(&mut c, "/Ask", &body), rig.question());
    assert_eq!(reply.0, 408);
    assert!(matches!(rig.outcome().await, Event::Withdrawn { id } if id == question.id()));

    // Saying yes after the time is up changes nothing.
    question.accept();
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_offer_whose_upload_comes_too_late_is_dropped() {
    let mut rig = rig(Limits {
        grant_time: Duration::from_millis(300),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.txt", false)], true).await, 200);
    sleep(Duration::from_millis(400)).await;
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_with_no_accepted_offer_is_refused() {
    let mut rig = rig(quick()).await;
    let mut c = connect(rig.addr).await;
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());
    assert!(rig.drain().is_empty());
    let note = rig.requests.try_recv().unwrap();
    assert_eq!((note.request, note.status), (Request::Upload, 403));
    assert!(note.address.is_loopback());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_leaves_while_asked_gets_no_permission() {
    let mut rig = rig(quick()).await;
    let files = [("a.txt", false)];
    let body = ask_body("x", &files);
    let mut c = connect(rig.addr).await;
    let head = format!(
        "POST /Ask HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    c.write_all(head.as_bytes()).await.unwrap();
    c.write_all(&body).await.unwrap();
    c.flush().await.unwrap();
    let question = rig.question().await;

    // The sender goes away: the question is taken down at once, long
    // before its time limit.
    drop(c);
    let gone = timeout(Duration::from_secs(5), rig.outcome()).await;
    assert!(
        matches!(gone, Ok(Event::Withdrawn { id }) if id == question.id()),
        "{gone:?}"
    );
    // A yes that comes after that gives nothing to whoever has the address.
    question.accept();
    let mut c = connect(rig.addr).await;
    let packed = archive(&[("./a.txt", FILE, b"x")]);
    assert_eq!(post_chunked(&mut c, "/Upload", &packed).await.0, 403);
    assert!(rig.saved().is_empty());
    // Leaving is not a refusal: the next offer is asked about.
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &files, true).await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_question_cools_the_address_down_like_a_refusal() {
    let mut rig = rig(Limits {
        ask_time: Duration::from_millis(300),
        ..quick()
    })
    .await;
    let body = ask_body("x", &[("a.txt", false)]);
    let mut c = connect(rig.addr).await;
    assert_eq!(post(&mut c, "/Ask", &body).await.0, 408);
    rig.drain();
    // Asking again at once puts nothing on the screen.
    assert_eq!(post(&mut c, "/Ask", &body).await.0, 429);
    assert!(!rig.drain().iter().any(|e| matches!(e, Event::Question(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_new_question_right_after_another() {
    let mut rig = rig(Limits {
        question_gap: Duration::from_millis(800),
        ..quick()
    })
    .await;
    let files = [("a.txt", false)];
    let body = ask_body("x", &files);
    let mut c = connect(rig.addr).await;
    // A question that ends without a refusal (it was dropped): no cooldown.
    let (reply, ()) = tokio::join!(post(&mut c, "/Ask", &body), async {
        drop(rig.question().await);
    });
    assert_eq!(reply.0, 403);
    rig.drain();
    // Still, nobody gets a new question in the moment after it.
    assert_eq!(post(&mut c, "/Ask", &body).await.0, 503);
    assert!(!rig.drain().iter().any(|e| matches!(e, Event::Question(_))));
    sleep(Duration::from_millis(900)).await;
    assert_eq!(ask(&mut rig, &mut c, &files, true).await, 200);
}

/// However many requests are made while the caller is not reading, the
/// news that files were saved is not lost.
#[tokio::test(flavor = "multi_thread")]
async fn the_outcome_of_a_transfer_is_never_dropped_for_request_notes() {
    let mut rig = rig(Limits {
        max_requests: 200,
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.txt", false)], true).await, 200);
    rig.drain();
    // Nobody reads while another connection makes 100 requests.
    let mut noisy = connect(rig.addr).await;
    for _ in 0..100 {
        assert_eq!(post(&mut noisy, "/Discover", b"").await.0, 200);
    }
    let packed = archive(&[("./a.txt", FILE, b"hello")]);
    let upload = tokio::spawn(async move { post_chunked(&mut c, "/Upload", &packed).await.0 });
    sleep(Duration::from_millis(500)).await;
    let mut seen = rig.drain();
    // The notes are the ones that give way: at most a channel's worth is kept.
    let mut notes = 0;
    while rig.requests.try_recv().is_ok() {
        notes += 1;
    }
    assert!(notes > 0 && notes < 100, "{notes} notes kept");
    assert_eq!(upload.await.unwrap(), 200);
    sleep(Duration::from_millis(200)).await;
    seen.extend(rig.drain());
    assert!(
        seen.iter().any(|e| matches!(e, Event::Saved { .. })),
        "the Saved event was lost"
    );
    assert_eq!(rig.saved(), ["a.txt"]);
}

// ── Hostile uploads, each after an accepted offer ──

#[tokio::test(flavor = "multi_thread")]
async fn hostile_uploads_are_refused_and_leave_nothing() {
    let mut rig = rig(quick()).await;
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("x").to_string_lossy().into_owned();
    let announced = [("a.txt", false), ("Trip", true)];
    let cases: Vec<(&str, u32, &[u8], UploadError)> = vec![
        // A file the offer did not announce.
        ("./b.txt", FILE, b"x", UploadError::NotAnnounced),
        // Ways out of the folder.
        ("../a.txt", FILE, b"x", UploadError::BadPath),
        ("./Trip/../../a.txt", FILE, b"x", UploadError::BadPath),
        (&target, FILE, b"x", UploadError::BadPath),
        // Links.
        (
            "./a.txt",
            SYMLINK,
            target.as_bytes(),
            UploadError::NotRegular,
        ),
        ("./Trip/l", SYMLINK, b"../..", UploadError::NotRegular),
    ];
    for (path, mode, data, want) in cases {
        // A good file first: it must not be kept either.
        let packed = archive(&[("./Trip/ok.jpg", FILE, b"ok"), (path, mode, data)]);
        let (status, event) = accepted_upload(&mut rig, &announced, &packed).await;
        assert_eq!(status, 400, "{path:?}");
        assert!(
            matches!(event, Event::Failed { error, .. } if error == want),
            "{path:?}: {event:?}"
        );
        assert!(rig.saved().is_empty(), "{path:?} left {:?}", rig.saved());
    }
    assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());

    // Not an archive at all, and an archive cut in the middle.
    for packed in [b"not gzip".to_vec(), {
        let whole = archive(&[("./a.txt", FILE, &noise(50_000))]);
        whole[..whole.len() / 2].to_vec()
    }] {
        let (status, event) = accepted_upload(&mut rig, &announced, &packed).await;
        assert_eq!(status, 400);
        assert!(
            matches!(event, Event::Failed { error, .. } if error == UploadError::BadArchive),
            "{event:?}"
        );
        assert!(rig.saved().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_over_the_size_limit_is_stopped() {
    let mut rig = rig(Limits {
        max_upload_bytes: 64 * 1024,
        ..quick()
    })
    .await;
    let announced = [("a.bin", false)];
    let packed = archive(&[("./a.bin", FILE, &noise(300_000))]);
    let (status, event) = accepted_upload(&mut rig, &announced, &packed).await;
    assert_eq!(status, 413);
    assert!(
        matches!(event, Event::Failed { error, .. } if error == UploadError::TooBig),
        "{event:?}"
    );
    assert!(rig.saved().is_empty());

    // A length over the limit is refused from the head alone.
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &announced, true).await, 200);
    c.write_all(b"POST /Upload HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(answer(&mut c).await.unwrap().0, 413);
    assert!(rig.saved().is_empty());

    // Under the limit it goes through.
    let small = noise(30_000);
    let packed = archive(&[("./a.bin", FILE, &small)]);
    let (status, _) = accepted_upload(&mut rig, &announced, &packed).await;
    assert_eq!(status, 200);
    assert_eq!(read(rig.dir.path(), "a.bin"), small);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_compression_bomb_is_stopped() {
    let mut rig = rig(quick()).await;
    // 64 MiB of zeros in about 64 KiB: far under the size limit, far over
    // what a real file expands to.
    let zeros = vec![0u8; 64 * 1024 * 1024];
    let packed = archive(&[("./a.bin", FILE, &zeros)]);
    assert!(packed.len() < 200_000);
    let (status, event) = accepted_upload(&mut rig, &[("a.bin", false)], &packed).await;
    assert_eq!(status, 400);
    assert!(
        matches!(event, Event::Failed { error, .. } if error == UploadError::Bomb),
        "{event:?}"
    );
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_stops_sending_is_cut_off() {
    let mut rig = rig(Limits {
        stall_time: Duration::from_millis(400),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.bin", false)], true).await, 200);
    let packed = archive(&[("./a.bin", FILE, &noise(100_000))]);
    // The head and half of the body, then silence.
    let mut out = b"POST /Upload HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let half = &packed[..packed.len() / 2];
    out.extend_from_slice(format!("{:x}\r\n", half.len()).as_bytes());
    out.extend_from_slice(half);
    out.extend_from_slice(b"\r\n");
    c.write_all(&out).await.unwrap();
    c.flush().await.unwrap();

    let reply = timeout(Duration::from_secs(5), answer(&mut c)).await;
    assert_eq!(reply.expect("cut off in time").unwrap().0, 408);
    assert!(matches!(
        rig.outcome().await,
        Event::Failed {
            error: UploadError::Stalled,
            ..
        }
    ));
    assert!(rig.saved().is_empty());
    // The gate is free again for the next offer.
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.bin", false)], false).await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_takes_too_long_in_all_is_cut_off() {
    let mut rig = rig(Limits {
        upload_time: Duration::from_millis(500),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.bin", false)], true).await, 200);
    c.write_all(b"POST /Upload HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
        .await
        .unwrap();
    // A byte now and then: never silent for long, never done.
    let packed = archive(&[("./a.bin", FILE, &noise(1000))]);
    let trickle = async {
        for byte in &packed[..20] {
            if c.write_all(&[b'1', b'\r', b'\n', *byte, b'\r', b'\n'])
                .await
                .is_err()
            {
                break;
            }
            let _ = c.flush().await;
            sleep(Duration::from_millis(100)).await;
        }
    };
    let (_, event) = tokio::join!(trickle, rig.outcome());
    assert!(
        matches!(event, Event::Failed { error, .. } if error == UploadError::TooLong),
        "{event:?}"
    );
    assert!(rig.saved().is_empty());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn starting_clears_old_half_files_of_earlier_runs() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let make = |name: &str| {
        let path = dir.path().join(name);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        path
    };
    let stale = make(".openplay-airdrop-0badf00d-1-0.part");
    let quick_sends = make(".openplay-0badf00d-1-0.part");
    let users = make("notes.txt");

    let loopback = if_addrs::get_if_addrs()
        .unwrap()
        .into_iter()
        .find(|i| i.is_loopback() && i.ip().is_ipv4())
        .unwrap()
        .name;
    let mut config = Config::new(loopback, dir.path());
    config.port = 0;
    config.advertise = false;
    let tls = || {
        CertificateManager::generate()
            .unwrap()
            .server_config()
            .unwrap()
    };
    // With the shipped limits a file made a moment ago is far too young.
    let started = Receiver::start(config.clone(), tls()).await.unwrap();
    sleep(Duration::from_millis(300)).await;
    assert!(stale.exists());
    drop(started);
    // The age is the longest upload plus a margin; a test cannot wait that
    // long, so the files are made old instead.
    let old = std::time::SystemTime::now() - Duration::from_secs(3 * 60 * 60);
    for path in [&stale, &quick_sends, &users] {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let _started = Receiver::start(config, tls()).await.unwrap();
    for _ in 0..50 {
        if !stale.exists() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(!stale.exists(), "the old half file is still there");
    assert!(quick_sends.exists() && users.exists());
}

// ── Malformed requests ──

#[tokio::test(flavor = "multi_thread")]
async fn malformed_property_lists_raise_no_question() {
    let mut rig = rig(Limits {
        max_ask_bytes: 10_000,
        max_files: 3,
        ..quick()
    })
    .await;
    let good = ask_body("x", &[("a.txt", false)]);
    let mut no_files = Dictionary::new();
    no_files.insert("SenderComputerName".into(), Value::String("x".into()));
    for (path, body, want) in [
        ("/Ask", b"".to_vec(), 400),
        ("/Ask", b"hello".to_vec(), 400),
        ("/Ask", b"bplist00".to_vec(), 400),
        ("/Ask", good[..good.len() - 7].to_vec(), 400),
        ("/Ask", b"<plist><dict/></plist>".to_vec(), 400),
        ("/Ask", bplist(no_files), 400),
        ("/Ask", ask_body("x", &[("../a.txt", false)]), 400),
        ("/Ask", ask_body("x", &[(".bashrc", false)]), 400),
        ("/Ask", ask_body("x", &[("a", false), ("a", false)]), 400),
        ("/Ask", ask_body("bad\u{202e}name", &[("a", false)]), 400),
        (
            "/Ask",
            ask_body(
                "x",
                &[("a", false), ("b", false), ("c", false), ("d", false)],
            ),
            400,
        ),
        ("/Ask", vec![0u8; 10_001], 413),
        // The body of /Discover is never parsed, whatever it is.
        ("/Discover", b"hello".to_vec(), 200),
        ("/Discover", bomb(3, 400), 200),
        ("/Ask", bomb(3, 400), 400),
        ("/Discover", vec![0u8; 70_000], 413),
        ("/Discover", b"".to_vec(), 200),
    ] {
        let mut c = connect(rig.addr).await;
        let (status, _) = post(&mut c, path, &body).await;
        assert_eq!(status, want, "{path} with {} bytes", body.len());
    }
    assert!(!rig.drain().iter().any(|e| matches!(e, Event::Question(_))));
    assert!(rig.saved().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn other_requests_and_oversized_heads_are_turned_away() {
    let rig = rig(quick()).await;
    for (request, want) in [
        (&b"GET /Ask HTTP/1.1\r\n\r\n"[..], 404),
        (b"POST /Exchange HTTP/1.1\r\nContent-Length: 0\r\n\r\n", 404),
        (b"POST /ask HTTP/1.1\r\nContent-Length: 0\r\n\r\n", 404),
        (
            b"POST /Ask HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx",
            400,
        ),
        (
            b"POST /Ask HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            400,
        ),
        (b"this is not http\r\n\r\n", 400),
    ] {
        let mut c = connect(rig.addr).await;
        c.write_all(request).await.unwrap();
        assert_eq!(answer(&mut c).await.unwrap().0, want);
    }
    let mut c = connect(rig.addr).await;
    let mut long = b"POST /Ask HTTP/1.1\r\nX-Pad: ".to_vec();
    long.extend(std::iter::repeat_n(b'a', 9000));
    let _ = c.write_all(&long).await;
    assert_eq!(answer(&mut c).await.unwrap().0, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_sends_no_request_is_closed() {
    let rig = rig(Limits {
        idle_time: Duration::from_millis(300),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    c.write_all(b"POST /Ask HTTP/1.1\r\nContent-Le")
        .await
        .unwrap();
    let mut rest = Vec::new();
    let closed = timeout(Duration::from_secs(5), c.read_to_end(&mut rest)).await;
    assert!(closed.is_ok(), "the connection was left open");
    assert!(rest.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn connections_over_the_limit_are_dropped() {
    let rig = rig(Limits {
        max_connections: 2,
        ..quick()
    })
    .await;
    let mut a = connect(rig.addr).await;
    let b = connect(rig.addr).await;
    assert_eq!(post(&mut a, "/Discover", b"").await.0, 200);

    // A third gets no TLS handshake.
    let third = timeout(Duration::from_secs(5), try_connect(rig.addr)).await;
    assert!(third.expect("dropped at once").is_err());
    // The two that are in still work.
    assert_eq!(post(&mut a, "/Discover", b"").await.0, 200);

    // When one leaves, there is room again.
    drop(b);
    let mut again = None;
    for _ in 0..50 {
        if let Ok(c) = try_connect(rig.addr).await {
            again = Some(c);
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let mut again = again.expect("room after one left");
    assert_eq!(post(&mut again, "/Discover", b"").await.0, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_address_gets_two_connections_and_no_more() {
    // The shipped limits: 16 connections in all, 2 from one address.
    let rig = rig(Limits::default()).await;
    let mut a = connect(rig.addr).await;
    let b = connect(rig.addr).await;
    assert_eq!(post(&mut a, "/Discover", b"").await.0, 200);
    let third = timeout(Duration::from_secs(5), try_connect(rig.addr)).await;
    assert!(third.expect("dropped at once").is_err());
    assert_eq!(post(&mut a, "/Discover", b"").await.0, 200);
    drop(b);
    let mut again = None;
    for _ in 0..50 {
        if let Ok(c) = try_connect(rig.addr).await {
            again = Some(c);
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        post(&mut again.expect("room"), "/Discover", b"").await.0,
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_ends_after_its_share_of_requests_or_of_time() {
    let rig = rig(Limits {
        max_requests: 3,
        connection_time: Duration::from_millis(600),
        ..quick()
    })
    .await;
    let mut c = connect(rig.addr).await;
    for _ in 0..3 {
        assert_eq!(post(&mut c, "/Discover", b"").await.0, 200);
    }
    let _ = c
        .write_all(b"POST /Discover HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
        .await;
    assert!(answer(&mut c).await.is_err(), "a fourth request was served");

    let mut c = connect(rig.addr).await;
    assert_eq!(post(&mut c, "/Discover", b"").await.0, 200);
    sleep(Duration::from_millis(800)).await;
    let _ = c
        .write_all(b"POST /Discover HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
        .await;
    assert!(answer(&mut c).await.is_err(), "served past its time");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_that_waits_for_a_go_ahead_gets_one() {
    let mut rig = rig(quick()).await;
    let mut c = connect(rig.addr).await;
    assert_eq!(ask(&mut rig, &mut c, &[("a.txt", false)], true).await, 200);
    let packed = archive(&[("./a.txt", FILE, b"hello")]);
    let head = format!(
        "POST /Upload HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
        packed.len()
    );
    c.write_all(head.as_bytes()).await.unwrap();
    let mut go = [0u8; 25];
    c.read_exact(&mut go).await.unwrap();
    assert_eq!(&go, b"HTTP/1.1 100 Continue\r\n\r\n");
    c.write_all(&packed).await.unwrap();
    assert_eq!(answer(&mut c).await.unwrap().0, 200);
    assert_eq!(read(rig.dir.path(), "a.txt"), b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn start_refuses_a_missing_interface_folder_or_name() {
    let tls = || {
        CertificateManager::generate()
            .unwrap()
            .server_config()
            .unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::new("no-such-interface-0", dir.path());
    config.advertise = false;
    assert!(matches!(
        Receiver::start(config.clone(), tls()).await,
        Err(openplay_airdrop::StartError::NoInterface)
    ));
    config.dest = dir.path().join("missing");
    assert!(matches!(
        Receiver::start(config.clone(), tls()).await,
        Err(openplay_airdrop::StartError::BadDest)
    ));
    config.dest = dir.path().to_path_buf();
    config.computer_name = "bad\nname".into();
    assert!(matches!(
        Receiver::start(config, tls()).await,
        Err(openplay_airdrop::StartError::BadName)
    ));
}
