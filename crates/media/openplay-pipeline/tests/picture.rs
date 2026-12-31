//! What a cast looks like at the other end: where each pixel lands, what colour
//! it has, how late it is, and how the picture lives through packet loss.
//!
//! A known page of text goes through the real [`SenderPipeline`] and
//! [`ReceiverPipeline`]. Each frame carries its own number, so the receiving
//! side knows which picture it should be looking at and when it was "captured".
//! All media goes through a small UDP relay ([`Link`]) that can delay and drop
//! packets, because a loopback interface does neither.
//!
//! The numbers of each run are printed: `cargo test --test picture -- --nocapture`.
//! `measure` (ignored) prints a longer table for comparing two builds.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use openplay_pipeline::{
    video_has_nack, CaptureConfig, EncoderType, ReceiverPipeline, Role, SdpKind, SenderPipeline,
    WebRtcEvent, WebRtcPeer,
};
use tokio::sync::mpsc;

/// Side of one square of the frame number, and how many bits it has.
const CELL: u32 = 16;
const BITS: u32 = 16;
/// Below this a picture is not the one sent: smeared, or another one.
const BROKEN_DB: f64 = 18.0;

/// The picture: lines of glyph-like marks in a few colours on white, scrolling
/// slowly, with the frame number as black and white squares at the top left.
#[derive(Clone, Copy)]
struct Page {
    width: u32,
    height: u32,
    /// Pixels moved up per frame.
    scroll: u32,
}

impl Page {
    fn pixel(&self, frame: u32, x: u32, y: u32) -> [u8; 3] {
        if y < CELL && x < CELL * BITS {
            let on = frame >> (x / CELL) & 1 == 1;
            return if on { [255; 3] } else { [0; 3] };
        }
        let y = y + frame * self.scroll;
        let (line, row) = (y / 18, y % 18);
        let (column, col) = (x / 9, x % 9);
        if !(4..14).contains(&row) || col > 6 {
            return [255; 3];
        }
        // One pseudo-random bit pattern for each letter position.
        let seed = (line * 7919 + column).wrapping_mul(2_654_435_761) >> 7;
        if seed.is_multiple_of(6) {
            return [255; 3]; // a space
        }
        let stroke = seed >> ((row / 2 * 3 + col / 2) % 17) & 1 == 1;
        if !stroke {
            return [255; 3];
        }
        match line % 5 {
            0 => [200, 30, 30],
            1 => [20, 90, 200],
            _ => [30, 30, 30],
        }
    }

    fn bgrx(&self, frame: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((self.width * self.height * 4) as usize);
        for y in 0..self.height {
            for x in 0..self.width {
                let [r, g, b] = self.pixel(frame, x, y);
                out.extend_from_slice(&[b, g, r, 255]);
            }
        }
        out
    }

    /// Reads the number back from a received picture.
    fn number(rgba: &[u8], width: u32) -> u32 {
        (0..BITS)
            .filter(|bit| {
                let (x, y) = (bit * CELL + CELL / 2, CELL / 2);
                rgba[((y * width + x) * 4) as usize] > 127
            })
            .fold(0, |n, bit| n | 1 << bit)
    }
}

/// What the network between the two ends does.
#[derive(Clone, Copy, Default)]
struct Link {
    /// One-way delay.
    delay: Duration,
    /// Of every 1000 media packets towards the receiver, how many are lost.
    loss_per_mille: u64,
    /// Packets lost in one go each time.
    burst: u64,
    /// Capacity towards the receiver in kbps; 0 is unlimited. Packets that
    /// would wait longer than 300 ms are lost, as in a Wi-Fi router.
    kbps: u64,
    /// Stretches with nothing getting through, as (start, length) in ms from
    /// when the losses begin. Longer than the jitter buffer waits, so resending
    /// cannot repair them.
    outages: &'static [(u64, u64)],
}

/// A UDP relay standing in for one direction's far end. Returns the port.
///
/// `to` is where packets go, once known; they leave from `from`, so that the
/// other end sees them coming from the address it was told about.
fn relay(
    inbound: UdpSocket,
    from: UdpSocket,
    to: Arc<Mutex<Option<SocketAddr>>>,
    link: Link,
    lossy: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
    inbound
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    std::thread::spawn(move || {
        while let Ok((at, packet)) = rx.recv() {
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let to = *to.lock().unwrap();
            if let Some(to) = to {
                let _ = from.send_to(&packet, to);
            }
        }
    });
    std::thread::spawn(move || {
        let mut buffer = [0u8; 2048];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut losing = 0;
        let mut free_at = Instant::now();
        let mut lossy_since = None;
        while !stop.load(Ordering::Relaxed) {
            let Ok((size, _)) = inbound.recv_from(&mut buffer) else {
                continue;
            };
            let now = Instant::now();
            if lossy.load(Ordering::Relaxed) {
                let since = now - *lossy_since.get_or_insert(now);
                let ms = since.as_millis() as u64;
                if link
                    .outages
                    .iter()
                    .any(|(start, length)| (*start..start + length).contains(&ms))
                {
                    continue;
                }
            }
            if lossy.load(Ordering::Relaxed) && link.loss_per_mille > 0 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let burst = link.burst.max(1);
                if losing == 0 && seed % (1000 * burst) < link.loss_per_mille {
                    losing = burst;
                }
                if losing > 0 {
                    losing -= 1;
                    continue;
                }
            }
            if link.kbps > 0 && lossy.load(Ordering::Relaxed) {
                free_at = free_at.max(now);
                if free_at - now > Duration::from_millis(300) {
                    continue;
                }
                free_at += Duration::from_micros(size as u64 * 8 * 1000 / link.kbps);
            } else {
                free_at = now;
            }
            let _ = tx.send((free_at + link.delay, buffer[..size].to_vec()));
        }
    });
}

/// The newest frame: its number, width, height and RGBA bytes.
type LastFrame = (u32, u32, u32, Vec<u8>);

/// One received frame, reduced to what the tests ask.
struct Seen {
    latency: Duration,
    at: Duration,
    psnr: f64,
}

struct Outcome {
    seen: Vec<Seen>,
    size: (u32, u32),
    last: Vec<u8>,
    last_number: u32,
    offer: String,
    answer: String,
    video_bytes: u64,
    seconds: f64,
    /// Keyframes the sender's encoder made while recording.
    keyframes: u64,
    /// Their timestamps.
    keyframe_pts: Vec<gst::ClockTime>,
    /// `latency` of each of the receiver's jitter buffers, in ms.
    jitter_latencies: Vec<u32>,
    /// `bandwidth` of each of the receiver's RTP sessions.
    session_bandwidths: Vec<f64>,
    /// Packets the receiver's jitter buffers got again, and lost for good.
    repaired: u64,
    lost: u64,
}

impl Outcome {
    /// Frames that show the picture sent. The number in a broken one may be
    /// wrong, so nothing else can be said about it.
    fn intact(&self) -> impl Iterator<Item = &Seen> {
        self.seen.iter().filter(|s| s.psnr >= BROKEN_DB)
    }

    fn latency_ms(&self, percentile: usize) -> f64 {
        let mut all: Vec<_> = self.intact().map(|s| s.latency).collect();
        all.sort();
        if all.is_empty() {
            return f64::INFINITY;
        }
        all[(all.len() * percentile / 100).min(all.len() - 1)].as_secs_f64() * 1000.0
    }

    fn mean_psnr(&self) -> f64 {
        self.intact().map(|s| s.psnr).sum::<f64>() / self.intact().count() as f64
    }

    /// Good pictures a second.
    fn fps(&self) -> f64 {
        self.intact().count() as f64 / self.seconds
    }

    /// Longest time with no new good picture, from start to end of the run.
    fn longest_gap_ms(&self) -> f64 {
        let mut at: Vec<f64> = self.intact().map(|s| s.at.as_secs_f64()).collect();
        at.insert(0, 0.0);
        at.push(self.seconds);
        at.windows(2)
            .map(|w| (w[1] - w[0]) * 1000.0)
            .fold(0.0, f64::max)
    }

    fn print(&self, name: &str) {
        eprintln!(
            "{name:<44} {:>4.1} good fps, {:>3} broken  latency p50 {:>4.0} p95 {:>4.0} max {:>4.0} ms  \
             longest freeze {:>4.0} ms  {:>4.1} dB  {:>5.0} kbps",
            self.fps(),
            self.seen.len() - self.intact().count(),
            self.latency_ms(50),
            self.latency_ms(95),
            self.latency_ms(100),
            self.longest_gap_ms(),
            self.mean_psnr(),
            self.video_bytes as f64 * 8.0 / 1000.0 / self.seconds,
        );
    }
}

fn capture_config(page: Page, fps: u32) -> CaptureConfig {
    #[cfg(target_os = "linux")]
    let config = CaptureConfig::new(0, 0, page.width, page.height, fps);
    #[cfg(not(target_os = "linux"))]
    let config = CaptureConfig::new(page.width, page.height, fps);
    config
}

struct Run {
    page: Page,
    encoder: EncoderType,
    kbps: u32,
    capture_fps: u32,
    link: Link,
    seconds: u64,
    ends: Ends,
}

/// Which side behaves as a build from before NACK and keyframe requests,
/// and whether sound goes along.
#[derive(Clone, Copy, Default)]
struct Ends {
    /// No NACK offered, and every keyframe request answered (no spacing).
    old_sender: bool,
    /// No NACK answered, and no keyframe ever asked for.
    old_receiver: bool,
    audio: bool,
}

/// The casts in this file each take a few cores for seconds. One at a time,
/// so that a 2-core CI runner does not starve them into failing.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Points an ICE candidate at `port`. `None` for one we do not relay.
fn through(candidate: &str, port: u16) -> Option<(String, SocketAddr)> {
    let mut parts: Vec<String> = candidate.split(' ').map(str::to_string).collect();
    if !parts.get(2)?.eq_ignore_ascii_case("udp") {
        return None;
    }
    let real = SocketAddr::new(parts[4].parse().ok()?, parts[5].parse().ok()?);
    if !real.is_ipv4() {
        return None;
    }
    parts[5] = port.to_string();
    Some((parts.join(" "), real))
}

fn without_candidates(sdp: &str) -> String {
    sdp.lines()
        .filter(|l| !l.starts_with("a=candidate"))
        .map(|l| format!("{l}\r\n"))
        .collect()
}

async fn cast(run: Run) -> Outcome {
    gst::init().unwrap();
    let Run {
        page,
        encoder,
        kbps,
        capture_fps,
        link,
        seconds,
        ends,
    } = run;
    let _turn = ONE_AT_A_TIME.lock().await;
    let sent: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let last: Arc<Mutex<LastFrame>> = Arc::default();
    let recording: Arc<Mutex<Option<Instant>>> = Arc::default();
    let first_frame = Arc::new(AtomicU64::new(0));

    // Pictures are made before the cast, so drawing them costs it no time.
    let pictures: Vec<gst::Buffer> = (0..if page.scroll == 0 { 1 } else { 64 })
        .map(|n| gst::Buffer::from_slice(page.bgrx(n)))
        .collect();

    let receiver = {
        let (sent, seen, last) = (sent.clone(), seen.clone(), last.clone());
        let (recording, first_frame) = (recording.clone(), first_frame.clone());
        ReceiverPipeline::with_frame_handler(Arc::new(move |frame| {
            let now = Instant::now();
            first_frame.fetch_add(1, Ordering::Relaxed);
            let number = Page::number(&frame.rgba, frame.width);
            if let Some(started) = *recording.lock().unwrap() {
                let sent_at = sent.lock().unwrap().get(number as usize).copied();
                if let Some(sent_at) = sent_at {
                    seen.lock().unwrap().push(Seen {
                        latency: now - sent_at,
                        at: now - started,
                        psnr: page.psnr_of_shown(number, &frame.rgba, frame.width, frame.height),
                    });
                }
            }
            *last.lock().unwrap() = (number, frame.width, frame.height, frame.rgba);
        }))
        .unwrap()
    };

    if ends.old_receiver {
        // Registered after the pipeline's own handler, so this one wins.
        receiver
            .webrtcbin()
            .connect("on-new-transceiver", false, |values| {
                let transceiver = values[1]
                    .get::<gstreamer_webrtc::WebRTCRTPTransceiver>()
                    .unwrap();
                transceiver.set_property("do-nack", false);
                None
            });
        receiver
            .pipeline()
            .connect_deep_element_added(|_, _, element| {
                if element
                    .factory()
                    .is_some_and(|f| f.name() == "rtph264depay")
                {
                    element.set_property("request-keyframe", false);
                }
            });
    }

    let source = gst_app::AppSrc::builder()
        .caps(
            &gst::Caps::builder("video/x-raw")
                .field("format", "BGRx")
                .field("width", page.width as i32)
                .field("height", page.height as i32)
                .field("framerate", gst::Fraction::new(0, 1))
                .field("max-framerate", gst::Fraction::new(capture_fps as i32, 1))
                .build(),
        )
        .format(gst::Format::Time)
        .is_live(true)
        .do_timestamp(true)
        .build();
    let sender = SenderPipeline::with_source(
        source.clone().upcast(),
        &capture_config(page, 30),
        encoder,
        kbps,
    )
    .unwrap();
    if ends.audio {
        let tone = gst::ElementFactory::make("audiotestsrc")
            .property("is-live", true)
            .property("volume", 0.0f64)
            .build()
            .unwrap();
        sender.add_audio(tone).unwrap();
    }
    let encoder_element = sender
        .pipeline()
        .iterate_elements()
        .into_iter()
        .flatten()
        .find(|e| {
            e.factory()
                .is_some_and(|f| f.name() == encoder.factory_name())
        })
        .unwrap();
    if ends.old_sender {
        let video = sender.webrtcbin().static_pad("sink_0").unwrap();
        video
            .property::<gstreamer_webrtc::WebRTCRTPTransceiver>("transceiver")
            .set_property("do-nack", false);
        encoder_element.set_property("min-force-key-unit-interval", 0u64);
    }
    // Keyframes the encoder made while recording.
    let keyframes = Arc::new(AtomicU64::new(0));
    let keyframe_pts: Arc<Mutex<Vec<gst::ClockTime>>> = Arc::default();
    {
        let (keyframes, recording) = (keyframes.clone(), recording.clone());
        let keyframe_pts = keyframe_pts.clone();
        encoder_element.static_pad("src").unwrap().add_probe(
            gst::PadProbeType::BUFFER,
            move |_, info| {
                if let Some(gst::PadProbeData::Buffer(buffer)) = &info.data {
                    if !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT)
                        && recording.lock().unwrap().is_some()
                    {
                        keyframes.fetch_add(1, Ordering::Relaxed);
                        keyframe_pts.lock().unwrap().extend(buffer.pts());
                    }
                }
                gst::PadProbeReturn::Ok
            },
        );
    }

    let stop = Arc::new(AtomicBool::new(false));
    let lossy = Arc::new(AtomicBool::new(false));
    let socket = || UdpSocket::bind("0.0.0.0:0").unwrap();
    // The receiver sends to `near`, and gets everything from there. Likewise
    // the sender and `far`.
    let (near, far) = (socket(), socket());
    let (near_port, far_port) = (
        near.local_addr().unwrap().port(),
        far.local_addr().unwrap().port(),
    );
    let (sender_at, receiver_at) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
    relay(
        far.try_clone().unwrap(),
        near.try_clone().unwrap(),
        receiver_at.clone(),
        link,
        lossy.clone(),
        stop.clone(),
    );
    let back = Link {
        delay: link.delay,
        ..Link::default()
    };
    relay(
        near,
        far,
        sender_at.clone(),
        back,
        lossy.clone(),
        stop.clone(),
    );

    let (rx_tx, mut rx_events) = mpsc::unbounded_channel();
    let (tx_tx, mut tx_events) = mpsc::unbounded_channel();
    let receiver_peer = WebRtcPeer::new(receiver.webrtcbin(), Role::Answerer, rx_tx);
    let sender_peer = WebRtcPeer::new(sender.webrtcbin(), Role::Offerer, tx_tx);
    receiver.start().unwrap();
    sender.start().unwrap();

    let feeding = {
        let (sent, stop) = (sent.clone(), stop.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            for n in 0u32.. {
                let due = started + Duration::from_secs(1) * n / capture_fps;
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                if stop.load(Ordering::Relaxed) || n >= 1 << BITS {
                    break;
                }
                let picture = page.numbered(&pictures, n);
                sent.lock().unwrap().push(Instant::now());
                if source.push_buffer(picture).is_err() {
                    break;
                }
            }
        })
    };

    let (mut offer, mut answer) = (String::new(), String::new());
    let (mut media_at, mut before) = (None, 0);
    let deadline = Instant::now() + Duration::from_secs(20 + seconds);
    loop {
        assert!(Instant::now() < deadline, "no media in time");
        if media_at.is_none() && first_frame.load(Ordering::Relaxed) > 15 {
            media_at = Some(Instant::now());
            before = receiver.counters().video_bytes();
            *recording.lock().unwrap() = media_at;
            lossy.store(true, Ordering::Relaxed);
        }
        if media_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(seconds)) {
            break;
        }
        tokio::select! {
            Some(event) = tx_events.recv() => match event {
                WebRtcEvent::LocalDescription { sdp, .. } => {
                    receiver_peer.set_remote_description(SdpKind::Offer, &without_candidates(&sdp)).unwrap();
                    offer = sdp;
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    let mut at = sender_at.lock().unwrap();
                    if let (None, Some((relayed, real))) = (*at, through(&candidate, near_port)) {
                        *at = Some(real);
                        receiver_peer.add_ice_candidate(sdp_mline_index, &relayed);
                    }
                }
                // As the sender app does.
                WebRtcEvent::Connected => sender.request_keyframe(),
                WebRtcEvent::Failed(why) => panic!("sender: {why}"),
                _ => {}
            },
            Some(event) = rx_events.recv() => match event {
                WebRtcEvent::LocalDescription { sdp, .. } => {
                    sender_peer.set_remote_description(SdpKind::Answer, &without_candidates(&sdp)).unwrap();
                    // As the sender app does.
                    sender.receiver_repairs_losses(&sdp);
                    answer = sdp;
                }
                WebRtcEvent::IceCandidate { sdp_mline_index, candidate } => {
                    let mut at = receiver_at.lock().unwrap();
                    if let (None, Some((relayed, real))) = (*at, through(&candidate, far_port)) {
                        *at = Some(real);
                        sender_peer.add_ice_candidate(sdp_mline_index, &relayed);
                    }
                }
                WebRtcEvent::Failed(why) => panic!("receiver: {why}"),
                _ => {}
            },
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }
    }
    *recording.lock().unwrap() = None;
    let video_bytes = receiver.counters().video_bytes() - before;
    stop.store(true, Ordering::Relaxed);
    feeding.join().unwrap();
    // Read back from the real elements what the receiver set.
    let receiver_bin = receiver.webrtcbin().downcast_ref::<gst::Bin>().unwrap();
    let jitter_buffers: Vec<gst::Element> = receiver_bin
        .iterate_all_by_element_factory_name("rtpjitterbuffer")
        .into_iter()
        .flatten()
        .collect();
    let jitter_latencies = jitter_buffers
        .iter()
        .map(|b| b.property::<u32>("latency"))
        .collect();
    let (mut repaired, mut lost) = (0, 0);
    for buffer in &jitter_buffers {
        let stats = buffer.property::<gst::Structure>("stats");
        repaired += stats.get::<u64>("rtx-success-count").unwrap_or(0);
        lost += stats.get::<u64>("num-lost").unwrap_or(0);
    }
    let session_bandwidths = receiver_bin
        .iterate_all_by_element_factory_name("rtpsession")
        .into_iter()
        .flatten()
        .map(|s| s.property::<f64>("bandwidth"))
        .collect();
    sender.stop().unwrap();
    receiver.stop().unwrap();
    let (last_number, width, height, last) = std::mem::take(&mut *last.lock().unwrap());
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    let keyframe_pts = std::mem::take(&mut *keyframe_pts.lock().unwrap());
    assert!(!seen.is_empty(), "no frame arrived");
    Outcome {
        seen,
        size: (width, height),
        last,
        last_number,
        offer,
        answer,
        video_bytes,
        seconds: seconds as f64,
        keyframes: keyframes.load(Ordering::Relaxed),
        keyframe_pts,
        jitter_latencies,
        session_bandwidths,
        repaired,
        lost,
    }
}

impl Page {
    /// The picture for frame `n`: one of the ready-made ones with its number.
    fn numbered(&self, pictures: &[gst::Buffer], n: u32) -> gst::Buffer {
        let mut picture = pictures[shown(n, pictures.len() as u32) as usize]
            .copy_deep()
            .unwrap();
        {
            let picture = picture.get_mut().unwrap();
            let mut map = picture.map_writable().unwrap();
            for y in 0..CELL {
                let row = (y * self.width * 4) as usize;
                for x in 0..CELL * BITS {
                    let at = row + (x * 4) as usize;
                    let on = if n >> (x / CELL) & 1 == 1 { 255 } else { 0 };
                    map[at..at + 3].fill(on);
                }
            }
        }
        picture
    }

    /// [`Page::psnr`] for frames made by [`Page::numbered`], sampled so that it
    /// can run on every frame.
    fn psnr_of_shown(&self, number: u32, rgba: &[u8], width: u32, height: u32) -> f64 {
        if (width, height) != (self.width, self.height) {
            return 0.0;
        }
        // Leave the number out: it is what told us the frame.
        let skip = (CELL * self.width) as usize;
        let body = Page {
            height: self.height,
            ..*self
        };
        let picture = if self.scroll == 0 {
            0
        } else {
            shown(number, 64)
        };
        let (mut sum, mut count) = (0f64, 0f64);
        for i in (skip..(width * height) as usize).step_by(211) {
            let want = body.pixel(picture, i as u32 % width, i as u32 / width);
            for (want, got) in want.iter().zip(&rgba[i * 4..]) {
                sum += (f64::from(*want) - f64::from(*got)).powi(2);
                count += 1.0;
            }
        }
        10.0 * (255.0 * 255.0 / (sum / count).max(1e-9)).log10()
    }
}

/// Which of `count` pictures frame `n` shows: down the page and back up, so
/// that there is no jump (a scene cut) in the middle of a run.
fn shown(n: u32, count: u32) -> u32 {
    if count < 2 {
        return 0;
    }
    let step = n % (2 * count - 2);
    if step < count {
        step
    } else {
        2 * count - 2 - step
    }
}

/// How far a received picture is from where it should be: the shift (x, y)
/// that matches it best, within 3 pixels, and the mean signed error of each
/// colour channel over the white page and over the black number squares. A
/// full/limited range or BT.601/709 mix-up shows as an error of 10 or more.
fn alignment(page: Page, number: u32, rgba: &[u8], width: u32) -> ((i32, i32), [f64; 3], [f64; 3]) {
    let want = |x: i32, y: i32| {
        let (x, y) = (x as u32, y as u32);
        let frame = if y < CELL && x < CELL * BITS {
            number
        } else {
            shown(number, 64)
        };
        page.pixel(frame, x, y)
    };
    let got = |x: i32, y: i32| {
        let at = ((y as u32 * width + x as u32) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2]]
    };
    let (w, h) = (page.width as i32, page.height as i32);
    let mut best = ((0, 0), f64::MAX);
    for dy in -3..=3 {
        for dx in -3..=3 {
            let mut sum = 0.0;
            for y in (8..h - 8).step_by(7) {
                for x in (8..w - 8).step_by(5) {
                    let (a, b) = (want(x, y), got(x + dx, y + dy));
                    sum += (0..3)
                        .map(|c| (f64::from(a[c]) - f64::from(b[c])).abs())
                        .sum::<f64>();
                }
            }
            if sum < best.1 {
                best = ((dx, dy), sum);
            }
        }
    }
    // Pixels well inside a flat area, so blur at edges does not count.
    let flat = |x: i32, y: i32, colour: [u8; 3]| {
        (-2..=2).all(|d| want(x + d, y) == colour && want(x, y + d) == colour)
    };
    let mean_error = |colour: [u8; 3]| {
        let (mut sum, mut n) = ([0.0; 3], 0.0);
        for y in (2..h - 2).step_by(3) {
            for x in (2..w - 2).step_by(3) {
                if flat(x, y, colour) {
                    let g = got(x, y);
                    for c in 0..3 {
                        sum[c] += f64::from(g[c]) - f64::from(colour[c]);
                    }
                    n += 1.0;
                }
            }
        }
        sum.map(|s| if n > 0.0 { s / n } else { 0.0 })
    };
    (best.0, mean_error([255; 3]), mean_error([0; 3]))
}

/// A still page of text, sent over a clean link. Each size must arrive
/// whole, unshifted, the right size and in the right colours.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_picture_arrives_where_and_as_it_was_sent() {
    gst::init().unwrap();
    // 900 and 768 are not multiples of 16, so the encoder pads them and the
    // decoder must crop. 641x479 is odd, which 4:2:0 cannot carry.
    for (width, height) in [(1440, 900), (1366, 768), (641, 479)] {
        let page = Page {
            width,
            height,
            scroll: 0,
        };
        let out = cast(Run {
            page,
            encoder: EncoderType::X264,
            kbps: 6000,
            capture_fps: 30,
            link: Link::default(),
            seconds: 3,
            ends: Ends::default(),
        })
        .await;
        let (w, h) = out.size;
        let arrived = Page {
            width: w,
            height: h,
            ..page
        };
        let ((dx, dy), white, black) = alignment(arrived, out.last_number, &out.last, w);
        let psnr = arrived.psnr_of_shown(out.last_number, &out.last, w, h);
        eprintln!(
            "{width}x{height}: arrived {w}x{h}, shifted ({dx}, {dy}), {psnr:.1} dB, \
             white off by {white:.1?}, black off by {black:.1?}"
        );
        assert_eq!((w % 2, h % 2), (0, 0), "an odd size reached the encoder");
        assert!(width - w <= 1 && height - h <= 1, "{w}x{h}");
        assert_eq!((dx, dy), (0, 0), "the picture moved");
        // `videoconvert` alone turns white into (253, 253, 252): its 8-bit
        // maths gives U = 127 for white. A range or matrix mix-up between
        // the two ends would be off by 16 or more.
        for error in white.iter().chain(&black) {
            assert!(error.abs() < 6.0, "colours shifted: {white:?} {black:?}");
        }
        assert!(psnr > 24.0, "{psnr:.1} dB");
        // Lost packets are asked for again, and the sender keeps them.
        assert!(
            out.answer.contains("a=rtcp-fb:96 nack\r\n"),
            "{}",
            out.answer
        );
        assert!(out.answer.contains("rtx/90000"), "{}", out.answer);
    }
}

/// One packet in a hundred lost, as on the 2.4 GHz Wi-Fi of 18 Dec 2026.
/// Before NACK and keyframe requests this froze the picture for 4.2 s and
/// showed 5 good frames a second; lost packets are now sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_little_loss_neither_freezes_nor_breaks_the_picture() {
    let out = cast(Run {
        page: Page {
            width: 1280,
            height: 720,
            scroll: 2,
        },
        encoder: EncoderType::X264,
        kbps: 4000,
        capture_fps: 30,
        link: Link {
            delay: Duration::from_millis(10),
            loss_per_mille: 10,
            burst: 1,
            kbps: 0,
            outages: &[],
        },
        seconds: 4,
        ends: Ends::default(),
    })
    .await;
    out.print("1 % loss, 20 ms round trip");
    // What the receiver set, read back from the real elements: the video
    // jitter buffer waits 200 ms for a resent packet, audio would keep 100,
    // and every RTP session may report quickly.
    assert!(
        out.jitter_latencies.contains(&200),
        "{:?}",
        out.jitter_latencies
    );
    assert!(
        !out.session_bandwidths.is_empty()
            && out.session_bandwidths.iter().all(|b| *b == 2_000_000.0),
        "{:?}",
        out.session_bandwidths
    );
    // Lost packets were sent again. Without NACK the picture can still look
    // fine here, with a keyframe for every loss, so this is checked directly.
    eprintln!("repaired {}, lost for good {}", out.repaired, out.lost);
    assert!(out.repaired > 0, "no packet was sent again");
    assert!(
        out.lost <= out.repaired,
        "{} lost, {} repaired",
        out.lost,
        out.repaired
    );
    // Generous, for a busy CI machine; a clean run is near 30 and 100 ms.
    assert!(out.fps() > 20.0, "{:.1} good frames a second", out.fps());
    assert!(
        out.longest_gap_ms() < 1000.0,
        "froze for {:.0} ms",
        out.longest_gap_ms()
    );
}

fn quick(page: Page, link: Link, seconds: u64, ends: Ends) -> Run {
    Run {
        page,
        encoder: EncoderType::X264,
        kbps: 4000,
        capture_fps: 30,
        link,
        seconds,
        ends,
    }
}

const SMALL: Page = Page {
    width: 1280,
    height: 720,
    scroll: 2,
};

/// A receiver that repairs losses gets a keyframe every 3 s; one from before
/// NACK (which never asks for one) keeps getting one a second, so a loss
/// breaks its picture for a second at most, as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keyframes_come_as_often_as_the_receiver_needs() {
    let new = cast(quick(SMALL, Link::default(), 5, Ends::default())).await;
    let old = Ends {
        old_receiver: true,
        ..Ends::default()
    };
    let old = cast(quick(SMALL, Link::default(), 5, old)).await;
    eprintln!(
        "keyframes in 5 s: new receiver {}, old receiver {}",
        new.keyframes, old.keyframes
    );
    assert!(video_has_nack(&new.answer) && !video_has_nack(&old.answer));
    assert!(new.keyframes <= 2, "{}", new.keyframes);
    assert!(old.keyframes >= 4, "{}", old.keyframes);
}

/// A sender from before NACK answers every keyframe request with a keyframe.
/// Each lost packet is then a request, and keyframes are the largest frames
/// there are, so the receiver spaces its requests to one a second.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_sender_is_not_flooded_with_keyframe_requests() {
    let link = Link {
        delay: Duration::from_millis(10),
        loss_per_mille: 30,
        burst: 1,
        kbps: 0,
        outages: &[],
    };
    let old = Ends {
        old_sender: true,
        ..Ends::default()
    };
    let out = cast(quick(SMALL, link, 5, old)).await;
    out.print("old sender, 3 % loss");
    eprintln!("keyframes in 5 s: {}", out.keyframes);
    assert!(!video_has_nack(&out.offer) && !video_has_nack(&out.answer));
    // One a second forced (the receiver cannot repair), at most one a second
    // asked for, one at the start and one of slack: 12. Seen: 8 to 10, and 59
    // with the requests not spaced.
    assert!(out.keyframes <= 12, "{}", out.keyframes);
}

/// With NACK agreed, losses that resending cannot repair (an outage longer
/// than the jitter buffer waits) are repaired by keyframes: asked for no sooner
/// than 300 ms apart by the receiver, and made no sooner than 300 ms apart by
/// the sender, yet soon enough that the picture never stays broken for long.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unrepaired_losses_get_keyframes_spaced_300_ms() {
    // Two pairs of losses, each 200 ms apart: the second of a pair comes
    // while the keyframe for the first is on its way.
    let link = Link {
        delay: Duration::from_millis(10),
        outages: &[(1000, 250), (1450, 250), (3000, 250), (3450, 250)],
        ..Link::default()
    };
    let out = cast(quick(SMALL, link, 5, Ends::default())).await;
    out.print("two pairs of outages");
    let gaps: Vec<u64> = out
        .keyframe_pts
        .windows(2)
        .map(|w| (w[1] - w[0]).mseconds())
        .collect();
    eprintln!(
        "keyframes in 5 s: {}, ms apart {gaps:?}, repaired {}, lost for good {}",
        out.keyframes, out.repaired, out.lost
    );
    assert!(video_has_nack(&out.offer) && video_has_nack(&out.answer));
    assert!(out.lost > 0, "every loss was resent: nothing to check");
    // More than the one every 3 s: the losses were asked about.
    assert!(out.keyframes >= 3, "{}", out.keyframes);
    // One frame of slack (33 ms) for where the interval falls.
    assert!(gaps.iter().all(|g| *g >= 300 - 34), "{gaps:?}");
    assert!(
        out.longest_gap_ms() < 1500.0,
        "froze for {:.0} ms",
        out.longest_gap_ms()
    );
}

/// Payload types of each `m=` section of `sdp`.
fn payload_types(sdp: &str) -> Vec<Vec<String>> {
    sdp.lines()
        .filter(|l| l.starts_with("m="))
        .map(|l| l.split_whitespace().skip(3).map(str::to_string).collect())
        .collect()
}

/// Video with sound through the real pipelines: resending (RTX) takes a
/// payload type of its own, never Opus's 97; the answer has NACK only when
/// the offer did; and both stay far below what signaling carries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sound_and_resending_share_no_payload_type() {
    let page = Page {
        width: 640,
        height: 360,
        scroll: 0,
    };
    for old_sender in [false, true] {
        let ends = Ends {
            old_sender,
            audio: true,
            ..Ends::default()
        };
        let out = cast(quick(page, Link::default(), 2, ends)).await;
        for sdp in [&out.offer, &out.answer] {
            let sections = payload_types(sdp);
            assert_eq!(sections.len(), 2, "{sdp}");
            let all: Vec<&String> = sections.iter().flatten().collect();
            let mut unique = all.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(
                all.len(),
                unique.len(),
                "a payload type is used twice: {sections:?}"
            );
            assert!(
                sdp.len() < openplay_protocol::MAX_SDP_BYTES / 4,
                "{}",
                sdp.len()
            );
        }
        eprintln!(
            "old sender {old_sender}: offer {} bytes, answer {} bytes, payload types {:?} / {:?}",
            out.offer.len(),
            out.answer.len(),
            payload_types(&out.offer),
            payload_types(&out.answer)
        );
        assert_eq!(video_has_nack(&out.offer), !old_sender);
        assert_eq!(video_has_nack(&out.answer), video_has_nack(&out.offer));
        // NACK is for the picture only (see `SenderPipeline::with_source`).
        let audio = out.answer.split("m=audio").nth(1).unwrap_or_default();
        assert!(!audio.contains(" nack\r\n"), "{audio}");
    }
}

/// Longer runs, printed as a table. Compare two builds with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, not a check"]
async fn measure() {
    // `MEASURE_SIZE=3420x2224` for another size than 1440x900.
    let size = std::env::var("MEASURE_SIZE").ok();
    let size = size.as_deref().and_then(|s| s.split_once('x'));
    let (width, height) = size
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .unwrap_or((1440, 900));
    let page = Page {
        width,
        height,
        scroll: 2,
    };
    let ms = Duration::from_millis;
    let links = [
        ("clean", Link::default()),
        (
            "5 ms",
            Link {
                delay: ms(3),
                ..Link::default()
            },
        ),
        (
            "loss 1 %, rtt 20",
            Link {
                delay: ms(10),
                loss_per_mille: 10,
                burst: 1,
                kbps: 0,
                outages: &[],
            },
        ),
        (
            "loss 3 % bursts of 8, rtt 20",
            Link {
                delay: ms(10),
                loss_per_mille: 30,
                burst: 8,
                kbps: 0,
                outages: &[],
            },
        ),
        (
            "loss 3 % bursts of 8, rtt 120",
            Link {
                delay: ms(60),
                loss_per_mille: 30,
                burst: 8,
                kbps: 0,
                outages: &[],
            },
        ),
        (
            "8 Mbps link, rtt 20",
            Link {
                delay: ms(10),
                loss_per_mille: 0,
                burst: 1,
                kbps: 8000,
                outages: &[],
            },
        ),
    ];
    for encoder in [EncoderType::X264, EncoderType::VtH264] {
        if gst::init().is_err() || gst::ElementFactory::find(encoder.factory_name()).is_none() {
            continue;
        }
        for (name, link) in links {
            for capture_fps in [30, 60] {
                if capture_fps == 60 && name != "clean" {
                    continue;
                }
                let name = format!("{} {name} {capture_fps}fps", encoder.factory_name());
                if !name.contains(&std::env::var("MEASURE").unwrap_or_default()) {
                    continue;
                }
                let out = cast(Run {
                    page,
                    encoder,
                    kbps: 6000,
                    capture_fps,
                    link,
                    seconds: 8,
                    ends: Ends::default(),
                })
                .await;
                out.print(&name);
            }
        }
    }
}
