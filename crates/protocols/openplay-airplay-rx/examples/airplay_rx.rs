//! Try the Rust AirPlay receiver with a real iPhone, before it is wired into
//! openplay-receiver. The terminal stands in for the Allow screen and shows
//! the code; the H.264 stream is written to a file.
//!
//!     cargo run -p openplay-airplay-rx --example airplay_rx -- [name] [out.h264]
//!
//! Then on the iPhone: Control Centre, Screen Mirroring, pick the name. Type
//! `y` and Enter here to Allow, then type the code shown here on the phone.
//! Play the file with `ffplay -f h264 out.h264` or
//! `gst-launch-1.0 filesrc location=out.h264 ! h264parse ! avdec_h264 ! autovideosink`.
//!
//! Remembered devices are kept in memory only, so every run asks for the
//! code again. Audio is not played.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use openplay_airplay_rx::advertise::Advertiser;
use openplay_airplay_rx::conn::Display;
use openplay_airplay_rx::gate::{Admission, Ask, Gate};
use openplay_airplay_rx::pairing::Identity;
use openplay_airplay_rx::server::{serve, Receiver, VideoSink};
use openplay_airplay_rx::txt::ServiceInfo;
use tokio::sync::oneshot;

/// The prompt that is up: its ticket and where its answer goes.
type Prompt = (u64, oneshot::Sender<bool>);

/// The terminal as the Allow screen. One thread reads stdin for the whole
/// run and hands each answer to the prompt that is up now, so a line typed
/// for one prompt can never answer a later one; a prompt that is taken down
/// (or replaced) drops its reply, which is Deny.
#[derive(Default)]
struct Terminal {
    remembered: Mutex<HashMap<[u8; 32], String>>,
    current: Arc<Mutex<Option<Prompt>>>,
}

impl Terminal {
    fn new() -> Self {
        let t = Self::default();
        let current = t.current.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match current.lock().unwrap().take() {
                    Some((_, reply)) => {
                        let _ = reply.send(line.trim().eq_ignore_ascii_case("y"));
                    }
                    None => println!(">>> (no prompt is up)"),
                }
            }
        });
        t
    }
}

impl Admission for Terminal {
    fn ask(&self, ask: Ask, reply: oneshot::Sender<bool>) {
        match &ask.remembered_name {
            Some(n) => println!(
                "\n>>> {n} (remembered) at {} wants to cast. Allow? [y/N]",
                ask.peer
            ),
            None => println!(
                "\n>>> A new device at {} wants to cast. Allow? [y/N]",
                ask.peer
            ),
        }
        let _ = std::io::stdout().flush();
        *self.current.lock().unwrap() = Some((ask.ticket, reply));
    }
    fn show_code(&self, _ticket: u64, code: &str) {
        println!(">>> Type this code on the device: {code}");
    }
    fn clear(&self, ticket: u64) {
        let mut c = self.current.lock().unwrap();
        if matches!(*c, Some((t, _)) if t == ticket) {
            *c = None;
            println!(">>> (prompt taken down)");
        }
    }
    fn remembered(&self, k: &[u8; 32]) -> Option<String> {
        self.remembered.lock().unwrap().get(k).cloned()
    }
    fn remember(&self, k: &[u8; 32], name: &str) {
        self.remembered.lock().unwrap().insert(*k, name.to_string());
    }
    fn cast_started(&self, _ticket: u64, name: &str) {
        println!(">>> Cast from {name} started");
    }
    fn cast_ended(&self, _ticket: u64) {
        println!(">>> Cast ended");
    }
}

struct FileSink {
    out: Mutex<std::fs::File>,
    frames: AtomicU64,
    bytes: AtomicU64,
    since: Mutex<Instant>,
}

impl VideoSink for FileSink {
    fn format(&self, w: f32, h: f32) {
        println!(">>> Video {w}x{h}");
    }
    fn frame(&self, d: Vec<u8>, _keyframe: bool, _sender_ns: u64) {
        let _ = self.out.lock().unwrap().write_all(&d);
        // Counts since the last report, every 5 seconds.
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(d.len() as u64, Ordering::Relaxed);
        let mut since = self.since.lock().unwrap();
        let secs = since.elapsed().as_secs_f64();
        if secs >= 5.0 {
            let frames = self.frames.swap(0, Ordering::Relaxed) as f64;
            let bits = self.bytes.swap(0, Ordering::Relaxed) as f64 * 8.0;
            println!(
                ">>> {:.1} frames/s, {:.0} kbit/s",
                frames / secs,
                bits / 1000.0 / secs
            );
            *since = Instant::now();
        }
    }
    fn paused(&self) {
        println!(">>> Paused by the device");
    }
    fn resumed(&self) {
        println!(">>> Resumed");
    }
    fn ended(&self) {
        println!(">>> Video ended");
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_else(|| "OpenPlay Rust".into());
    let path = args.next().unwrap_or_else(|| "airplay-rx.h264".into());
    let identity = Identity::generate();
    let mut device_id = [0u8; 6];
    device_id.copy_from_slice(&identity.public()[..6]);
    let info = ServiceInfo {
        name,
        device_id,
        pk: identity.public(),
    };
    let port = 7000;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    let _adv = Advertiser::start(&info, port).map_err(std::io::Error::other)?;
    println!(
        ">>> Advertising \"{}\" on port {port}; video goes to {path}",
        info.name
    );
    let rx = Receiver {
        gate: Gate::new(Arc::new(Terminal::new())),
        identity: Arc::new(identity),
        info: Arc::new(info),
        display: Display::default(),
        trace: None,
        sink: Arc::new(FileSink {
            out: Mutex::new(std::fs::File::create(&path)?),
            frames: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            since: Mutex::new(Instant::now()),
        }),
    };
    serve(listener, rx).await
}
