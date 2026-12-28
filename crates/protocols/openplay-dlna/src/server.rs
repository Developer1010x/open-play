//! A one-file HTTP server the TV fetches the media from.
//!
//! It serves exactly one path, `/<128 random bits in hex>/media.<ext>`, with
//! `GET` and `HEAD` only, and every other path gets `404`. There is no directory
//! listing and no file-system lookup from the request: the path is compared as a
//! whole string, so `..`, encodings and absolute paths never reach the disk. When
//! the renderer's address is known, any other peer gets `403`. It binds to the
//! one interface that faces the renderer, not to every interface.
//!
//! Range requests (RFC 9110 section 14) are supported for a single range, which
//! is how TVs seek. Several ranges, or a malformed header, get the whole file, as
//! the RFC allows a server to ignore `Range`.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tracing::debug;
use url::Url;

use crate::DlnaError;

const MAX_REQUEST_HEAD: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// Concurrent connections. A TV opens a few (probe, play, seek); a flood stops here.
const MAX_CONNECTIONS: usize = 16;

/// The MIME type for a file extension, or `None` if it is not a media type we
/// hand to a TV.
pub fn mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        "mpg" | "mpeg" => "video/mpeg",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        _ => return None,
    })
}

/// What a `Range` header asks for, given the file's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeSpec {
    /// No usable `Range`: send everything with `200`.
    Full,
    /// Bytes `start..=end` with `206`.
    Partial { start: u64, end: u64 },
    /// A valid range that lies past the end: `416`.
    Unsatisfiable,
}

/// Parses a `Range` header against a file of `len` bytes.
pub fn parse_range(header: Option<&str>, len: u64) -> RangeSpec {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return RangeSpec::Full;
    };
    if spec.contains(',') {
        return RangeSpec::Full;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return RangeSpec::Full;
    };
    let (first, last) = (first.trim(), last.trim());
    let num = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            s.parse().ok()
        }
    };
    if first.is_empty() {
        // Suffix: the last N bytes.
        return match num(last) {
            Some(0) => RangeSpec::Unsatisfiable,
            Some(_) if len == 0 => RangeSpec::Unsatisfiable,
            Some(n) => RangeSpec::Partial {
                start: len.saturating_sub(n),
                end: len - 1,
            },
            None => RangeSpec::Full,
        };
    }
    let Some(start) = num(first) else {
        return RangeSpec::Full;
    };
    let end = if last.is_empty() {
        None
    } else {
        match num(last) {
            Some(e) if e >= start => Some(e),
            _ => return RangeSpec::Full,
        }
    };
    if start >= len {
        return RangeSpec::Unsatisfiable;
    }
    RangeSpec::Partial {
        start,
        end: end.map_or(len - 1, |e| e.min(len - 1)),
    }
}

struct Shared {
    file: PathBuf,
    path: String,
    mime: &'static str,
    allowed_peer: Option<IpAddr>,
}

/// The running server. Dropping it stops it and every transfer in progress.
pub struct FileServer {
    url: Url,
    mime: &'static str,
    task: JoinHandle<()>,
}

impl FileServer {
    /// Starts serving `file` on `bind` (port chosen by the OS). If `allowed_peer`
    /// is set, only that address may fetch it.
    pub async fn start(
        file: &Path,
        bind: IpAddr,
        allowed_peer: Option<IpAddr>,
    ) -> Result<FileServer, DlnaError> {
        let mime = mime_for_path(file).ok_or_else(|| {
            DlnaError::Unsupported("not a known video, audio or image type".into())
        })?;
        let file = tokio::fs::canonicalize(file).await?;
        if !tokio::fs::metadata(&file).await?.is_file() {
            return Err(DlnaError::Unsupported("not a regular file".into()));
        }
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin")
            .to_ascii_lowercase();
        let token: [u8; 16] = rand::random();
        let token: String = token.iter().map(|b| format!("{b:02x}")).collect();
        let path = format!("/{token}/media.{ext}");

        let listener = TcpListener::bind(SocketAddr::new(bind, 0)).await?;
        let local = listener.local_addr()?;
        let url = Url::parse(&format!("http://{local}{path}"))
            .map_err(|e| DlnaError::Url(e.to_string()))?;

        let shared = Arc::new(Shared {
            file,
            path,
            mime,
            allowed_peer,
        });
        let task = tokio::spawn(accept_loop(listener, shared));
        Ok(FileServer { url, mime, task })
    }

    /// The URL to give the renderer.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The MIME type the file is served with.
    pub fn mime(&self) -> &'static str {
        self.mime
    }
}

impl Drop for FileServer {
    fn drop(&mut self) {
        // Aborting the accept loop drops its JoinSet, which aborts every
        // connection task with it.
        self.task.abort();
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    let mut conns = JoinSet::new();
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                // Out of file descriptors and the like: back off, do not spin.
                debug!("media server accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        while conns.try_join_next().is_some() {}
        if conns.len() >= MAX_CONNECTIONS {
            continue; // dropped: closes the socket
        }
        let shared = shared.clone();
        conns.spawn(async move {
            if let Err(e) = handle(stream, peer.ip(), &shared).await {
                debug!("media server connection ended: {e}");
            }
        });
    }
}

async fn read_head(stream: &mut TcpStream) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1024];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            buf.truncate(end);
            return Ok(String::from_utf8(buf).ok());
        }
        if buf.len() > MAX_REQUEST_HEAD {
            return Ok(None);
        }
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&byte[..n]);
    }
}

async fn reply_status(stream: &mut TcpStream, status: &str) -> std::io::Result<()> {
    let msg = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    stream.write_all(msg.as_bytes()).await?;
    stream.shutdown().await
}

async fn handle(mut stream: TcpStream, peer: IpAddr, shared: &Shared) -> std::io::Result<()> {
    let head = match tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await {
        Ok(Ok(Some(h))) => h,
        Ok(Ok(None)) => return reply_status(&mut stream, "400 Bad Request").await,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Ok(()),
    };
    // Checked after the head is read: closing with unread data makes the
    // peer's stack send a reset, and the 403 would never arrive.
    if shared.allowed_peer.is_some_and(|p| p != peer) {
        return reply_status(&mut stream, "403 Forbidden").await;
    }
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let (method, target) = (
        request_line.next().unwrap_or(""),
        request_line.next().unwrap_or(""),
    );
    if target != shared.path {
        return reply_status(&mut stream, "404 Not Found").await;
    }
    let is_head = match method {
        "GET" => false,
        "HEAD" => true,
        _ => return reply_status(&mut stream, "405 Method Not Allowed").await,
    };
    let range_header = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("range"))
        .map(|(_, v)| v.trim().to_string());

    let mut file = tokio::fs::File::open(&shared.file).await?;
    let len = file.metadata().await?.len();
    let (status, start, count, content_range) = match parse_range(range_header.as_deref(), len) {
        RangeSpec::Full => ("200 OK", 0, len, None),
        RangeSpec::Partial { start, end } => (
            "206 Partial Content",
            start,
            end - start + 1,
            Some(format!("bytes {start}-{end}/{len}")),
        ),
        RangeSpec::Unsatisfiable => {
            let msg = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(msg.as_bytes()).await?;
            return stream.shutdown().await;
        }
    };

    let mut resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {count}\r\nAccept-Ranges: bytes\r\n",
        shared.mime
    );
    if let Some(cr) = content_range {
        resp.push_str(&format!("Content-Range: {cr}\r\n"));
    }
    // DLNA headers many TVs look for: streaming transfer, and byte seeking
    // supported (DLNA.ORG_OP=01).
    resp.push_str("transferMode.dlna.org: Streaming\r\n");
    resp.push_str("contentFeatures.dlna.org: DLNA.ORG_OP=01;DLNA.ORG_CI=0\r\n");
    resp.push_str("Connection: close\r\n\r\n");
    stream.write_all(resp.as_bytes()).await?;

    if !is_head {
        file.seek(std::io::SeekFrom::Start(start)).await?;
        let mut body = file.take(count);
        tokio::io::copy(&mut body, &mut stream).await?;
    }
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::AsyncReadExt;

    #[test]
    fn ranges() {
        use RangeSpec::*;
        assert_eq!(parse_range(None, 100), Full);
        assert_eq!(
            parse_range(Some("bytes=0-9"), 100),
            Partial { start: 0, end: 9 }
        );
        assert_eq!(
            parse_range(Some("bytes=90-"), 100),
            Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=-10"), 100),
            Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=-500"), 100),
            Partial { start: 0, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=50-5000"), 100),
            Partial { start: 50, end: 99 }
        );
        assert_eq!(parse_range(Some("bytes=100-"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
        // Ignored, as RFC 9110 allows: malformed, reversed, multiple, other units.
        assert_eq!(parse_range(Some("bytes=9-1"), 100), Full);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), Full);
        assert_eq!(parse_range(Some("bytes=a-b"), 100), Full);
        assert_eq!(parse_range(Some("bytes=+1-2"), 100), Full);
        assert_eq!(parse_range(Some("items=0-1"), 100), Full);
        assert_eq!(
            parse_range(Some("bytes=99999999999999999999999-"), 100),
            Full
        );
    }

    #[test]
    fn mime_types() {
        assert_eq!(mime_for_path(Path::new("/a/b.MP4")), Some("video/mp4"));
        assert_eq!(mime_for_path(Path::new("song.flac")), Some("audio/flac"));
        assert_eq!(mime_for_path(Path::new("notes.txt")), None);
        assert_eq!(mime_for_path(Path::new("noext")), None);
    }

    async fn fetch(addr: SocketAddr, request: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    fn sample() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"0123456789abcdefghij").unwrap();
        std::fs::write(dir.path().join("secret.txt"), b"do not serve").unwrap();
        (dir, path)
    }

    fn addr_of(server: &FileServer) -> SocketAddr {
        crate::http::socket_addr(server.url()).unwrap()
    }

    #[tokio::test]
    async fn serves_the_one_file_with_ranges() {
        let (_dir, path) = sample();
        let server = FileServer::start(&path, "127.0.0.1".parse().unwrap(), None)
            .await
            .unwrap();
        let addr = addr_of(&server);
        let p = server.url().path().to_string();
        assert!(p.ends_with("/media.mp4") && p.len() == 1 + 32 + 10, "{p}");

        let full = fetch(addr, &format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n")).await;
        assert!(full.starts_with("HTTP/1.1 200 OK\r\n"), "{full}");
        assert!(full.contains("Content-Type: video/mp4\r\n"));
        assert!(full.contains("Content-Length: 20\r\n"));
        assert!(full.ends_with("\r\n\r\n0123456789abcdefghij"));

        let part = fetch(
            addr,
            &format!("GET {p} HTTP/1.1\r\nHost: x\r\nrange: bytes=5-9\r\n\r\n"),
        )
        .await;
        assert!(
            part.starts_with("HTTP/1.1 206 Partial Content\r\n"),
            "{part}"
        );
        assert!(part.contains("Content-Range: bytes 5-9/20\r\n"));
        assert!(part.ends_with("\r\n\r\n56789"));

        let tail = fetch(
            addr,
            &format!("GET {p} HTTP/1.1\r\nRange: bytes=-3\r\n\r\n"),
        )
        .await;
        assert!(tail.ends_with("\r\n\r\nhij"), "{tail}");

        let past = fetch(
            addr,
            &format!("GET {p} HTTP/1.1\r\nRange: bytes=20-\r\n\r\n"),
        )
        .await;
        assert!(past.starts_with("HTTP/1.1 416 "), "{past}");
        assert!(past.contains("Content-Range: bytes */20\r\n"));

        let head = fetch(addr, &format!("HEAD {p} HTTP/1.1\r\n\r\n")).await;
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(head.ends_with("\r\n\r\n"), "HEAD has no body: {head}");
    }

    #[tokio::test]
    async fn refuses_every_other_path_and_method() {
        let (_dir, path) = sample();
        let server = FileServer::start(&path, "127.0.0.1".parse().unwrap(), None)
            .await
            .unwrap();
        let addr = addr_of(&server);
        let p = server.url().path().to_string();
        let token_dir = p.trim_end_matches("media.mp4");
        for target in [
            "/".to_string(),
            "/secret.txt".to_string(),
            "/clip.mp4".to_string(),
            token_dir.to_string(),
            format!("{token_dir}../secret.txt"),
            format!("{token_dir}%2e%2e/secret.txt"),
            format!("{p}/../../secret.txt"),
            format!("{p}?x=1"),
            p.to_uppercase(),
            path.display().to_string(),
            "/etc/passwd".to_string(),
        ] {
            let r = fetch(addr, &format!("GET {target} HTTP/1.1\r\n\r\n")).await;
            assert!(r.starts_with("HTTP/1.1 404 "), "{target} gave {r}");
            assert!(!r.contains("do not serve") && !r.contains("0123"));
        }
        let post = fetch(addr, &format!("POST {p} HTTP/1.1\r\n\r\n")).await;
        assert!(post.starts_with("HTTP/1.1 405 "), "{post}");
        let junk = fetch(addr, &"A".repeat(MAX_REQUEST_HEAD + 10)).await;
        assert!(junk.starts_with("HTTP/1.1 400 "), "{junk}");
    }

    #[tokio::test]
    async fn refuses_peers_other_than_the_renderer() {
        let (_dir, path) = sample();
        let server = FileServer::start(
            &path,
            "127.0.0.1".parse().unwrap(),
            Some("192.0.2.7".parse().unwrap()),
        )
        .await
        .unwrap();
        let p = server.url().path().to_string();
        let r = fetch(addr_of(&server), &format!("GET {p} HTTP/1.1\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 403 "), "{r}");
    }

    #[tokio::test]
    async fn stops_when_dropped_and_refuses_non_media() {
        let (dir, path) = sample();
        let server = FileServer::start(&path, "127.0.0.1".parse().unwrap(), None)
            .await
            .unwrap();
        let addr = addr_of(&server);
        drop(server);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(TcpStream::connect(addr).await.is_err());

        let txt = dir.path().join("secret.txt");
        assert!(FileServer::start(&txt, "127.0.0.1".parse().unwrap(), None)
            .await
            .is_err());
        let fake_dir = dir.path().join("folder.mp4");
        std::fs::create_dir(&fake_dir).unwrap();
        assert!(
            FileServer::start(&fake_dir, "127.0.0.1".parse().unwrap(), None)
                .await
                .is_err()
        );
    }
}
