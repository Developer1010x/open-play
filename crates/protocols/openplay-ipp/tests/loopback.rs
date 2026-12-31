//! The Print Inbox against a small IPP client of this file's own, over TCP on
//! the loopback address, in one process. No Apple device is involved.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

use openplay_ipp::attr::{op, status, tag, Attr, Message, Value};
use openplay_ipp::server::MAX_CONNECTIONS_PER_ADDRESS;
use openplay_ipp::{
    AnswerError, Config, Format, JobId, PrintInbox, State, MIN_QUESTION_GAP, NAME_LABEL,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

struct Fixture {
    inbox: PrintInbox,
    state: watch::Receiver<State>,
    dirs: TempDir,
}

impl Fixture {
    async fn start() -> Self {
        let dirs = tempfile::tempdir().unwrap();
        fs::create_dir(dirs.path().join("Downloads")).unwrap();
        Self::start_in(dirs, Duration::ZERO).await
    }

    /// With the real gap between two questions; the other tests have none,
    /// to print one job after another.
    async fn start_with_gap() -> Self {
        let dirs = tempfile::tempdir().unwrap();
        fs::create_dir(dirs.path().join("Downloads")).unwrap();
        Self::start_in(dirs, MIN_QUESTION_GAP).await
    }

    async fn start_in(dirs: TempDir, question_gap: Duration) -> Self {
        let config = Config {
            name: "OpenPlay on Test".into(),
            uuid: [7; 16],
            bind: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            spool_dir: dirs.path().join("spool"),
            save_dir: dirs.path().join("Downloads"),
            // No mDNS in a test: nothing is announced on the real network.
            advertise: false,
            question_gap,
        };
        let (inbox, state) = PrintInbox::start(config).await.unwrap();
        assert!(!inbox.is_advertised());
        Self { inbox, state, dirs }
    }

    fn port(&self) -> u16 {
        self.inbox.local_addr().port()
    }

    fn saved(&self) -> Vec<String> {
        names(&self.dirs.path().join("Downloads"))
    }

    fn spooled(&self) -> Vec<String> {
        names(&self.dirs.path().join("spool"))
    }

    /// The job a person is asked about now.
    fn asked(&self) -> Option<JobId> {
        match &*self.state.borrow() {
            State::Asked(question) => Some(question.id),
            _ => None,
        }
    }

    /// Nothing is asked now, and `raised` questions were raised in all.
    fn no_question(&self, raised: u64) {
        assert_eq!(self.asked(), None);
        assert_eq!(self.inbox.questions_asked(), raised);
    }

    async fn question(&mut self) -> openplay_ipp::Question {
        let state = self.state.wait_for(|s| matches!(s, State::Asked(_))).await;
        match &*state.unwrap() {
            State::Asked(question) => question.clone(),
            _ => unreachable!(),
        }
    }

    /// Sends one IPP request with a document and returns the IPP response.
    async fn send(&self, request: &Message, document: &[u8]) -> Message {
        let mut body = request.encode();
        body.extend_from_slice(document);
        let (http, ipp) = exchange(self.port(), &framed(self.port(), &body, &[])).await;
        assert_eq!(http, 200);
        ipp.expect("an IPP response")
    }

    async fn job_state(&self, id: i32) -> Option<i32> {
        let mut request = ipp(op::GET_JOB_ATTRIBUTES);
        request.push(Attr::new("job-id", Value::integer(id)));
        let response = self.send(&request, b"").await;
        response.get(tag::JOB, "job-state")?.values[0].as_i32()
    }
}

/// The file name in a question, which the crate gives out only with its label.
fn name(question: &openplay_ipp::Question) -> String {
    let line = question.name_line();
    line.strip_prefix(NAME_LABEL).unwrap().to_string()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn ipp(operation: u16) -> Message {
    let mut request = Message::new([2, 0], operation, 1);
    request.push(Attr::new(
        "printer-uri",
        Value::uri("ipp://127.0.0.1/ipp/print"),
    ));
    request
}

fn print_job(name: &str) -> Message {
    let mut request = ipp(op::PRINT_JOB);
    request.push(Attr::new("job-name", Value::name(name)));
    request
}

/// A document of `len` bytes that starts like a PDF and then never repeats.
fn pdf(len: usize) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut x: u32 = 0x1234_5678;
    while bytes.len() < len {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        bytes.push((x >> 24) as u8);
    }
    bytes
}

fn jpeg(len: usize) -> Vec<u8> {
    let mut bytes = pdf(len);
    bytes[..4].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe0]);
    bytes
}

/// A whole HTTP request as a print client sends it, plus `extra` header lines.
fn framed(port: u16, body: &[u8], extra: &[&str]) -> Vec<u8> {
    let mut head = format!(
        "POST /ipp/print HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/ipp\r\n\
         Content-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for line in extra {
        head.push_str(line);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let mut request = head.into_bytes();
    request.extend_from_slice(body);
    request
}

/// Sends bytes on a new connection and reads until the server closes it.
/// Returns the HTTP status (0 if the connection was closed with no answer)
/// and the IPP message of the body, if there is one.
async fn exchange(port: u16, request: &[u8]) -> (u16, Option<Message>) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    // The server may answer and close before it has read everything.
    let _ = stream.write_all(request).await;
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response).await;
    parse_response(&response)
}

fn parse_response(response: &[u8]) -> (u16, Option<Message>) {
    let Some(head_end) = response.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (0, None);
    };
    let head = std::str::from_utf8(&response[..head_end]).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let body = &response[head_end + 4..];
    if body.is_empty() {
        return (status, None);
    }
    assert!(head.contains("Content-Type: application/ipp"));
    assert!(head.contains(&format!("Content-Length: {}", body.len())));
    (status, Some(Message::decode(body).unwrap()))
}

fn job_id(response: &Message) -> i32 {
    response.get(tag::JOB, "job-id").unwrap().values[0]
        .as_i32()
        .unwrap()
}

#[tokio::test]
async fn an_accepted_job_is_saved_with_its_exact_bytes() {
    let mut fx = Fixture::start().await;
    let document = pdf(300_000);

    let response = fx.send(&print_job("Holiday"), &document).await;
    assert_eq!(response.code, status::OK);
    let id = job_id(&response);
    // 4: pending-held. The sender is told the job waits.
    assert_eq!(
        response.get(tag::JOB, "job-state").unwrap().values[0].as_i32(),
        Some(4)
    );

    let question = fx.question().await;
    assert_eq!(question.id, JobId(id));
    assert_eq!(question.address, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(question.format, Format::Pdf);
    assert_eq!(question.size, document.len() as u64);
    assert_eq!(
        question.name_line(),
        "Name chosen by the sender: Holiday.pdf"
    );

    // Asked, not saved: the job lies in the private spool only.
    assert!(fx.saved().is_empty());
    assert_eq!(fx.spooled(), [format!("job-{id}.spool")]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let spool = fx.dirs.path().join("spool");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&spool), 0o700);
        assert_eq!(mode(&spool.join(format!("job-{id}.spool"))), 0o600);
    }
    assert_eq!(fx.job_state(id).await, Some(4));

    let path = fx.inbox.accept(JobId(id)).unwrap();
    assert_eq!(path.file_name().unwrap(), "Holiday.pdf");
    assert_eq!(
        path.parent().unwrap(),
        fx.dirs.path().join("Downloads").canonicalize().unwrap()
    );
    assert_eq!(fs::read(&path).unwrap(), document);
    assert_eq!(fx.saved(), ["Holiday.pdf"]);
    assert!(fx.spooled().is_empty());
    // 9: completed.
    assert_eq!(fx.job_state(id).await, Some(9));
    assert!(matches!(
        fx.inbox.accept(JobId(id)),
        Err(AnswerError::NoSuchQuestion)
    ));
    fx.no_question(1);
}

#[tokio::test]
async fn a_second_job_with_the_same_name_never_replaces_the_first() {
    let mut fx = Fixture::start().await;
    let (first, second) = (pdf(5_000), jpeg(6_000));

    fx.send(&print_job("Scan.pdf"), &first).await;
    let id = fx.question().await.id;
    fx.inbox.accept(id).unwrap();

    fx.send(&print_job("Scan.pdf"), &pdf(7_000)).await;
    let id = fx.question().await.id;
    let path = fx.inbox.accept(id).unwrap();
    assert_eq!(path.file_name().unwrap(), "Scan (1).pdf");

    // A JPEG that calls itself a PDF is saved as what it is.
    fx.send(&print_job("Scan.pdf"), &second).await;
    let question = fx.question().await;
    assert_eq!(
        (question.format, name(&question).as_str()),
        (Format::Jpeg, "Scan.pdf.jpg")
    );
    fx.inbox.accept(question.id).unwrap();

    assert_eq!(fx.saved(), ["Scan (1).pdf", "Scan.pdf", "Scan.pdf.jpg"]);
    let downloads = fx.dirs.path().join("Downloads");
    assert_eq!(fs::read(downloads.join("Scan.pdf")).unwrap(), first);
    assert_eq!(fs::read(downloads.join("Scan.pdf.jpg")).unwrap(), second);
}

#[tokio::test]
async fn a_job_name_that_is_not_a_safe_file_name_becomes_printed_and_the_date() {
    let mut fx = Fixture::start().await;
    for hostile in [
        "../../.ssh/authorized_keys",
        "C:\\Windows\\x.pdf",
        "a\u{202e}fdp.exe",
        "",
    ] {
        fx.send(&print_job(hostile), &pdf(100)).await;
        let question = fx.question().await;
        assert!(
            name(&question).starts_with("Printed 2"),
            "{hostile:?} gave {:?}",
            name(&question)
        );
        assert!(name(&question).ends_with(".pdf"));
        let path = fx.inbox.accept(question.id).unwrap();
        assert_eq!(
            path.parent().unwrap(),
            fx.dirs.path().join("Downloads").canonicalize().unwrap()
        );
    }
    // All four inside Downloads, none over another, nothing anywhere else.
    assert_eq!(fx.saved().len(), 4);
    assert_eq!(names(fx.dirs.path()), ["Downloads", "spool"]);
}

#[tokio::test]
async fn create_job_then_a_chunked_document_after_100_continue() {
    let mut fx = Fixture::start().await;
    let document = jpeg(70_000);

    let created = fx.send(&ipp(op::CREATE_JOB), b"").await;
    assert_eq!(created.code, status::OK);
    let id = job_id(&created);
    // 3: pending. Nothing is asked for a job with no document.
    assert_eq!(fx.job_state(id).await, Some(3));
    fx.no_question(0);

    let mut request = ipp(op::SEND_DOCUMENT);
    request.push(Attr::new("job-id", Value::integer(id)));
    request.push(Attr::new("document-format", Value::mime("image/jpeg")));
    request.push(Attr::new("last-document", Value::boolean(true)));

    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, fx.port()))
        .await
        .unwrap();
    let head = format!(
        "POST /ipp/print HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/ipp\r\n\
         Transfer-Encoding: chunked\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        fx.port()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut go_on = [0u8; 25];
    stream.read_exact(&mut go_on).await.unwrap();
    assert_eq!(&go_on, b"HTTP/1.1 100 Continue\r\n\r\n");
    let mut body = request.encode();
    body.extend_from_slice(&document);
    for chunk in body.chunks(4_096) {
        stream
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .await
            .unwrap();
        stream.write_all(chunk).await.unwrap();
        stream.write_all(b"\r\n").await.unwrap();
    }
    stream.write_all(b"0\r\n\r\n").await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let (http, response) = parse_response(&response);
    assert_eq!(http, 200);
    assert_eq!(response.unwrap().code, status::OK);

    let question = fx.question().await;
    assert_eq!((question.id, question.format), (JobId(id), Format::Jpeg));
    assert!(name(&question).starts_with("Printed 2") && name(&question).ends_with(".jpg"));
    let path = fx.inbox.accept(question.id).unwrap();
    assert_eq!(fs::read(path).unwrap(), document);

    // The job has its document: a second one is not possible.
    let again = fx.send(&request, &document).await;
    assert_eq!(again.code, status::NOT_POSSIBLE);
    fx.no_question(1);
}

#[tokio::test]
async fn a_refused_job_leaves_nothing_and_starts_a_cooldown() {
    let mut fx = Fixture::start().await;
    let response = fx.send(&print_job("Holiday"), &pdf(50_000)).await;
    let id = job_id(&response);
    assert_eq!(fx.question().await.id, JobId(id));

    fx.inbox.refuse(JobId(id)).unwrap();
    assert!(fx.saved().is_empty());
    assert!(fx.spooled().is_empty());
    // 7: canceled.
    assert_eq!(fx.job_state(id).await, Some(7));
    assert!(matches!(
        fx.inbox.accept(JobId(id)),
        Err(AnswerError::NoSuchQuestion)
    ));
    assert!(matches!(
        fx.inbox.refuse(JobId(id)),
        Err(AnswerError::NoSuchQuestion)
    ));

    // The same address is turned away for a while, whatever it tries.
    for request in [
        print_job("Again"),
        ipp(op::CREATE_JOB),
        ipp(op::VALIDATE_JOB),
    ] {
        let response = fx.send(&request, &pdf(50_000)).await;
        assert_eq!(
            response.code,
            status::NOT_ACCEPTING_JOBS,
            "0x{:04x}",
            request.code
        );
    }
    fx.no_question(1);
    assert!(fx.saved().is_empty());
    assert!(fx.spooled().is_empty());
    // It can still ask what the printer is.
    let response = fx.send(&ipp(op::GET_PRINTER_ATTRIBUTES), b"").await;
    assert_eq!(response.code, status::OK);
}

#[tokio::test]
async fn while_one_job_waits_every_other_is_told_busy() {
    let mut fx = Fixture::start().await;
    let first = pdf(20_000);
    let id = job_id(&fx.send(&print_job("First"), &first).await);
    assert_eq!(fx.question().await.id, JobId(id));

    for request in [
        print_job("Second"),
        ipp(op::CREATE_JOB),
        ipp(op::VALIDATE_JOB),
    ] {
        let response = fx.send(&request, &pdf(30_000)).await;
        assert_eq!(response.code, status::BUSY, "0x{:04x}", request.code);
        assert!(response.get(tag::JOB, "job-id").is_none());
    }
    assert_eq!(fx.asked(), Some(JobId(id)));
    assert_eq!(fx.inbox.questions_asked(), 1);
    assert_eq!(fx.spooled(), [format!("job-{id}.spool")]);

    // The printer says so itself.
    let attributes = fx.send(&ipp(op::GET_PRINTER_ATTRIBUTES), b"").await;
    let accepting = &attributes
        .get(tag::PRINTER, "printer-is-accepting-jobs")
        .unwrap()
        .values[0];
    assert_eq!(accepting.data, [0]);

    // An answer for a job that does not wait does nothing to the one that does.
    assert!(matches!(
        fx.inbox.accept(JobId(id + 1)),
        Err(AnswerError::NoSuchQuestion)
    ));
    assert!(matches!(
        fx.inbox.refuse(JobId(id + 1)),
        Err(AnswerError::NoSuchQuestion)
    ));
    let path = fx.inbox.accept(JobId(id)).unwrap();
    assert_eq!(fs::read(path).unwrap(), first);

    // The place is free again.
    assert_eq!(
        fx.send(&print_job("Third"), &pdf(10)).await.code,
        status::OK
    );
}

#[tokio::test]
async fn a_job_cancelled_by_its_sender_is_deleted_and_cannot_be_accepted() {
    let mut fx = Fixture::start().await;
    let id = job_id(&fx.send(&print_job("Oops"), &pdf(20_000)).await);
    assert_eq!(fx.question().await.id, JobId(id));

    let mut cancel = ipp(op::CANCEL_JOB);
    cancel.push(Attr::new("job-id", Value::integer(id)));
    assert_eq!(fx.send(&cancel, b"").await.code, status::OK);

    // The question is taken away.
    fx.state.wait_for(|s| *s == State::Free).await.unwrap();
    assert!(fx.spooled().is_empty());
    assert!(matches!(
        fx.inbox.accept(JobId(id)),
        Err(AnswerError::NoSuchQuestion)
    ));
    assert!(fx.saved().is_empty());
    assert_eq!(fx.job_state(id).await, Some(7));
    assert_eq!(fx.send(&cancel, b"").await.code, status::NOT_POSSIBLE);

    let mut by_uri = ipp(op::CANCEL_JOB);
    by_uri.push(Attr::new(
        "job-uri",
        Value::uri("ipp://127.0.0.1/ipp/print/999"),
    ));
    assert_eq!(fx.send(&by_uri, b"").await.code, status::NOT_FOUND);
    // Taking a question back slows the sender down like a refusal.
    let again = fx.send(&print_job("Again"), &pdf(10)).await;
    assert_eq!(again.code, status::NOT_ACCEPTING_JOBS);
    fx.no_question(1);
}

#[tokio::test]
async fn asking_and_cancelling_over_and_over_raises_one_question() {
    let fx = Fixture::start().await;
    let mut taken = 0;
    for _ in 0..20 {
        let response = fx.send(&print_job("Flood"), &pdf(100)).await;
        if response.code != status::OK {
            assert_eq!(response.code, status::NOT_ACCEPTING_JOBS);
            continue;
        }
        taken += 1;
        let mut cancel = ipp(op::CANCEL_JOB);
        cancel.push(Attr::new("job-id", Value::integer(job_id(&response))));
        assert_eq!(fx.send(&cancel, b"").await.code, status::OK);
    }
    assert_eq!(taken, 1);
    fx.no_question(1);
    assert!(fx.spooled().is_empty());
}

#[tokio::test]
async fn a_second_question_does_not_follow_the_first_at_once() {
    let mut fx = Fixture::start_with_gap().await;
    fx.send(&print_job("First"), &pdf(100)).await;
    let first = fx.question().await;
    fx.inbox.accept(first.id).unwrap();
    // Accepted, so no cooldown: it is the gap between questions that holds.
    for request in [
        print_job("Second"),
        ipp(op::CREATE_JOB),
        ipp(op::VALIDATE_JOB),
    ] {
        let response = fx.send(&request, &pdf(100)).await;
        assert_eq!(response.code, status::BUSY, "0x{:04x}", request.code);
    }
    fx.no_question(1);
    assert!(fx.spooled().is_empty());
    assert_eq!(fx.saved(), ["First.pdf"]);
}

#[tokio::test]
async fn hostile_http_requests_get_no_answer_from_the_printer_and_raise_no_question() {
    let mut fx = Fixture::start().await;
    let port = fx.port();
    let mut body = print_job("x").encode();
    body.extend_from_slice(&pdf(2_000));
    let good = String::from_utf8(framed(port, b"", &[])).unwrap();
    let good = good.replace(
        "Content-Length: 0",
        &format!("Content-Length: {}", body.len()),
    );
    // Each is the good request with one thing changed.
    let swap = |from: &str, to: &str| {
        assert!(good.contains(from), "{from}");
        good.replace(from, to)
    };
    let add = |line: &str| {
        swap(
            "Connection: close\r\n",
            &format!("Connection: close\r\n{line}\r\n"),
        )
    };
    let length = format!("Content-Length: {}\r\n", body.len());
    let cases = [
        (403, add("Origin: http://evil.example")),
        (403, add("Referer: http://evil.example/page.html")),
        (403, add("Cookie: session=1")),
        (403, add("Sec-Fetch-Site: cross-site")),
        (
            400,
            swap(&format!("Host: 127.0.0.1:{port}"), "Host: evil.example"),
        ),
        (
            400,
            swap(
                &format!("Host: 127.0.0.1:{port}"),
                "Host: openplay-print-000000000000.local",
            ),
        ),
        (400, swap(&format!("Host: 127.0.0.1:{port}\r\n"), "")),
        (405, swap("POST ", "GET ")),
        (405, swap("POST ", "PUT ")),
        (405, swap("POST ", "OPTIONS ")),
        (404, swap("/ipp/print ", "/ ")),
        (505, swap("HTTP/1.1", "HTTP/1.0")),
        (415, swap("application/ipp", "text/plain")),
        (
            415,
            swap("application/ipp", "application/x-www-form-urlencoded"),
        ),
        (
            415,
            swap("application/ipp", "multipart/form-data; boundary=x"),
        ),
        (415, swap("Content-Type: application/ipp\r\n", "")),
        (400, add("Transfer-Encoding: chunked")),
        (400, add(length.trim_end())),
        (501, swap(&length, "Transfer-Encoding: gzip\r\n")),
        (501, swap(&length, "Transfer-Encoding: gzip, chunked\r\n")),
        (411, swap(&length, "")),
        (413, swap(&length, "Content-Length: 67108865\r\n")),
        (400, swap(&length, "Content-Length: -1\r\n")),
        (400, add("X-Folded: a\r\n b")),
        (400, swap("application/ipp\r\n", "application/ipp\n")),
        (417, add("Expect: 200-ok")),
        (431, add(&format!("X-Pad: {}", "a".repeat(9_000)))),
        (400, "\r\n\r\n".to_string()),
        (
            400,
            "\x16\x03\x01\x02\x00\x01\x00\x01\x7c\x03\x03\r\n\r\n".to_string(),
        ),
    ];
    for (expected, head) in cases {
        let mut request = head.clone().into_bytes();
        request.extend_from_slice(&body);
        let (http, ipp) = exchange(port, &request).await;
        assert_eq!(http, expected, "{head:?}");
        assert!(ipp.is_none(), "{head:?}");
    }
    // Our own name is taken, so the cases above failed for their own reason.
    let host = format!("Host: {}:{port}", fx.inbox.printer().host());
    let ours = swap(&format!("Host: 127.0.0.1:{port}"), &host);
    let mut request = ours.into_bytes();
    request.extend_from_slice(&body);
    assert_eq!(exchange(port, &request).await.0, 200);
    let question = fx.question().await;
    fx.inbox.accept(question.id).unwrap();

    fx.no_question(1);
    assert_eq!(fx.saved(), ["x.pdf"]);
    assert!(fx.spooled().is_empty());
}

#[tokio::test]
async fn hostile_ipp_requests_raise_no_question() {
    let fx = Fixture::start().await;
    let port = fx.port();
    let with_format = |format: &str| {
        let mut request = print_job("x");
        request.push(Attr::new("document-format", Value::mime(format)));
        request
    };
    let mut compressed = print_job("x");
    compressed.push(Attr::new("compression", Value::keyword("gzip")));
    let mut old = print_job("x");
    old.version = [9, 9];
    let html = b"<html><script>alert(1)</script></html>".to_vec();
    let cases: Vec<(u16, Message, Vec<u8>)> = vec![
        (status::FORMAT_NOT_SUPPORTED, print_job("x"), html.clone()),
        (
            status::FORMAT_NOT_SUPPORTED,
            with_format("application/pdf"),
            html,
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            print_job("x"),
            b"MZ\x90\x00 a program".to_vec(),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            print_job("x"),
            b"#!/bin/sh\nrm -rf ~\n".to_vec(),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            print_job("x"),
            b"%PDF".to_vec(),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            with_format("application/pdf"),
            jpeg(500),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            with_format("image/jpeg"),
            pdf(500),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            with_format("image/urf"),
            pdf(500),
        ),
        (
            status::FORMAT_NOT_SUPPORTED,
            with_format("application/postscript"),
            pdf(500),
        ),
        (status::COMPRESSION_NOT_SUPPORTED, compressed, pdf(500)),
        (status::BAD_REQUEST, print_job("x"), Vec::new()),
        (status::VERSION_NOT_SUPPORTED, old, pdf(500)),
        // Print-URI, Send-URI, Pause-Printer, a CUPS operation: none is offered.
        (status::OPERATION_NOT_SUPPORTED, ipp(0x0003), pdf(500)),
        (status::OPERATION_NOT_SUPPORTED, ipp(0x0007), pdf(500)),
        (status::OPERATION_NOT_SUPPORTED, ipp(0x0010), pdf(500)),
        (status::OPERATION_NOT_SUPPORTED, ipp(0x4002), pdf(500)),
        (status::BAD_REQUEST, ipp(op::SEND_DOCUMENT), pdf(500)),
        (
            status::NOT_FOUND,
            {
                let mut request = ipp(op::SEND_DOCUMENT);
                request.push(Attr::new("job-id", Value::integer(41)));
                request
            },
            pdf(500),
        ),
    ];
    for (expected, request, document) in cases {
        // Each on a printer of its own: a job that took the place and was
        // given up slows its sender down, which would hide the next case.
        let fx = Fixture::start().await;
        let response = fx.send(&request, &document).await;
        assert_eq!(
            response.code,
            expected,
            "0x{:04x} {:?}",
            request.code,
            &document[..document.len().min(8)]
        );
        assert!(response.get(tag::JOB, "job-id").is_none());
        fx.no_question(0);
        assert!(fx.saved().is_empty());
        assert!(fx.spooled().is_empty());
    }
    // Not IPP at all, under the right Content-Type.
    for garbage in [
        &b"name=value&other=1"[..],
        &[0x02, 0x00, 0x00, 0x02, 0, 0, 0, 1, 0x7f, 0, 0, 0, 0],
        b"",
    ] {
        let (http, ipp) = exchange(port, &framed(port, garbage, &[])).await;
        assert!(ipp.is_none());
        assert_eq!(http, 400);
    }
    // Attributes with no end within the limit.
    let mut endless = vec![2, 0, 0, 2, 0, 0, 0, 1, tag::OPERATION];
    for _ in 0..200 {
        endless.extend_from_slice(&[tag::TEXT, 0, 1, b'a', 0x03, 0xe8]);
        endless.extend_from_slice(&[b'x'; 1000]);
    }
    assert_eq!(exchange(port, &framed(port, &endless, &[])).await.0, 400);

    fx.no_question(0);
    assert!(fx.saved().is_empty());
    assert!(fx.spooled().is_empty());
    // What was not even a job took no place and started no cooldown.
    assert_eq!(fx.send(&print_job("fine"), &pdf(10)).await.code, status::OK);
}

#[tokio::test]
async fn a_document_cut_off_on_the_way_is_deleted_and_never_asked() {
    let fx = Fixture::start().await;
    let mut body = print_job("cut").encode();
    body.extend_from_slice(&pdf(40_000));
    let request = framed(fx.port(), &body, &[]);
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, fx.port()))
        .await
        .unwrap();
    // All but the last 10 000 bytes, then the connection goes away.
    stream
        .write_all(&request[..request.len() - 10_000])
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response).await;
    drop(stream);

    // The place is free once the server has seen the end, and the sender
    // that held it for nothing is slowed down.
    let mut code = status::BUSY;
    for _ in 0..200 {
        code = fx.send(&print_job("next"), &pdf(10)).await.code;
        if code != status::BUSY {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(code, status::NOT_ACCEPTING_JOBS);
    fx.no_question(0);
    assert!(fx.spooled().is_empty());
    assert!(fx.saved().is_empty());
}

#[tokio::test]
async fn one_address_gets_four_connections_and_no_more() {
    let fx = Fixture::start().await;
    let mut held = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_ADDRESS {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, fx.port()))
            .await
            .unwrap();
        // The start of a head, so the server has taken the connection.
        stream
            .write_all(b"POST /ipp/print HTTP/1.1\r\n")
            .await
            .unwrap();
        held.push(stream);
    }
    // Give the accept loop the time to count them.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let body = ipp(op::GET_PRINTER_ATTRIBUTES).encode();
    let (http, _) = exchange(fx.port(), &framed(fx.port(), &body, &[])).await;
    assert_eq!(http, 0, "the fifth connection was answered");

    drop(held.pop());
    let mut http = 0;
    for _ in 0..200 {
        http = exchange(fx.port(), &framed(fx.port(), &body, &[])).await.0;
        if http == 200 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(http, 200);
}

#[tokio::test]
async fn several_requests_go_over_one_connection() {
    let fx = Fixture::start().await;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, fx.port()))
        .await
        .unwrap();
    for request_id in 1..=3u32 {
        let mut request = ipp(op::GET_PRINTER_ATTRIBUTES);
        request.request_id = request_id;
        request.push(Attr::new(
            "requested-attributes",
            Value::keyword("printer-name"),
        ));
        let body = request.encode();
        let head = format!(
            "POST /ipp/print HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/ipp\r\n\
             Content-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
        let mut response = Vec::new();
        let (http, message) = loop {
            let mut step = [0u8; 1024];
            let n = stream.read(&mut step).await.unwrap();
            assert!(n > 0, "the connection was closed");
            response.extend_from_slice(&step[..n]);
            // Complete once the body has the length the head announces.
            let Some(head_end) = response.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = std::str::from_utf8(&response[..head_end]).unwrap();
            let length: usize = head
                .split("Content-Length: ")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next())
                .unwrap()
                .parse()
                .unwrap();
            if response.len() == head_end + 4 + length {
                break parse_response(&response);
            }
        };
        assert_eq!(http, 200);
        let message = message.unwrap();
        assert_eq!(message.request_id, request_id);
        let printer = &message.groups[1];
        assert_eq!(printer.attrs.len(), 1);
        assert_eq!(
            printer.attrs[0].values[0].as_str(),
            Some("OpenPlay on Test")
        );
    }
}

#[tokio::test]
async fn with_nobody_to_ask_a_job_is_deleted() {
    let Fixture { inbox, state, dirs } = Fixture::start().await;
    drop(state);
    let port = inbox.local_addr().port();
    let mut body = print_job("Nobody").encode();
    body.extend_from_slice(&pdf(1_000));
    let (_, response) = exchange(port, &framed(port, &body, &[])).await;
    assert_eq!(response.unwrap().code, status::INTERNAL_ERROR);
    assert_eq!(inbox.questions_asked(), 0);
    assert!(names(&dirs.path().join("spool")).is_empty());
    assert!(names(&dirs.path().join("Downloads")).is_empty());
}

#[tokio::test]
async fn only_pdf_and_jpeg_are_offered() {
    let fx = Fixture::start().await;
    let response = fx.send(&ipp(op::GET_PRINTER_ATTRIBUTES), b"").await;
    let formats = response
        .get(tag::PRINTER, "document-format-supported")
        .unwrap();
    let formats: Vec<_> = formats.values.iter().filter_map(Value::as_str).collect();
    assert_eq!(
        formats,
        ["application/pdf", "image/jpeg", "application/octet-stream"]
    );
    let operations = response.get(tag::PRINTER, "operations-supported").unwrap();
    let operations: Vec<_> = operations.values.iter().filter_map(Value::as_i32).collect();
    assert_eq!(operations, [2, 4, 5, 6, 8, 9, 10, 11]);
}

#[tokio::test]
async fn stopping_deletes_a_waiting_job_and_a_start_sweeps_the_spool() {
    let mut fx = Fixture::start().await;
    let port = fx.port();
    fx.send(&print_job("Waiting"), &pdf(1_000)).await;
    fx.question().await;
    assert_eq!(fx.spooled().len(), 1);

    let Fixture { inbox, dirs, .. } = fx;
    drop(inbox);
    assert!(names(&dirs.path().join("spool")).is_empty());
    assert!(names(&dirs.path().join("Downloads")).is_empty());
    // Nothing listens any more.
    let mut gone = false;
    for _ in 0..200 {
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(gone);

    // What a killed run left in the spool goes at the next start.
    fs::write(
        dirs.path().join("spool").join("job-9.spool"),
        b"left behind",
    )
    .unwrap();
    let fx = Fixture::start_in(dirs, Duration::ZERO).await;
    assert!(fx.spooled().is_empty());
}
