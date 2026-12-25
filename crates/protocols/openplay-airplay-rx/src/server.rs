//! The receiver's sockets: the control port (7000 by default), and per cast
//! the mirror stream port, a timing port and two audio ports.
//!
//! Frames go to the app's [`VideoSink`] as soon as they are decrypted, each
//! with the time the sender stamped on it. Nothing is buffered here: UxPlay
//! schedules frames against the sender's NTP clock (`sync=true` on its video
//! sink), and every late frame then adds delay. When to show a frame is the
//! sink's choice: at once, or evenly with a bounded hold
//! ([`crate::playout::ReleaseClock`]). Audio is not played: its ports take
//! the packets and drop them.
//!
//! Connection limits (patch 0003): at most [`MAX_CONNECTIONS`] at once; when
//! full, the oldest unverified one is closed. An unverified connection that
//! says nothing for [`UNVERIFIED_IDLE`] is closed.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::oneshot;
use tokio::task::{AbortHandle, JoinHandle};

use crate::conn::{Conn, Display, Outcome, Ports};
use crate::gate::{Gate, ATTEMPT_LIFE};
use crate::mirror::{Event, Header, MirrorCipher, MirrorStream, HEADER_LEN};
use crate::pairing::Identity;
use crate::rtsp::{self, Response};
use crate::txt::ServiceInfo;

pub const MAX_CONNECTIONS: usize = 8;
pub const UNVERIFIED_IDLE: Duration = Duration::from_secs(30);
/// A verified connection sends `/feedback` every 2 seconds while casting.
pub const VERIFIED_IDLE: Duration = Duration::from_secs(60);
/// How long the mirror port waits for the device to connect.
const MIRROR_ACCEPT: Duration = Duration::from_secs(10);

/// Where decoded-to-be video goes. Called from the server's tasks: keep each
/// call quick (hand the frame to the decoder's thread).
pub trait VideoSink: Send + Sync + 'static {
    /// New SPS and PPS; the picture size the sender reports.
    fn format(&self, width: f32, height: f32);
    /// An H.264 access unit in Annex B form. `keyframe`: SPS and PPS come
    /// first, a decoder can start here. `sender_ns`: the sender's clock when
    /// it made the frame, in nanoseconds (`Header::ntp_nanos`); 0 if its
    /// clock is not set. Chosen by the sender: treat it as untrusted.
    fn frame(&self, annex_b: Vec<u8>, keyframe: bool, sender_ns: u64);
    fn paused(&self);
    fn resumed(&self);
    /// The mirror stream ended.
    fn ended(&self);
}

/// Where a line per request goes, for finding out where a real device stops.
/// A line holds a connection number, the method, the path (cut to 40 safe
/// characters), the body length and the reply's status: never a body, a
/// header, a code, a key, a name or an address.
pub type Trace = Arc<dyn Fn(&str) + Send + Sync>;

/// The path of a request, safe to put in a log line.
fn safe_path(uri: &str) -> String {
    uri.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
        .take(40)
        .collect()
}

/// Everything a server needs.
#[derive(Clone)]
pub struct Receiver {
    pub gate: Gate,
    pub identity: Arc<Identity>,
    pub info: Arc<ServiceInfo>,
    pub display: Display,
    pub sink: Arc<dyn VideoSink>,
    /// `None`: nothing is reported.
    pub trace: Option<Trace>,
}

struct Slot {
    id: u64,
    verified: Arc<AtomicBool>,
    abort: AbortHandle,
}

#[derive(Default)]
struct Slots(Mutex<Vec<Slot>>);

impl Slots {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Slot>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Room for one more: close the oldest unverified if full. False if all
    /// are verified.
    fn make_room(&self) -> bool {
        let mut s = self.lock();
        if s.len() < MAX_CONNECTIONS {
            return true;
        }
        if let Some(i) = s.iter().position(|x| !x.verified.load(Ordering::Relaxed)) {
            s.remove(i).abort.abort();
            return true;
        }
        false
    }

    fn remove(&self, id: u64) {
        self.lock().retain(|x| x.id != id);
    }
}

/// Serve the control port until the listener fails.
pub async fn serve(listener: TcpListener, rx: Receiver) -> std::io::Result<()> {
    let slots = Arc::new(Slots::default());
    let next = AtomicU64::new(1);
    loop {
        let (stream, peer) = listener.accept().await?;
        if !slots.make_room() {
            drop(stream);
            continue;
        }
        let id = next.fetch_add(1, Ordering::Relaxed);
        let verified = Arc::new(AtomicBool::new(false));
        let (rx2, slots2, v2) = (rx.clone(), slots.clone(), verified.clone());
        // Register before the task can finish and remove itself.
        let mut list = slots.lock();
        let task = tokio::spawn(async move {
            let mut conn = Conn::new(
                id,
                peer.ip().to_string(),
                rx2.gate.clone(),
                rx2.identity.clone(),
                rx2.info.clone(),
                rx2.display,
            );
            let _ = connection(stream, peer, &mut conn, &rx2, &v2).await;
            conn.closed();
            if let Some(t) = &rx2.trace {
                t(&format!("conn {id} closed"));
            }
            slots2.remove(id);
        });
        list.push(Slot {
            id,
            verified,
            abort: task.abort_handle(),
        });
    }
}

/// Sockets opened for one connection's SETUP.
struct ConnPorts {
    local: IpAddr,
    timing: Option<UdpSocket>,
    mirror: Option<TcpListener>,
    audio: Option<(UdpSocket, UdpSocket)>,
    drains: Vec<JoinHandle<()>>,
}

fn bind_udp(ip: IpAddr) -> std::io::Result<UdpSocket> {
    let s = std::net::UdpSocket::bind(SocketAddr::new(ip, 0))?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s)
}

impl Ports for ConnPorts {
    fn timing(&mut self) -> std::io::Result<u16> {
        if self.timing.is_none() {
            self.timing = Some(bind_udp(self.local)?);
        }
        Ok(self
            .timing
            .as_ref()
            .map(|s| s.local_addr())
            .transpose()?
            .map_or(0, |a| a.port()))
    }

    fn mirror(&mut self) -> std::io::Result<u16> {
        let l = std::net::TcpListener::bind(SocketAddr::new(self.local, 0))?;
        l.set_nonblocking(true)?;
        let l = TcpListener::from_std(l)?;
        let port = l.local_addr()?.port();
        self.mirror = Some(l);
        Ok(port)
    }

    fn audio(&mut self) -> std::io::Result<(u16, u16)> {
        if self.audio.is_none() {
            self.audio = Some((bind_udp(self.local)?, bind_udp(self.local)?));
        }
        let (d, c) = self.audio.as_ref().expect("just set");
        Ok((d.local_addr()?.port(), c.local_addr()?.port()))
    }
}

impl ConnPorts {
    /// Drop whatever arrives on the timing and audio ports.
    fn drain(&mut self) {
        let mut socks = Vec::new();
        socks.extend(self.timing.take());
        if let Some((d, c)) = self.audio.take() {
            socks.push(d);
            socks.push(c);
        }
        for s in socks {
            self.drains.push(tokio::spawn(async move {
                let mut b = [0u8; 2048];
                while s.recv(&mut b).await.is_ok() {}
            }));
        }
    }
}

impl Drop for ConnPorts {
    fn drop(&mut self) {
        for d in &self.drains {
            d.abort();
        }
    }
}

async fn send(
    stream: &mut TcpStream,
    r: &Response,
    protocol: &str,
    cseq: Option<&str>,
) -> std::io::Result<()> {
    stream.write_all(&r.to_bytes(protocol, cseq)).await
}

async fn connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    conn: &mut Conn,
    rx: &Receiver,
    verified: &AtomicBool,
) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let mut ports = ConnPorts {
        local: stream.local_addr()?.ip(),
        timing: None,
        mirror: None,
        audio: None,
        drains: Vec::new(),
    };
    let mut buf: Vec<u8> = Vec::new();
    // Told what the person answered to this connection's `/pair-pin-start`.
    let mut pending: Option<oneshot::Receiver<bool>> = None;
    let mut mirror_task: Option<MirrorTask> = None;
    let mut chunk = vec![0u8; 16 * 1024];
    let result = async {
        loop {
            // Serve every complete request already read.
            while let Some((req, used)) =
                rtsp::parse(&buf).map_err(|_| std::io::ErrorKind::InvalidData)?
            {
                buf.drain(..used);
                let cseq = req.header("CSeq").map(str::to_owned);
                let cseq = cseq.as_deref();
                let outcome = conn.handle(&req, &mut ports);
                verified.store(conn.is_verified(), Ordering::Relaxed);
                if let Some(t) = &rx.trace {
                    let what = match &outcome {
                        Outcome::Reply(r) => format!("{}", r.status),
                        Outcome::ReplyThenAsk(r, _) => format!("{}, asking", r.status),
                        Outcome::AskThenReply(_) => "asking first".into(),
                        Outcome::Mirror { reply, .. } => {
                            format!("{}, mirror port open", reply.status)
                        }
                        Outcome::StopMirror(r) => format!("{}, mirror stopped", r.status),
                    };
                    t(&format!(
                        "conn {} {} {} body {} -> {what}",
                        conn.id(),
                        safe_path(&req.method),
                        safe_path(&req.uri),
                        req.body.len()
                    ));
                }
                let reply = match outcome {
                    Outcome::Reply(r) => r,
                    Outcome::ReplyThenAsk(r, ask) => {
                        send(&mut stream, &r, &req.protocol, cseq).await?;
                        let ticket = ask.ticket;
                        // The gate may have moved while the reply was sent
                        // (another connection of the same device verified),
                        // and the attempt with it: then there is nothing to
                        // ask about.
                        let Some(serial) = rx.gate.attempt_undecided(ticket) else {
                            continue;
                        };
                        let (tx, decision) = oneshot::channel();
                        rx.gate.admission().ask(ask, tx);
                        // The answer goes to the gate, not to this
                        // connection: an Apple device closes it at once and
                        // sends the code on a new one. This connection, if it
                        // is still here, is only told what the answer was.
                        let (told_tx, told_rx) = oneshot::channel();
                        pending = Some(told_rx);
                        let gate = rx.gate.clone();
                        tokio::spawn(async move {
                            // No answer in time, or a dropped reply, is Deny.
                            let allowed = matches!(
                                tokio::time::timeout(ATTEMPT_LIFE, decision).await,
                                Ok(Ok(true))
                            );
                            let applied = gate.attempt_decided(ticket, serial, allowed);
                            let _ = told_tx.send(allowed);
                            if applied && allowed {
                                tokio::time::sleep(ATTEMPT_LIFE).await;
                                gate.expire_attempt(ticket, serial);
                            }
                        });
                        continue;
                    }
                    Outcome::AskThenReply(ask) => {
                        let (tx, decision) = oneshot::channel();
                        rx.gate.admission().ask(ask, tx);
                        // Wait for the human; a device that hangs up meanwhile
                        // ends it (as Deny). Bytes that arrive are kept.
                        let mut decision = decision;
                        let allowed = loop {
                            tokio::select! {
                                d = &mut decision => break d.unwrap_or(false),
                                n = stream.read(&mut chunk) => {
                                    let n = n?;
                                    if n == 0 {
                                        return Ok(());
                                    }
                                    buf.extend_from_slice(&chunk[..n]);
                                    if buf.len() > rtsp::MAX_HEAD + rtsp::MAX_BODY {
                                        return Ok(());
                                    }
                                }
                            }
                        };
                        let r = conn.decided(allowed).unwrap_or_else(Response::refused);
                        verified.store(conn.is_verified(), Ordering::Relaxed);
                        r
                    }
                    Outcome::Mirror {
                        reply,
                        stream_key,
                        stream_connection_id,
                    } => {
                        ports.drain();
                        if let Some(listener) = ports.mirror.take() {
                            if let Some(t) = mirror_task.take() {
                                stop_mirror(t, &*rx.sink);
                            }
                            let sink = rx.sink.clone();
                            let cipher = MirrorCipher::new(&stream_key, stream_connection_id);
                            mirror_task = Some(MirrorTask(tokio::spawn(run_mirror(
                                listener,
                                peer.ip(),
                                cipher,
                                sink,
                                rx.trace.clone(),
                            ))));
                        }
                        reply
                    }
                    Outcome::StopMirror(r) => {
                        if let Some(t) = mirror_task.take() {
                            stop_mirror(t, &*rx.sink);
                        }
                        r
                    }
                };
                send(&mut stream, &reply, &req.protocol, cseq).await?;
                if reply.close {
                    return Ok(());
                }
            }
            let idle = if conn.is_verified() {
                VERIFIED_IDLE
            } else {
                UNVERIFIED_IDLE
            };
            tokio::select! {
                d = async { pending.as_mut().expect("guarded").await }, if pending.is_some() => {
                    pending = None;
                    // Deny (or no answer) for a connection that had paired
                    // or was casting: the gate has ended its attempt and
                    // freed itself, so it must not carry on casting without
                    // it. Close it, which ends its cast.
                    if !d.unwrap_or(false) && conn.is_verified() {
                        return Ok(());
                    }
                }
                n = tokio::time::timeout(idle, stream.read(&mut chunk)) => {
                    let Ok(n) = n else { return Ok(()) };
                    let n = n?;
                    if n == 0 {
                        return Ok(());
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
        }
    }
    .await;
    if let Some(t) = mirror_task.take() {
        stop_mirror(t, &*rx.sink);
    }
    result
}

/// Accept the device's mirror connection (from the same address as its
/// control connection) and pass frames to the sink.
async fn run_mirror(
    listener: TcpListener,
    peer: IpAddr,
    cipher: MirrorCipher,
    sink: Arc<dyn VideoSink>,
    trace: Option<Trace>,
) {
    let say = |line: &str| {
        if let Some(t) = &trace {
            t(line);
        }
    };
    let deadline = tokio::time::Instant::now() + MIRROR_ACCEPT;
    let mut stream = loop {
        match tokio::time::timeout_at(deadline, listener.accept()).await {
            Ok(Ok((s, a))) if a.ip() == peer => break s,
            Ok(Ok(_)) => continue, // someone else: ignore
            _ => {
                say("mirror: the device never connected");
                return;
            }
        }
    };
    say("mirror: connected");
    let mut packets = 0u64;
    let mut frames = 0u64;
    let mut unreadable = 0u64;
    drop(listener);
    let _ = stream.set_nodelay(true);
    let mut ms = MirrorStream::new(cipher);
    let mut header = [0u8; HEADER_LEN];
    let mut payload = Vec::new();
    loop {
        if stream.read_exact(&mut header).await.is_err() {
            break;
        }
        let Ok(h) = Header::parse(&header) else {
            say("mirror: a header that does not parse");
            break;
        };
        packets += 1;
        payload.resize(h.payload_len, 0);
        if stream.read_exact(&mut payload).await.is_err() {
            break;
        }
        let Ok(events) = ms.packet(&h, &mut payload) else {
            say("mirror: a codec we do not take, or a bad packet");
            break;
        };
        for e in events {
            match e {
                Event::Frame { data, keyframe, .. } => {
                    frames += 1;
                    if frames == 1 {
                        say("mirror: first frame");
                    }
                    sink.frame(data, keyframe, h.ntp_nanos())
                }
                Event::Format { width, height } => sink.format(width, height),
                Event::Paused => sink.paused(),
                Event::Resumed => sink.resumed(),
                Event::Dropped => {
                    unreadable += 1;
                    if unreadable == 1 {
                        say("mirror: a frame that does not parse after decryption");
                    }
                }
            }
        }
    }
    say(&format!(
        "mirror: ended after {packets} packets, {frames} frames, {unreadable} unreadable"
    ));
    sink.ended();
}

/// Aborts the mirror task if the connection task is itself aborted (its
/// locals are dropped then, and a bare `JoinHandle` would detach the task).
struct MirrorTask(JoinHandle<()>);

impl Drop for MirrorTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Stop a mirror task; the sink hears `ended` once either way.
fn stop_mirror(t: MirrorTask, sink: &dyn VideoSink) {
    if !t.0.is_finished() {
        t.0.abort();
        sink.ended();
    }
}
