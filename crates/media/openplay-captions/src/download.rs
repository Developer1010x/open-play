//! The "Download model" step (slice 4 of #117), behind the `download` feature.
//!
//! This is the only network code in the crate, and it runs only when a person
//! asks for it. It fetches **one pinned file** from the **one pinned address**
//! of an entry in [`MODELS`] and keeps it only if it is exactly that file:
//!
//! - https only (also after a redirect; Hugging Face sends the file from a CDN),
//!   a small redirect limit, the operating system's root certificates, no
//!   cookies, no `Accept-Encoding`, and a generic `User-Agent`.
//! - The bytes go to `<dir>/<name>.part`. The size cap is the pinned size: a
//!   different `Content-Length`, or more bytes than that, stops the transfer.
//! - SHA-256 is computed while streaming and compared with the pinned digest in
//!   constant time **before** the rename to `<name>` (the comparison is the only
//!   proof; the file is not read back). A partial or unverified
//!   file is never left under the real name, and the `.part` is removed on any
//!   failure or cancel.
//! - The network read runs on its own thread, so a cancel or a stalled server is
//!   noticed within a fraction of a second, not when the socket gives up.
//! - Nothing here logs or prints, and no error carries a URL, a path or bytes.
//!
//! `dir` is a parameter: the caller passes the models folder (the same one it
//! gives to [`verify_model`]). The tests use a loopback server through a
//! test-only [`Config`]; the production path is https only.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::model::{find_spec, hex_eq_constant_time, verify_model, ModelSpec, VerifiedModel};

/// Where every pinned model lives. Only the file name is added.
const BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
/// Generic on purpose: no version, no person, no machine.
const USER_AGENT: &str = "openplay-captions";
/// Hugging Face answers with one redirect to its CDN; a few more are tolerated.
const MAX_REDIRECTS: u32 = 4;
const CHUNK: usize = 64 * 1024;

/// Why a download did not produce a model. The messages are plain sentences for
/// the window; none carries an address, a path or file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("That model is not one OpenPlay knows")]
    UnknownModel,
    #[error("Could not reach the download site. Check the internet connection")]
    Offline,
    #[error("The download site did not give the file (status {0})")]
    HttpStatus(u16),
    #[error("The download was sent somewhere that is not a secure address, so it was refused")]
    NotHttps,
    #[error("The download site sent the request on too many times, so it was refused")]
    Redirect,
    #[error("The downloaded file is not the expected size, so it was thrown away")]
    WrongSize,
    #[error("The downloaded file does not match the expected checksum, so it was thrown away")]
    WrongHash,
    #[error("The connection dropped before the file was complete")]
    Interrupted,
    #[error("No data arrived for too long, so the download was given up")]
    Stalled,
    #[error("There is not enough free disk space for the model")]
    DiskFull,
    #[error("OpenPlay is not allowed to write in the models folder")]
    Permission,
    #[error("The models folder could not be written")]
    Disk,
    #[error("This computer's trusted certificates could not be read")]
    NoTrust,
    #[error("A different file with that name is already in the models folder")]
    FileInTheWay,
    #[error("The download was cancelled")]
    Cancelled,
}

/// How a download talks to the network. [`Config::production`] is the only
/// constructor outside tests.
struct Config {
    https_only: bool,
    /// No byte for this long, after the headers, ends the transfer.
    stall: Duration,
}

impl Config {
    fn production() -> Self {
        Self {
            https_only: true,
            stall: Duration::from_secs(30),
        }
    }

    /// Plain http to 127.0.0.1, for the loopback tests only. Not compiled into
    /// a build: no app can reach it.
    #[cfg(test)]
    fn loopback(stall: Duration) -> Self {
        Self {
            https_only: false,
            stall,
        }
    }
}

/// The pinned address of `spec`.
pub fn model_url(spec: &ModelSpec) -> String {
    format!("{BASE_URL}{}", spec.name)
}

/// Downloads the model called `name` (an entry of [`MODELS`](crate::MODELS)) into
/// `dir` and returns it verified.
///
/// If the file is already there and verifies, nothing is fetched. A different
/// file with that name is never overwritten ([`DownloadError::FileInTheWay`]).
/// `cancel` is checked about every 100 ms. `progress` gets `(bytes so far,
/// pinned total)`, never more than the total, and no text.
pub fn download_model(
    dir: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<VerifiedModel, DownloadError> {
    let spec = find_spec(name).ok_or(DownloadError::UnknownModel)?;
    run(
        &Config::production(),
        &model_url(spec),
        dir,
        spec,
        cancel,
        progress,
    )
}

/// What the network thread sends to the one that writes the file.
enum Msg {
    Head(Option<u64>),
    Chunk(Vec<u8>),
    Done,
    Failed(DownloadError),
}

/// Removes the `.part` when dropped, unless the rename happened.
struct PartGuard {
    path: PathBuf,
    armed: bool,
}

impl Drop for PartGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn run(
    cfg: &Config,
    url: &str,
    dir: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<VerifiedModel, DownloadError> {
    let final_path = dir.join(spec.name);
    if fs::symlink_metadata(&final_path).is_ok() {
        // Already there: fine if it is the pinned file, never replaced if not.
        return verify_model(dir, spec).map_err(|_| DownloadError::FileInTheWay);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(DownloadError::Cancelled);
    }
    make_dir(dir)?;

    let agent = build_agent(cfg, spec.bytes)?;
    let part_path = dir.join(format!("{}.part", spec.name));
    // A leftover `.part` is ours and never trusted: start again.
    match fs::remove_file(&part_path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(map_disk(&e)),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .map_err(|e| map_disk(&e))?;
    let mut guard = PartGuard {
        path: part_path.clone(),
        armed: true,
    };

    let (tx, rx) = mpsc::sync_channel::<Msg>(4);
    let url = url.to_string();
    let max = spec.bytes;
    std::thread::Builder::new()
        .name("model-download-net".into())
        .spawn(move || fetch(&agent, &url, max, &tx))
        .map_err(|_| DownloadError::Offline)?;

    let total = spec.bytes;
    let mut hasher = Sha256::new();
    let mut got: u64 = 0;
    let mut headers_seen = false;
    let mut last_data = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(DownloadError::Cancelled);
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Head(len)) => {
                headers_seen = true;
                last_data = Instant::now();
                if len.is_some_and(|l| l != total) {
                    return Err(DownloadError::WrongSize);
                }
            }
            Ok(Msg::Chunk(bytes)) => {
                got += bytes.len() as u64;
                if got > total {
                    return Err(DownloadError::WrongSize);
                }
                hasher.update(&bytes);
                file.write_all(&bytes).map_err(|e| map_disk(&e))?;
                last_data = Instant::now();
                progress(got, total);
            }
            Ok(Msg::Done) => break,
            Ok(Msg::Failed(e)) => return Err(e),
            Err(RecvTimeoutError::Timeout) => {
                if headers_seen && last_data.elapsed() > cfg.stall {
                    return Err(DownloadError::Stalled);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Err(DownloadError::Interrupted),
        }
    }
    if got != total {
        return Err(DownloadError::WrongSize);
    }
    file.flush().map_err(|e| map_disk(&e))?;
    file.sync_all().map_err(|e| map_disk(&e))?;
    drop(file);

    // The pinned digest decides, before the file gets its real name.
    if !hex_eq_constant_time(&hasher.finalize(), spec.sha256) {
        return Err(DownloadError::WrongHash);
    }
    fs::rename(&part_path, &final_path).map_err(|e| map_disk(&e))?;
    guard.armed = false;
    Ok(VerifiedModel::proven_by_download(spec.name, final_path))
}

fn build_agent(cfg: &Config, bytes: u64) -> Result<ureq::Agent, DownloadError> {
    let mut tls = ureq::tls::TlsConfig::builder();
    if cfg.https_only {
        let loaded = rustls_native_certs::load_native_certs();
        let roots: Vec<_> = loaded
            .certs
            .iter()
            .map(|c| ureq::tls::Certificate::from_der(c.as_ref()).to_owned())
            .collect();
        if roots.is_empty() {
            return Err(DownloadError::NoTrust);
        }
        tls = tls
            .root_certs(ureq::tls::RootCerts::Specific(Arc::new(roots)))
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ));
    }
    // The whole body gets a generous budget (about 30 KB/s plus ten minutes),
    // so an abandoned reader thread ends on its own. The stall check and the
    // cancel flag are what the person actually waits for.
    let body_budget = Duration::from_secs(bytes / (30 * 1024) + 600);
    let config = ureq::Agent::config_builder()
        .https_only(cfg.https_only)
        .max_redirects(MAX_REDIRECTS)
        .max_redirects_will_error(true)
        .user_agent(USER_AGENT)
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(body_budget))
        .tls_config(tls.build())
        .build();
    Ok(ureq::Agent::new_with_config(config))
}

/// The network thread: request, then the body in chunks. It stops when the
/// receiving side is gone.
fn fetch(agent: &ureq::Agent, url: &str, max: u64, tx: &mpsc::SyncSender<Msg>) {
    let response = match agent.get(url).call() {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(Msg::Failed(map_ureq(&e)));
            return;
        }
    };
    let mut body = response.into_body();
    if tx.send(Msg::Head(body.content_length())).is_err() {
        return;
    }
    // One byte of slack: more than `max` is noticed by the writer first.
    let mut reader = body.with_config().limit(max + 1).reader();
    let mut buf = vec![0u8; CHUNK];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => {
                let _ = tx.send(Msg::Done);
                return;
            }
            Ok(n) => {
                if tx.send(Msg::Chunk(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
            Err(e) => {
                let _ = tx.send(Msg::Failed(map_read(&e)));
                return;
            }
        }
    }
}

fn map_ureq(e: &ureq::Error) -> DownloadError {
    match e {
        ureq::Error::StatusCode(code) => DownloadError::HttpStatus(*code),
        ureq::Error::RequireHttpsOnly(_) => DownloadError::NotHttps,
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => DownloadError::Redirect,
        ureq::Error::BodyExceedsLimit(_) => DownloadError::WrongSize,
        ureq::Error::Io(io) => map_read(io),
        ureq::Error::Timeout(_) => DownloadError::Stalled,
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => DownloadError::NoTrust,
        // Resolution, connection, a malformed reply: nothing usable came back.
        _ => DownloadError::Offline,
    }
}

/// A read error: ureq wraps its own errors in `io::Error`.
fn map_read(e: &io::Error) -> DownloadError {
    if let Some(inner) = e.get_ref().and_then(|i| i.downcast_ref::<ureq::Error>()) {
        return map_ureq(inner);
    }
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => DownloadError::Stalled,
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => DownloadError::Offline,
        _ => DownloadError::Interrupted,
    }
}

/// A local file error.
fn map_disk(e: &io::Error) -> DownloadError {
    if e.kind() == io::ErrorKind::StorageFull {
        return DownloadError::DiskFull;
    }
    #[cfg(unix)]
    if e.raw_os_error() == Some(28) {
        // ENOSPC, on a platform that does not map it to `StorageFull`.
        return DownloadError::DiskFull;
    }
    match e.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            DownloadError::Permission
        }
        _ => DownloadError::Disk,
    }
}

/// Creates the models folder (owner only on Unix) if it is missing.
fn make_dir(dir: &Path) -> Result<(), DownloadError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| map_disk(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    /// What the loopback server does for one request.
    #[derive(Clone)]
    enum Serve {
        /// Sends this body with the right Content-Length.
        Body(Vec<u8>),
        /// Promises `claimed` bytes in Content-Length and sends `body`.
        Claim { claimed: u64, body: Vec<u8> },
        /// Promises `claimed`, sends `body`, then closes the socket.
        Cut { claimed: u64, body: Vec<u8> },
        /// Chunked, no Content-Length, exactly this body.
        Chunked(Vec<u8>),
        /// Chunked, no Content-Length, endless `0x41` bytes.
        Endless,
        /// Sends `first`, then goes silent for a long while.
        Stall { claimed: u64, first: Vec<u8> },
        /// A status line and no body.
        Status(u16),
        /// Redirects to this location.
        Redirect(String),
    }

    struct Server {
        port: u16,
        /// Bytes the server managed to write, over all requests.
        sent: Arc<AtomicUsize>,
    }

    impl Server {
        fn start(serve: Serve) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let sent = Arc::new(AtomicUsize::new(0));
            let counter = sent.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { return };
                    let serve = serve.clone();
                    let counter = counter.clone();
                    std::thread::spawn(move || {
                        let _ = handle(stream, &serve, &counter);
                    });
                }
            });
            Self { port, sent }
        }

        fn url(&self) -> String {
            format!("http://127.0.0.1:{}/ggml-test.bin", self.port)
        }
    }

    fn handle(mut s: TcpStream, serve: &Serve, sent: &AtomicUsize) -> io::Result<()> {
        let mut reader = BufReader::new(s.try_clone()?);
        let mut line = String::new();
        // Read the request head only.
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let mut put = |bytes: &[u8]| -> io::Result<()> {
            s.write_all(bytes)?;
            sent.fetch_add(bytes.len(), Ordering::SeqCst);
            Ok(())
        };
        match serve {
            Serve::Body(b) => {
                put(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", b.len()).as_bytes())?;
                put(b)
            }
            Serve::Claim { claimed, body } => {
                put(format!("HTTP/1.1 200 OK\r\nContent-Length: {claimed}\r\n\r\n").as_bytes())?;
                put(body)
            }
            Serve::Cut { claimed, body } => {
                put(format!("HTTP/1.1 200 OK\r\nContent-Length: {claimed}\r\n\r\n").as_bytes())?;
                put(body)?;
                // Dropping the stream closes it short of `claimed`.
                Ok(())
            }
            Serve::Chunked(b) => {
                put(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")?;
                for part in b.chunks(8192) {
                    put(format!("{:x}\r\n", part.len()).as_bytes())?;
                    put(part)?;
                    put(b"\r\n")?;
                }
                put(b"0\r\n\r\n")
            }
            Serve::Endless => {
                put(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")?;
                let block = vec![0x41u8; 16 * 1024];
                loop {
                    put(format!("{:x}\r\n", block.len()).as_bytes())?;
                    put(&block)?;
                    put(b"\r\n")?;
                }
            }
            Serve::Stall { claimed, first } => {
                put(format!("HTTP/1.1 200 OK\r\nContent-Length: {claimed}\r\n\r\n").as_bytes())?;
                put(first)?;
                std::thread::sleep(Duration::from_secs(20));
                Ok(())
            }
            Serve::Status(code) => put(
                format!("HTTP/1.1 {code} Nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            ),
            Serve::Redirect(to) => put(
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            ),
        }
    }

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A pinned entry for `content`. Leaks the strings: test only.
    fn spec_for(content: &[u8]) -> ModelSpec {
        ModelSpec {
            name: "ggml-test.bin",
            bytes: content.len() as u64,
            sha256: Box::leak(hex(content).into_boxed_str()),
        }
    }

    /// Pseudo-random but fixed content, larger than one chunk.
    fn content(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    struct Outcome {
        result: Result<VerifiedModel, DownloadError>,
        progress: Vec<(u64, u64)>,
        dir: tempfile::TempDir,
        spec: ModelSpec,
    }

    impl Outcome {
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(self.dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        }
        fn err(&self) -> DownloadError {
            *self.result.as_ref().expect_err("expected a failure")
        }
        fn nothing_left_over(&self) {
            assert_eq!(self.names(), Vec::<String>::new());
        }
    }

    fn go(serve: Serve, pinned: &[u8], stall: Duration, cancel: &AtomicBool) -> Outcome {
        go_with(serve, pinned, stall, cancel, |_, _| {})
    }

    fn go_with(
        serve: Serve,
        pinned: &[u8],
        stall: Duration,
        cancel: &AtomicBool,
        mut hook: impl FnMut(u64, u64),
    ) -> Outcome {
        let server = Server::start(serve);
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(pinned);
        let mut progress = Vec::new();
        let result = run(
            &Config::loopback(stall),
            &server.url(),
            dir.path(),
            &spec,
            cancel,
            &mut |d, t| {
                progress.push((d, t));
                hook(d, t);
            },
        );
        Outcome {
            result,
            progress,
            dir,
            spec,
        }
    }

    const STALL: Duration = Duration::from_secs(10);

    #[test]
    fn right_bytes_give_the_verified_file_and_no_part() {
        let c = content(300_000);
        let cancel = AtomicBool::new(false);
        let o = go(Serve::Body(c.clone()), &c, STALL, &cancel);
        let model = o.result.as_ref().unwrap();
        assert_eq!(model.path(), o.dir.path().join("ggml-test.bin"));
        assert_eq!(fs::read(model.path()).unwrap(), c);
        assert_eq!(o.names(), vec!["ggml-test.bin".to_string()]);
        // Progress rises, never passes the pinned total, and ends on it.
        assert!(o.progress.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(o
            .progress
            .iter()
            .all(|&(d, t)| d <= t && t == c.len() as u64));
        assert_eq!(o.progress.last(), Some(&(c.len() as u64, c.len() as u64)));
        verify_model(o.dir.path(), &o.spec).unwrap();
    }

    #[test]
    fn wrong_bytes_of_the_right_size_are_not_renamed() {
        let c = content(200_000);
        let mut bad = c.clone();
        bad[100_000] ^= 1;
        let cancel = AtomicBool::new(false);
        let o = go(Serve::Body(bad), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::WrongHash);
        o.nothing_left_over();
    }

    #[test]
    fn more_bytes_than_pinned_stop_at_the_cap() {
        let c = content(200_000);
        let mut more = c.clone();
        more.extend_from_slice(&[7u8; 50_000]);
        let cancel = AtomicBool::new(false);
        // No Content-Length to check first: only the cap can notice.
        let o = go(Serve::Chunked(more), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::WrongSize);
        assert!(o.progress.iter().all(|&(d, t)| d <= t), "{:?}", o.progress);
        o.nothing_left_over();
    }

    #[test]
    fn an_endless_body_without_a_length_stops_at_the_cap() {
        let c = content(100_000);
        let cancel = AtomicBool::new(false);
        let server = Server::start(Serve::Endless);
        let dir = tempfile::tempdir().unwrap();
        let spec = spec_for(&c);
        let mut worst = 0;
        let r = run(
            &Config::loopback(STALL),
            &server.url(),
            dir.path(),
            &spec,
            &cancel,
            &mut |d, t| {
                assert!(d <= t);
                worst = worst.max(d);
            },
        );
        assert_eq!(r.unwrap_err(), DownloadError::WrongSize);
        assert!(worst <= c.len() as u64);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_different_content_length_is_refused_before_any_byte_is_written() {
        let c = content(100_000);
        let cancel = AtomicBool::new(false);
        let o = go(
            Serve::Claim {
                claimed: c.len() as u64 + 1,
                body: c.clone(),
            },
            &c,
            STALL,
            &cancel,
        );
        assert_eq!(o.err(), DownloadError::WrongSize);
        assert!(o.progress.is_empty());
        o.nothing_left_over();
    }

    #[test]
    fn fewer_bytes_than_pinned_are_refused() {
        let c = content(100_000);
        let cancel = AtomicBool::new(false);
        // Honest short body: Content-Length matches what is sent, not the pin.
        let o = go(Serve::Body(c[..99_000].to_vec()), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::WrongSize);
        o.nothing_left_over();
    }

    #[test]
    fn a_dropped_connection_mid_stream_leaves_nothing() {
        let c = content(300_000);
        let cancel = AtomicBool::new(false);
        let o = go(
            Serve::Cut {
                claimed: c.len() as u64,
                body: c[..120_000].to_vec(),
            },
            &c,
            STALL,
            &cancel,
        );
        assert!(
            matches!(
                o.result,
                Err(DownloadError::Interrupted | DownloadError::Offline)
            ),
            "{:?}",
            o.result.as_ref().err()
        );
        assert!(!o.progress.is_empty());
        o.nothing_left_over();
    }

    #[test]
    fn a_silent_server_ends_as_stalled_and_leaves_nothing() {
        let c = content(300_000);
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let o = go(
            Serve::Stall {
                claimed: c.len() as u64,
                first: c[..70_000].to_vec(),
            },
            &c,
            Duration::from_millis(400),
            &cancel,
        );
        assert_eq!(o.err(), DownloadError::Stalled);
        assert!(started.elapsed() < Duration::from_secs(10));
        o.nothing_left_over();
    }

    #[test]
    fn cancel_mid_stream_stops_promptly_and_leaves_nothing() {
        let c = content(2_000_000);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        // The server sends the first part, then goes quiet: only the cancel can
        // end this transfer before the stall limit.
        let o = go_with(
            Serve::Stall {
                claimed: c.len() as u64,
                first: c[..200_000].to_vec(),
            },
            &c,
            Duration::from_secs(60),
            &cancel,
            move |done, _| {
                if done >= 100_000 {
                    flag.store(true, Ordering::SeqCst);
                }
            },
        );
        assert_eq!(o.err(), DownloadError::Cancelled);
        o.nothing_left_over();
    }

    #[test]
    fn cancel_before_the_start_touches_nothing() {
        let c = content(1000);
        let cancel = AtomicBool::new(true);
        let o = go(Serve::Body(c.clone()), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::Cancelled);
        o.nothing_left_over();
    }

    #[test]
    fn a_bad_status_is_reported_with_its_code() {
        let c = content(1000);
        let cancel = AtomicBool::new(false);
        let o = go(Serve::Status(404), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::HttpStatus(404));
        o.nothing_left_over();
    }

    #[test]
    fn an_endless_redirect_loop_is_cut_off() {
        let c = content(1000);
        let cancel = AtomicBool::new(false);
        // The server sends every request back to itself.
        let o = go(Serve::Redirect("/ggml-test.bin".into()), &c, STALL, &cancel);
        assert_eq!(o.err(), DownloadError::Redirect);
        o.nothing_left_over();
    }

    #[test]
    fn the_production_configuration_refuses_plain_http() {
        // The production configuration, against a plain http address: refused
        // before any byte is asked for, and nothing written. (A redirect to
        // plain http is refused by the same switch; no test can serve https.)
        let c = content(1000);
        let server = Server::start(Serve::Body(c.clone()));
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let r = run(
            &Config::production(),
            &server.url(),
            dir.path(),
            &spec_for(&c),
            &cancel,
            &mut |_, _| {},
        );
        assert_eq!(r.unwrap_err(), DownloadError::NotHttps);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(server.sent.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_file_already_there_is_kept_not_fetched_again() {
        let c = content(5000);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ggml-test.bin"), &c).unwrap();
        let cancel = AtomicBool::new(false);
        // No server at all: a fetch would fail with Offline.
        let r = run(
            &Config::loopback(STALL),
            "http://127.0.0.1:1/x",
            dir.path(),
            &spec_for(&c),
            &cancel,
            &mut |_, _| panic!("no progress expected"),
        );
        assert!(r.is_ok());
    }

    #[test]
    fn a_different_file_with_the_name_is_never_overwritten() {
        let c = content(5000);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ggml-test.bin"), b"the user's own file").unwrap();
        let cancel = AtomicBool::new(false);
        let server = Server::start(Serve::Body(c.clone()));
        let r = run(
            &Config::loopback(STALL),
            &server.url(),
            dir.path(),
            &spec_for(&c),
            &cancel,
            &mut |_, _| {},
        );
        assert_eq!(r.unwrap_err(), DownloadError::FileInTheWay);
        assert_eq!(
            fs::read(dir.path().join("ggml-test.bin")).unwrap(),
            b"the user's own file"
        );
    }

    #[test]
    fn a_stale_part_file_is_replaced_not_trusted() {
        let c = content(5000);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("ggml-test.bin.part"), b"junk").unwrap();
        let cancel = AtomicBool::new(false);
        let server = Server::start(Serve::Body(c.clone()));
        run(
            &Config::loopback(STALL),
            &server.url(),
            dir.path(),
            &spec_for(&c),
            &cancel,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(!dir.path().join("ggml-test.bin.part").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_is_a_permission_message() {
        use std::os::unix::fs::PermissionsExt;
        let c = content(1000);
        let dir = tempfile::tempdir().unwrap();
        let ro = dir.path().join("ro");
        fs::create_dir(&ro).unwrap();
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o500)).unwrap();
        // Running as root ignores the mode; only assert where it applies.
        if fs::File::create(ro.join("probe")).is_ok() {
            return;
        }
        let server = Server::start(Serve::Body(c.clone()));
        let cancel = AtomicBool::new(false);
        let r = run(
            &Config::loopback(STALL),
            &server.url(),
            &ro,
            &spec_for(&c),
            &cancel,
            &mut |_, _| {},
        );
        fs::set_permissions(&ro, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(r.unwrap_err(), DownloadError::Permission);
    }

    #[test]
    fn disk_full_is_its_own_message() {
        assert_eq!(
            map_disk(&io::Error::from(io::ErrorKind::StorageFull)),
            DownloadError::DiskFull
        );
        #[cfg(unix)]
        assert_eq!(
            map_disk(&io::Error::from_raw_os_error(28)),
            DownloadError::DiskFull
        );
        assert_eq!(
            map_disk(&io::Error::from(io::ErrorKind::PermissionDenied)),
            DownloadError::Permission
        );
    }

    #[test]
    fn the_production_address_is_https_and_only_for_the_pinned_table() {
        for m in crate::MODELS {
            let url = model_url(m);
            assert!(url.starts_with("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/"));
            assert!(url.ends_with(m.name) && !url.contains(['?', '#']));
        }
        assert!(Config::production().https_only);
        let cancel = AtomicBool::new(false);
        let dir = tempfile::tempdir().unwrap();
        // A name not in the table never reaches the network.
        assert_eq!(
            download_model(dir.path(), "../x.bin", &cancel, &mut |_, _| {}).unwrap_err(),
            DownloadError::UnknownModel
        );
    }

    #[test]
    fn messages_carry_no_address_path_or_bytes() {
        let all = [
            DownloadError::UnknownModel,
            DownloadError::Offline,
            DownloadError::HttpStatus(503),
            DownloadError::NotHttps,
            DownloadError::Redirect,
            DownloadError::WrongSize,
            DownloadError::WrongHash,
            DownloadError::Interrupted,
            DownloadError::Stalled,
            DownloadError::DiskFull,
            DownloadError::Permission,
            DownloadError::Disk,
            DownloadError::NoTrust,
            DownloadError::FileInTheWay,
            DownloadError::Cancelled,
        ];
        for e in all {
            let text = e.to_string().to_lowercase();
            for bad in [
                "http:",
                "https:",
                "//",
                "/home",
                "\\users",
                "?",
                "huggingface",
            ] {
                assert!(!text.contains(bad), "{text}");
            }
            // The window shows these next to a live cast.
            for word in ["ended", "failed", "stopped", "error"] {
                assert!(!text.contains(word), "{text}");
            }
        }
    }

    #[test]
    fn the_source_prints_no_address_path_or_bytes() {
        let src = include_str!("download.rs");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        let code: Vec<&str> = code
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        for line in &code {
            assert!(!line.contains("{:?}") && !line.contains("{:#?}"), "{line}");
        }
        // The only two `format!` calls build the pinned address and the .part name.
        let formats: Vec<&&str> = code.iter().filter(|l| l.contains("format!(")).collect();
        assert_eq!(formats.len(), 2, "{formats:?}");
        assert!(formats.iter().any(|l| l.contains("{BASE_URL}")));
        assert!(formats.iter().any(|l| l.contains(".part")));
    }

    #[test]
    fn only_one_request_is_made_per_download() {
        // Guard against a retry loop sneaking in: one request, one connection.
        let c = content(1000);
        let server = Server::start(Serve::Status(500));
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let r = run(
            &Config::loopback(STALL),
            &server.url(),
            dir.path(),
            &spec_for(&c),
            &cancel,
            &mut |_, _| {},
        );
        assert_eq!(r.unwrap_err(), DownloadError::HttpStatus(500));
        // One status line, once.
        let one = "HTTP/1.1 500 Nope\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".len();
        assert_eq!(server.sent.load(Ordering::SeqCst), one);
    }

    /// Fetches the real `ggml-tiny.bin` (78 MB) from Hugging Face into a
    /// temporary folder. Never run in CI: `cargo test -p openplay-captions
    /// --features download -- --ignored real_download`.
    #[test]
    #[ignore = "uses the real network and downloads 78 MB"]
    fn real_download_of_the_default_model() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let model = download_model(dir.path(), "ggml-tiny.bin", &cancel, &mut |_, _| {}).unwrap();
        assert_eq!(model.name(), "ggml-tiny.bin");
    }
}
