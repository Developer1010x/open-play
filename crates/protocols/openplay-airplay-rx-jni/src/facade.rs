//! Plain Rust face of the receiver for a foreign caller: a numeric handle,
//! events as text lines, frames copied into the caller's buffer.
//!
//! What the app must do, and what this never does for it:
//! - **Allow is the person's.** [`Event::Ask`] puts the prompt up; only
//!   [`Registry::decide`] answers it. Nothing here answers on a timer, and a
//!   prompt taken down ([`Event::Clear`]) is Deny.
//! - **The code is shown, never logged.** [`Event::Code`] carries it once.
//! - **Names come from the device.** They are cleaned here (no control
//!   characters, at most [`MAX_NAME`] characters) and are still the sender's
//!   choice: the prompt must say so.
//! - **Frames reach the decoder only from a keyframe on**, and
//!   [`Registry::release_at`] says when to show each one
//!   (`openplay_airplay_rx::playout`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use openplay_airplay_rx::advertise::Advertiser;
use openplay_airplay_rx::conn::Display;
use openplay_airplay_rx::gate::{Admission, Ask, Gate};
use openplay_airplay_rx::pairing::Identity;
use openplay_airplay_rx::playout::{KeyframeGate, Pacing, PacingStats, ReleaseClock};
use openplay_airplay_rx::server::{serve, Receiver, VideoSink};
use openplay_airplay_rx::txt::ServiceInfo;
use tokio::sync::oneshot;

/// AirPlay's usual control port.
pub const DEFAULT_PORT: u16 = 7000;
pub const MAX_NAME: usize = 64;
/// Frames waiting for the decoder. More means the decoder has stopped taking
/// them for seconds: the queue is dropped and the picture waits for a keyframe.
pub const MAX_QUEUED_FRAMES: usize = 180;
pub const MAX_QUEUED_BYTES: usize = 48 * 1024 * 1024;
/// Events nobody collected. The oldest are dropped; a prompt among them is
/// then Deny, since its reply is dropped with it.
pub const MAX_QUEUED_EVENTS: usize = 256;

/// Why a call failed. The numbers are part of the interface to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ErrorCode {
    /// Never issued, or already stopped.
    UnknownHandle = 1,
    /// An argument is not valid.
    BadInput = 2,
    /// The control port could not be opened.
    Bind = 3,
    /// The frame does not fit the buffer given. It is dropped and the picture
    /// waits for a keyframe.
    FrameTooLarge = 4,
    /// Rust panicked. Only the JNI layer reports this.
    Panic = 5,
}

impl ErrorCode {
    /// The code as an upper-case text name.
    pub fn name(self) -> &'static str {
        match self {
            ErrorCode::UnknownHandle => "UNKNOWN_HANDLE",
            ErrorCode::BadInput => "BAD_INPUT",
            ErrorCode::Bind => "BIND",
            ErrorCode::FrameTooLarge => "FRAME_TOO_LARGE",
            ErrorCode::Panic => "PANIC",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "openplay airplay error {} {}", *self as i32, self.name())
    }
}

impl std::error::Error for ErrorCode {}

pub type Result<T> = std::result::Result<T, ErrorCode>;

/// What the app is told. [`Event::line`] is the form that crosses JNI.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Show Allow and Deny. `remembered`: the stored name of a device that
    /// paired before; empty for a new one.
    Ask {
        ticket: u64,
        peer: String,
        remembered: String,
    },
    /// Show this code (a new device, after Allow).
    Code {
        ticket: u64,
        code: String,
    },
    /// Take down the prompt or code of this ticket.
    Clear {
        ticket: u64,
    },
    /// Store this device (hex of its 32-byte key) for [`Config::remembered`].
    Remember {
        key_hex: String,
        name: String,
    },
    CastStarted {
        name: String,
    },
    CastEnded,
    /// The picture size the sender reports; a new decoder is needed.
    Format {
        width: u32,
        height: u32,
    },
    Paused,
    Resumed,
    VideoEnded,
    /// One request and its answer, for a test log (`server::Trace`): no
    /// body, code, key, name or address.
    Trace {
        line: String,
    },
}

impl Event {
    /// One line, fields separated by tabs, free text last. No field holds a
    /// tab or a line break ([`clean_name`]).
    pub fn line(&self) -> String {
        match self {
            Event::Ask {
                ticket,
                peer,
                remembered,
            } => format!("ask\t{ticket}\t{peer}\t{remembered}"),
            Event::Code { ticket, code } => format!("code\t{ticket}\t{code}"),
            Event::Clear { ticket } => format!("clear\t{ticket}"),
            Event::Remember { key_hex, name } => format!("remember\t{key_hex}\t{name}"),
            Event::CastStarted { name } => format!("cast_started\t{name}"),
            Event::CastEnded => "cast_ended".into(),
            Event::Format { width, height } => format!("format\t{width}\t{height}"),
            Event::Paused => "paused".into(),
            Event::Resumed => "resumed".into(),
            Event::VideoEnded => "video_ended".into(),
            Event::Trace { line } => format!("trace\t{}", clean_name(line)),
        }
    }
}

/// A name a device chose, made safe to put in a line and on a screen: no
/// control characters (so no tab or line break), no bidirectional overrides,
/// at most [`MAX_NAME`] characters. Still the sender's choice.
pub fn clean_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The remembered devices as the app stores them: one `hex key<TAB>name` a line.
pub fn parse_remembered(text: &str) -> Result<Vec<([u8; 32], String)>> {
    text.lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (key, name) = l.split_once('\t').ok_or(ErrorCode::BadInput)?;
            Ok((unhex32(key).ok_or(ErrorCode::BadInput)?, clean_name(name)))
        })
        .collect()
}

/// How to start a receiver.
#[derive(Debug, Clone)]
pub struct Config {
    /// The name shown on the iPhone.
    pub name: String,
    /// The control port; if taken, any free port is used. 0: any.
    pub port: u16,
    /// The stored identity ([`Registry::identity_secret`]); `None` makes one.
    pub secret: Option<[u8; 32]>,
    pub remembered: Vec<([u8; 32], String)>,
    /// The picture offered to the device.
    pub width: u16,
    pub height: u16,
    pub max_fps: u8,
    /// The most delay added for even motion (`playout::ReleaseClock`).
    pub max_hold_ms: u32,
    /// Off in tests that must not touch the network's mDNS.
    pub advertise: bool,
    /// Report each request as [`Event::Trace`] (a debug build's test log).
    pub trace: bool,
}

struct QueuedFrame {
    data: Vec<u8>,
    keyframe: bool,
    sender_ns: u64,
}

/// What [`Registry::next_frame`] copied into the caller's buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameMeta {
    pub len: usize,
    pub keyframe: bool,
    pub sender_ns: u64,
}

#[derive(Default)]
struct Video {
    queue: VecDeque<QueuedFrame>,
    queued_bytes: usize,
    gate: KeyframeGate,
    stats: PacingStats,
}

impl Video {
    /// Drop what waits and wait for a keyframe.
    fn flush(&mut self) {
        for _ in self.queue.drain(..) {
            self.stats.dropped();
        }
        self.queued_bytes = 0;
        self.gate.reset();
    }
}

struct Shared {
    events: Mutex<VecDeque<Event>>,
    events_ready: Condvar,
    video: Mutex<Video>,
    video_ready: Condvar,
    clock: Mutex<ReleaseClock>,
    prompts: Mutex<HashMap<u64, oneshot::Sender<bool>>>,
    remembered: Mutex<HashMap<[u8; 32], String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding one of these leaves plain data; carry on.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn push(&self, event: Event) {
        let mut q = lock(&self.events);
        if q.len() >= MAX_QUEUED_EVENTS {
            if let Some(Event::Ask { ticket, .. }) = q.pop_front() {
                // Nobody will see this prompt: dropping its reply is Deny.
                lock(&self.prompts).remove(&ticket);
            }
        }
        q.push_back(event);
        self.events_ready.notify_all();
    }
}

impl Admission for Shared {
    fn ask(&self, ask: Ask, reply: oneshot::Sender<bool>) {
        lock(&self.prompts).insert(ask.ticket, reply);
        self.push(Event::Ask {
            ticket: ask.ticket,
            peer: clean_name(&ask.peer),
            remembered: ask
                .remembered_name
                .as_deref()
                .map(clean_name)
                .unwrap_or_default(),
        });
    }
    fn show_code(&self, ticket: u64, code: &str) {
        self.push(Event::Code {
            ticket,
            code: clean_name(code),
        });
    }
    fn clear(&self, ticket: u64) {
        // Dropping the reply is Deny. Called with the gate locked: nothing
        // here calls back into it.
        lock(&self.prompts).remove(&ticket);
        self.push(Event::Clear { ticket });
    }
    fn remembered(&self, device_key: &[u8; 32]) -> Option<String> {
        lock(&self.remembered).get(device_key).cloned()
    }
    fn remember(&self, device_key: &[u8; 32], name: &str) {
        let name = clean_name(name);
        lock(&self.remembered).insert(*device_key, name.clone());
        self.push(Event::Remember {
            key_hex: hex(device_key),
            name,
        });
    }
    fn cast_started(&self, _ticket: u64, name: &str) {
        self.push(Event::CastStarted {
            name: clean_name(name),
        });
    }
    fn cast_ended(&self, _ticket: u64) {
        self.push(Event::CastEnded);
    }
}

impl VideoSink for Shared {
    fn format(&self, width: f32, height: f32) {
        // Sizes come from the device: keep them to what a decoder can take.
        let clamp = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 8192.0) as u32
            } else {
                0
            }
        };
        self.push(Event::Format {
            width: clamp(width),
            height: clamp(height),
        });
    }
    fn frame(&self, annex_b: Vec<u8>, keyframe: bool, sender_ns: u64) {
        let mut v = lock(&self.video);
        v.stats.received(annex_b.len());
        if !v.gate.admit(keyframe) {
            v.stats.dropped();
            return;
        }
        if v.queue.len() >= MAX_QUEUED_FRAMES || v.queued_bytes + annex_b.len() > MAX_QUEUED_BYTES {
            v.flush();
            // This frame may itself be the keyframe to start again from.
            if !v.gate.admit(keyframe) {
                v.stats.dropped();
                return;
            }
        }
        v.queued_bytes += annex_b.len();
        v.queue.push_back(QueuedFrame {
            data: annex_b,
            keyframe,
            sender_ns,
        });
        self.video_ready.notify_all();
    }
    fn paused(&self) {
        lock(&self.clock).reset();
        self.push(Event::Paused);
    }
    fn resumed(&self) {
        self.push(Event::Resumed);
    }
    fn ended(&self) {
        lock(&self.video).flush();
        lock(&self.clock).reset();
        self.push(Event::VideoEnded);
        self.video_ready.notify_all();
    }
}

/// One running receiver.
struct Server {
    shared: Arc<Shared>,
    port: u16,
    secret: [u8; 32],
    /// Dropped on stop: the tasks, the sockets and the mDNS records go with them.
    _advertiser: Option<Advertiser>,
    _runtime: tokio::runtime::Runtime,
}

/// The running receivers, by handle. Handles are never reused.
pub struct Registry {
    next: AtomicU64,
    servers: Mutex<BTreeMap<i64, Arc<Server>>>,
}

impl Registry {
    pub const fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
            servers: Mutex::new(BTreeMap::new()),
        }
    }

    fn get(&self, handle: i64) -> Result<Arc<Server>> {
        lock(&self.servers)
            .get(&handle)
            .cloned()
            .ok_or(ErrorCode::UnknownHandle)
    }

    /// Open the control port and (if asked) announce the receiver. Nothing
    /// can cast before a person answers [`Event::Ask`].
    pub fn start(&self, cfg: Config) -> Result<i64> {
        let name = clean_name(&cfg.name);
        if name.is_empty() || cfg.width == 0 || cfg.height == 0 || cfg.max_fps == 0 {
            return Err(ErrorCode::BadInput);
        }
        let identity = cfg
            .secret
            .map_or_else(Identity::generate, Identity::from_secret);
        let mut device_id = [0u8; 6];
        device_id.copy_from_slice(&identity.public()[..6]);
        let info = ServiceInfo {
            name,
            device_id,
            pk: identity.public(),
        };
        let shared = Arc::new(Shared {
            events: Mutex::default(),
            events_ready: Condvar::new(),
            video: Mutex::default(),
            video_ready: Condvar::new(),
            clock: Mutex::new(ReleaseClock::new(u64::from(cfg.max_hold_ms) * 1_000_000)),
            prompts: Mutex::default(),
            remembered: Mutex::new(cfg.remembered.into_iter().collect()),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("openplay-airplay")
            .enable_all()
            .build()
            .map_err(|_| ErrorCode::Bind)?;
        let listener = runtime
            .block_on(async {
                match tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await {
                    Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && cfg.port != 0 => {
                        tokio::net::TcpListener::bind(("0.0.0.0", 0)).await
                    }
                    other => other,
                }
            })
            .map_err(|_| ErrorCode::Bind)?;
        let port = listener.local_addr().map_err(|_| ErrorCode::Bind)?.port();
        // Not fatal: without mDNS the receiver is simply not listed.
        let advertiser = if cfg.advertise {
            Advertiser::start(&info, port).ok()
        } else {
            None
        };
        let secret = identity.secret();
        let receiver = Receiver {
            gate: Gate::new(shared.clone()),
            identity: Arc::new(identity),
            info: Arc::new(info),
            display: Display {
                width: cfg.width,
                height: cfg.height,
                refresh_rate: cfg.max_fps,
                max_fps: cfg.max_fps,
            },
            sink: shared.clone(),
            trace: cfg.trace.then(|| {
                let shared = shared.clone();
                Arc::new(move |line: &str| shared.push(Event::Trace { line: line.into() }))
                    as openplay_airplay_rx::server::Trace
            }),
        };
        runtime.spawn(async move {
            let _ = serve(listener, receiver).await;
        });
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let handle = i64::try_from(id).map_err(|_| ErrorCode::BadInput)?;
        lock(&self.servers).insert(
            handle,
            Arc::new(Server {
                shared,
                port,
                secret,
                _advertiser: advertiser,
                _runtime: runtime,
            }),
        );
        Ok(handle)
    }

    /// Stop the receiver: every connection closes, every prompt is Deny.
    pub fn stop(&self, handle: i64) -> Result<()> {
        let server = lock(&self.servers)
            .remove(&handle)
            .ok_or(ErrorCode::UnknownHandle)?;
        lock(&server.shared.prompts).clear();
        server.shared.events_ready.notify_all();
        server.shared.video_ready.notify_all();
        // A thread still inside next_event or next_frame holds the last
        // reference; the runtime must not be dropped on a thread of its own.
        std::thread::spawn(move || drop(server));
        Ok(())
    }

    /// The control port of the receiver behind `handle`.
    pub fn port(&self, handle: i64) -> Result<u16> {
        Ok(self.get(handle)?.port)
    }

    /// The identity to store (app-private, mode 0600) and pass back in
    /// [`Config::secret`], so that remembered devices stay remembered.
    pub fn identity_secret(&self, handle: i64) -> Result<[u8; 32]> {
        Ok(self.get(handle)?.secret)
    }

    /// The next event, waiting up to `timeout`. `None`: nothing yet.
    pub fn next_event(&self, handle: i64, timeout: Duration) -> Result<Option<Event>> {
        let server = self.get(handle)?;
        let deadline = Instant::now() + timeout;
        let mut q = lock(&server.shared.events);
        loop {
            if let Some(e) = q.pop_front() {
                return Ok(Some(e));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !lock(&self.servers).contains_key(&handle) {
                return Ok(None);
            }
            q = server
                .shared
                .events_ready
                .wait_timeout(q, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The person's answer to [`Event::Ask`]. False if that prompt is gone
    /// (taken down, or answered already): an answer never applies to another.
    pub fn decide(&self, handle: i64, ticket: u64, allow: bool) -> Result<bool> {
        let server = self.get(handle)?;
        let reply = lock(&server.shared.prompts).remove(&ticket);
        Ok(match reply {
            Some(r) => r.send(allow).is_ok(),
            None => false,
        })
    }

    /// Copy the next frame for the decoder into `out`, waiting up to
    /// `timeout`. `None`: nothing yet.
    pub fn next_frame(
        &self,
        handle: i64,
        out: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<FrameMeta>> {
        let server = self.get(handle)?;
        let deadline = Instant::now() + timeout;
        let mut v = lock(&server.shared.video);
        loop {
            if let Some(f) = v.queue.pop_front() {
                v.queued_bytes -= f.data.len();
                if f.data.len() > out.len() {
                    v.stats.dropped();
                    v.flush();
                    return Err(ErrorCode::FrameTooLarge);
                }
                out[..f.data.len()].copy_from_slice(&f.data);
                return Ok(Some(FrameMeta {
                    len: f.data.len(),
                    keyframe: f.keyframe,
                    sender_ns: f.sender_ns,
                }));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !lock(&self.servers).contains_key(&handle) {
                return Ok(None);
            }
            v = server
                .shared
                .video_ready
                .wait_timeout(v, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// When to show a decoded frame stamped `sender_ns`, on the caller's
    /// monotonic clock (`System.nanoTime()`, as `MediaCodec.releaseOutputBuffer`
    /// takes it). Never before `now_ns`.
    pub fn release_at(&self, handle: i64, sender_ns: u64, now_ns: u64) -> Result<u64> {
        let server = self.get(handle)?;
        let r = lock(&server.shared.clock).release_at(sender_ns, now_ns);
        lock(&server.shared.video).stats.shown(r.at_ns, r.late);
        Ok(r.at_ns)
    }

    /// The decoder failed or was replaced: drop what waits for it and start
    /// again from a keyframe.
    pub fn decoder_reset(&self, handle: i64) -> Result<()> {
        let server = self.get(handle)?;
        lock(&server.shared.video).flush();
        lock(&server.shared.clock).reset();
        Ok(())
    }

    /// The last full second of the picture, and the hold now in force.
    pub fn stats(&self, handle: i64) -> Result<(Pacing, u64)> {
        let server = self.get(handle)?;
        let pacing = lock(&server.shared.video).stats.snapshot();
        let hold = lock(&server.shared.clock).hold_ns();
        Ok((pacing, hold))
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

static REGISTRY: Registry = Registry::new();

/// The process-wide registry behind the JNI functions.
pub fn registry() -> &'static Registry {
    &REGISTRY
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            name: "Test board".into(),
            port: 0,
            secret: None,
            remembered: Vec::new(),
            width: 1280,
            height: 720,
            max_fps: 30,
            max_hold_ms: 40,
            advertise: false,
            trace: false,
        }
    }

    fn shared(r: &Registry, handle: i64) -> Arc<Shared> {
        r.get(handle).unwrap().shared.clone()
    }

    const NOW: Duration = Duration::ZERO;

    #[test]
    fn starts_on_a_free_port_and_stops_once() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let port = r.port(h).unwrap();
        assert_ne!(port, 0);
        // The control port answers.
        std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        r.stop(h).unwrap();
        assert_eq!(r.stop(h), Err(ErrorCode::UnknownHandle));
        assert_eq!(r.port(h), Err(ErrorCode::UnknownHandle));
        assert_eq!(r.next_event(h, NOW), Err(ErrorCode::UnknownHandle));
        assert_eq!(r.decide(h, 1, true), Err(ErrorCode::UnknownHandle));
    }

    #[test]
    fn a_taken_port_falls_back_to_a_free_one() {
        let r = Registry::new();
        let a = r.start(config()).unwrap();
        let taken = r.port(a).unwrap();
        let b = r
            .start(Config {
                port: taken,
                ..config()
            })
            .unwrap();
        assert_ne!(r.port(b).unwrap(), taken);
        r.stop(a).unwrap();
        r.stop(b).unwrap();
    }

    #[test]
    fn bad_configs_are_refused() {
        let r = Registry::new();
        for cfg in [
            Config {
                name: "\t\n".into(),
                ..config()
            },
            Config {
                width: 0,
                ..config()
            },
            Config {
                height: 0,
                ..config()
            },
            Config {
                max_fps: 0,
                ..config()
            },
        ] {
            assert_eq!(r.start(cfg).err(), Some(ErrorCode::BadInput));
        }
    }

    #[test]
    fn the_identity_comes_back_and_is_kept() {
        let r = Registry::new();
        let a = r.start(config()).unwrap();
        let secret = r.identity_secret(a).unwrap();
        let b = r
            .start(Config {
                secret: Some(secret),
                ..config()
            })
            .unwrap();
        assert_eq!(r.identity_secret(b).unwrap(), secret);
        let c = r.start(config()).unwrap();
        assert_ne!(r.identity_secret(c).unwrap(), secret);
        for h in [a, b, c] {
            r.stop(h).unwrap();
        }
    }

    #[test]
    fn only_the_person_answers_and_only_the_prompt_that_is_up() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        let (tx, mut rx) = oneshot::channel();
        s.ask(
            Ask {
                ticket: 7,
                peer: "192.0.2.9".into(),
                remembered_name: None,
            },
            tx,
        );
        assert_eq!(
            r.next_event(h, NOW).unwrap(),
            Some(Event::Ask {
                ticket: 7,
                peer: "192.0.2.9".into(),
                remembered: String::new()
            })
        );
        // Nothing answers by itself, and an answer for another ticket is not taken.
        assert!(rx.try_recv().is_err());
        assert!(!r.decide(h, 8, true).unwrap());
        assert!(rx.try_recv().is_err());
        assert!(r.decide(h, 7, true).unwrap());
        assert_eq!(rx.try_recv(), Ok(true));
        // Answered once: a second answer goes nowhere.
        assert!(!r.decide(h, 7, true).unwrap());
        r.stop(h).unwrap();
    }

    #[test]
    fn a_prompt_taken_down_or_a_stopped_receiver_is_deny() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        let (tx, mut rx) = oneshot::channel();
        s.ask(
            Ask {
                ticket: 1,
                peer: "p".into(),
                remembered_name: None,
            },
            tx,
        );
        s.clear(1);
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(!r.decide(h, 1, true).unwrap());

        let (tx, mut rx) = oneshot::channel();
        s.ask(
            Ask {
                ticket: 2,
                peer: "p".into(),
                remembered_name: None,
            },
            tx,
        );
        r.stop(h).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
    }

    #[test]
    fn a_prompt_nobody_collected_is_deny_when_events_overflow() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        let (tx, mut rx) = oneshot::channel();
        s.ask(
            Ask {
                ticket: 3,
                peer: "p".into(),
                remembered_name: None,
            },
            tx,
        );
        for _ in 0..MAX_QUEUED_EVENTS {
            s.paused();
        }
        assert!(matches!(
            rx.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(!r.decide(h, 3, true).unwrap());
        r.stop(h).unwrap();
    }

    #[test]
    fn names_from_a_device_cannot_break_a_line_or_the_screen() {
        assert_eq!(clean_name("  Ana's iPhone\t\r\n"), "Ana's iPhone");
        assert_eq!(clean_name("a\u{202e}b\u{2066}c\u{0}d"), "abcd");
        assert_eq!(clean_name(&"x".repeat(500)).chars().count(), MAX_NAME);
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        s.cast_started(1, "Evil\tname\nask\t1\t\t");
        let line = r.next_event(h, NOW).unwrap().unwrap().line();
        assert_eq!(line, "cast_started\tEvilnameask1");
        s.remember(&[0xab; 32], "Phone\n");
        let line = r.next_event(h, NOW).unwrap().unwrap().line();
        assert_eq!(line, format!("remember\t{}\tPhone", "ab".repeat(32)));
        assert_eq!(s.remembered(&[0xab; 32]).as_deref(), Some("Phone"));
        r.stop(h).unwrap();
    }

    #[test]
    fn remembered_devices_round_trip_and_bad_lines_are_refused() {
        let text = format!(
            "{}\tKitchen iPad\n{}\tMac\n",
            "01".repeat(32),
            "fe".repeat(32)
        );
        let list = parse_remembered(&text).unwrap();
        assert_eq!(
            list,
            vec![([1; 32], "Kitchen iPad".into()), ([0xfe; 32], "Mac".into())]
        );
        let r = Registry::new();
        let h = r
            .start(Config {
                remembered: list,
                ..config()
            })
            .unwrap();
        assert_eq!(
            shared(&r, h).remembered(&[1; 32]).as_deref(),
            Some("Kitchen iPad")
        );
        assert_eq!(shared(&r, h).remembered(&[2; 32]), None);
        r.stop(h).unwrap();
        for bad in [
            "nokey",
            "zz\tname",
            &format!("{}\tname", "0".repeat(63)),
            &format!("{}é\tn", "0".repeat(62)),
        ] {
            assert_eq!(parse_remembered(bad), Err(ErrorCode::BadInput), "{bad}");
        }
    }

    #[test]
    fn frames_reach_the_decoder_only_from_a_keyframe_and_in_order() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        let mut buf = [0u8; 16];
        s.frame(vec![1; 4], false, 10);
        assert_eq!(r.next_frame(h, &mut buf, NOW).unwrap(), None);
        s.frame(vec![2; 5], true, 20);
        s.frame(vec![3; 6], false, 30);
        let a = r.next_frame(h, &mut buf, NOW).unwrap().unwrap();
        assert_eq!(
            (a, &buf[..5]),
            (
                FrameMeta {
                    len: 5,
                    keyframe: true,
                    sender_ns: 20
                },
                &[2u8; 5][..]
            )
        );
        let b = r.next_frame(h, &mut buf, NOW).unwrap().unwrap();
        assert_eq!(
            (b, &buf[..6]),
            (
                FrameMeta {
                    len: 6,
                    keyframe: false,
                    sender_ns: 30
                },
                &[3u8; 6][..]
            )
        );
        assert_eq!(r.stats(h).unwrap().0.dropped, 1);

        // The stream ends: what waited is gone and the next needs a keyframe.
        s.frame(vec![4; 4], false, 40);
        s.ended();
        assert_eq!(r.next_frame(h, &mut buf, NOW).unwrap(), None);
        s.frame(vec![5; 4], false, 50);
        assert_eq!(r.next_frame(h, &mut buf, NOW).unwrap(), None);

        // So does a decoder reset.
        s.frame(vec![6; 4], true, 60);
        r.decoder_reset(h).unwrap();
        s.frame(vec![7; 4], false, 70);
        assert_eq!(r.next_frame(h, &mut buf, NOW).unwrap(), None);
        r.stop(h).unwrap();
    }

    #[test]
    fn a_frame_larger_than_the_buffer_is_an_error_and_never_written() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        s.frame(vec![9; 32], true, 1);
        s.frame(vec![9; 2], false, 2);
        let mut buf = [0u8; 16];
        assert_eq!(
            r.next_frame(h, &mut buf, NOW),
            Err(ErrorCode::FrameTooLarge)
        );
        assert_eq!(buf, [0u8; 16]);
        // What followed depended on it: gone too.
        assert_eq!(r.next_frame(h, &mut buf, NOW).unwrap(), None);
        r.stop(h).unwrap();
    }

    #[test]
    fn a_stalled_decoder_cannot_fill_memory() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        s.frame(vec![0; 8], true, 1);
        for i in 0..(MAX_QUEUED_FRAMES as u64 * 3) {
            s.frame(vec![0; 8], false, 2 + i);
        }
        assert!(lock(&s.video).queue.len() <= MAX_QUEUED_FRAMES);
        // Dropped whole, so nothing is left that needs the frames thrown away.
        assert_eq!(lock(&s.video).queue.len(), 0);
        s.frame(vec![0; MAX_QUEUED_BYTES / 2 + 1], true, 1);
        s.frame(vec![0; MAX_QUEUED_BYTES / 2 + 1], false, 2);
        assert!(lock(&s.video).queued_bytes <= MAX_QUEUED_BYTES);
        r.stop(h).unwrap();
    }

    #[test]
    fn a_waiting_decoder_thread_gets_the_frame_and_is_let_go_on_stop() {
        let r: &'static Registry = Box::leak(Box::new(Registry::new()));
        let h = r.start(config()).unwrap();
        let s = shared(r, h);
        let waiter = std::thread::spawn(move || {
            let mut buf = [0u8; 8];
            r.next_frame(h, &mut buf, Duration::from_secs(5))
                .map(|m| m.map(|m| m.len))
        });
        std::thread::sleep(Duration::from_millis(50));
        s.frame(vec![1; 3], true, 1);
        assert_eq!(waiter.join().unwrap(), Ok(Some(3)));

        let waiter = std::thread::spawn(move || {
            let started = Instant::now();
            let mut buf = [0u8; 8];
            (
                r.next_frame(h, &mut buf, Duration::from_secs(5)),
                started.elapsed(),
            )
        });
        std::thread::sleep(Duration::from_millis(50));
        r.stop(h).unwrap();
        let (result, took) = waiter.join().unwrap();
        assert_eq!(result, Ok(None));
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn release_times_are_never_in_the_past_and_stats_count() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let frame = 33_333_334u64;
        for i in 0..90u64 {
            let now = 1_000_000_000 + i * frame;
            let at = r.release_at(h, 5_000_000_000_000 + i * frame, now).unwrap();
            assert!(at >= now && at <= now + 40_000_000);
        }
        let (p, hold) = r.stats(h).unwrap();
        assert_eq!(p.fps, 30);
        assert_eq!(hold, 0);
        r.stop(h).unwrap();
    }

    #[test]
    fn format_sizes_from_a_device_are_bounded() {
        let r = Registry::new();
        let h = r.start(config()).unwrap();
        let s = shared(&r, h);
        s.format(f32::NAN, -5.0);
        s.format(1e30, 1080.0);
        assert_eq!(
            r.next_event(h, NOW).unwrap(),
            Some(Event::Format {
                width: 0,
                height: 0
            })
        );
        assert_eq!(
            r.next_event(h, NOW).unwrap(),
            Some(Event::Format {
                width: 8192,
                height: 1080
            })
        );
        r.stop(h).unwrap();
    }
}
