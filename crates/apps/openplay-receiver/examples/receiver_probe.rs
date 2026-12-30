//! The real receiver's network side with no window, for testing a sender that
//! is not this repository's Rust one (the Android share: `android/core-sender`'s
//! RustReceiverInteropTest, `scripts/android-share-interop`, and the emulator
//! cast in `docs/evidence/android-share/`).
//!
//! This is `openplay_receiver::start`, exactly what the `openplay-receiver`
//! binary runs under its window: mDNS, the TLS signaling server, the gate (Allow,
//! then the code, one guess per Allow), `ReceiverPipeline` and the answer. The
//! probe stands in for the person at the screen only: it presses Allow (or
//! Decline with `--deny`; `--remember` ticks "remember this device") when the
//! prompt comes, and hands the code it shows to
//! the test through `--code-file`, a file it creates with mode 0600 in a
//! directory the caller owns. The code is never printed.
//!
//! The receiver's `Status` is not exported from the crate, so the probe reads
//! the prompt and the code from its `Debug` form; no receiver code is changed.
//!
//! ```sh
//! HOME=/tmp/rx XDG_DATA_HOME=/tmp/rx/data \
//! cargo run -p openplay-receiver --example receiver_probe -- \
//!     --port 7300 --seconds 60 --code-file /tmp/rx/code [--deny | --remember] \
//!     [--min-frames 30] [--snapshot /tmp/rx/frame.ppm]
//! ```
//!
//! Prints one line per step: `FINGERPRINT <fp>` (public: the `fp` TXT value),
//! `LISTENING <port>`, `PENDING` (and `ALLOWED` or `DENIED`), `CODE_SHOWN`,
//! `MEDIA connected=.. frames=.. decoded=.. size=WxH video_bytes=.. audio_bytes=..`
//! once a second while a sender is on screen, `SNAPSHOT <path>` (the file is
//! then rewritten with the latest frame each second), and at the end
//! `SUMMARY ...`. Exit 0 when at least `--min-frames` frames were decoded (0
//! means any outcome passes), 1 otherwise, 2 on a startup error.
//!
//! # The phone abilities (`--features probe`)
//!
//! Built with the receiver's `probe` feature, the probe starts the receiver
//! with [`openplay_receiver::probe::start_with_fakes`]: the same session loop,
//! gate and touch control, Camera Link and Notice Sync hubs, with a fake input
//! injector, a fake virtual camera and a fake desktop in place of the portal,
//! v4l2loopback and D-Bus. It then also stands in for the person at the
//! computer for the three abilities' questions:
//!
//! - `--allow-abilities input,camera,notices` / `--deny-abilities ...`: the
//!   answer to each question (one not listed is left on screen unanswered);
//!   an allowed touch control also gets its indicator marked drawn, and an
//!   allowed Notice Sync its "Show this phone's notices" switch turned on.
//! - `--stop-ability <kind> --stop-after <seconds>`: press the computer's Stop
//!   for that ability once it has been on that long.
//! - `--expect-keys 30,48`: report whether the key presses the host played
//!   equal this list (no key code is ever printed).
//! - `--notice-markers A,B`: report which of these test words appeared in the
//!   notices shown (no notice text is ever printed).
//! - `--camera-out <file>`: write the camera's access units, as received, to
//!   a new 0600 file, for a decoder to check.
//!
//! It prints `ABILITY_ASKED <kind>`, `ABILITY_ALLOWED|ABILITY_DENIED <kind>`,
//! `INPUT_INDICATOR_DRAWN`, `NOTICES_SWITCH_ON`, `ABILITY_STOPPED_HERE <kind>`,
//! and once a second `INPUT ...`, `CAMERA ...`, `NOTICES ...` lines with counts.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use openplay_receiver::ConnectionId;

struct Args {
    port: u16,
    seconds: u64,
    code_file: Option<PathBuf>,
    deny: bool,
    /// Allow with "remember this device", so its next cast needs no code.
    remember: bool,
    min_frames: u64,
    snapshot: Option<PathBuf>,
    /// The phone abilities' flags; used only with the `probe` feature.
    allow_abilities: Vec<String>,
    deny_abilities: Vec<String>,
    stop_ability: Option<String>,
    stop_after: u64,
    expect_keys: Option<Vec<u32>>,
    notice_markers: Vec<String>,
    camera_out: Option<PathBuf>,
}

fn list(value: String) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        port: 7300,
        seconds: 60,
        code_file: None,
        deny: false,
        remember: false,
        min_frames: 0,
        snapshot: None,
        allow_abilities: Vec::new(),
        deny_abilities: Vec::new(),
        stop_ability: None,
        stop_after: 5,
        expect_keys: None,
        notice_markers: Vec::new(),
        camera_out: None,
    };
    let mut abilities_flag = false;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--port" => args.port = value()?.parse().map_err(|e| format!("--port: {e}"))?,
            "--seconds" => {
                args.seconds = value()?.parse().map_err(|e| format!("--seconds: {e}"))?
            }
            "--code-file" => args.code_file = Some(PathBuf::from(value()?)),
            "--deny" => args.deny = true,
            "--remember" => args.remember = true,
            "--min-frames" => {
                args.min_frames = value()?.parse().map_err(|e| format!("--min-frames: {e}"))?;
            }
            "--snapshot" => args.snapshot = Some(PathBuf::from(value()?)),
            "--allow-abilities" => {
                abilities_flag = true;
                args.allow_abilities = list(value()?);
            }
            "--deny-abilities" => {
                abilities_flag = true;
                args.deny_abilities = list(value()?);
            }
            "--stop-ability" => {
                abilities_flag = true;
                args.stop_ability = Some(value()?);
            }
            "--stop-after" => {
                args.stop_after = value()?.parse().map_err(|e| format!("--stop-after: {e}"))?;
            }
            "--expect-keys" => {
                abilities_flag = true;
                let keys = list(value()?)
                    .iter()
                    .map(|k| k.parse::<u32>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("--expect-keys: {e}"))?;
                args.expect_keys = Some(keys);
            }
            "--notice-markers" => {
                abilities_flag = true;
                args.notice_markers = list(value()?);
            }
            "--camera-out" => {
                abilities_flag = true;
                args.camera_out = Some(PathBuf::from(value()?));
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if abilities_flag && !cfg!(feature = "probe") {
        return Err("the ability flags need `--features probe`".to_string());
    }
    Ok(args)
}

/// `ConnectionId(7)` in a `Status` debug string.
fn connection_in(status: &str) -> Option<u64> {
    let start = status.rfind("connection: ConnectionId(")? + "connection: ConnectionId(".len();
    let digits: String = status[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// The six digits after `code: "` in a `Status::ShowingCode` debug string.
fn code_in(status: &str) -> Option<String> {
    let start = status.rfind("code: \"")? + "code: \"".len();
    let code: String = status[start..].chars().take(6).collect();
    (code.len() == 6 && code.chars().all(|c| c.is_ascii_digit())).then_some(code)
}

fn write_private(path: &PathBuf, contents: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let _ = std::fs::remove_file(path);
    options.open(path)?.write_all(contents)
}

/// The frame as a binary PPM (RGB), which needs no image library.
fn write_ppm(path: &PathBuf, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let mut out = format!("P6\n{width} {height}\n255\n").into_bytes();
    out.reserve(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&px[..3]);
    }
    std::fs::write(path, out)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("receiver_probe: {e}");
            return ExitCode::from(2);
        }
    };
    let say = |line: String| {
        println!("{line}");
        let _ = std::io::stdout().flush();
    };

    let data_dir = openplay_common::data_dir();
    let fingerprint = match openplay_crypto::CertificateManager::load_or_generate(&data_dir) {
        Ok(c) => c.fingerprint().to_string(),
        Err(e) => {
            eprintln!("receiver_probe: certificate: {e}");
            return ExitCode::from(2);
        }
    };
    say(format!("FINGERPRINT {fingerprint}"));

    let mut config = openplay_common::AppConfig {
        port: args.port,
        display_name: "OpenPlay receiver probe".to_string(),
        ..Default::default()
    };
    // Only this sender: no AirPlay or Miracast side.
    config.airplay_enabled = false;
    config.miracast_enabled = false;
    if let Err(e) = config.validate() {
        eprintln!("receiver_probe: config: {e}");
        return ExitCode::from(2);
    }
    #[cfg(feature = "probe")]
    let (fakes, mut phone) = phone::Phone::new(&args);
    #[cfg(feature = "probe")]
    let started = openplay_receiver::probe::start_with_fakes(&config, fakes);
    #[cfg(not(feature = "probe"))]
    let started = openplay_receiver::start(&config);
    let net = match started {
        Ok(n) => n,
        Err(e) => {
            eprintln!("receiver_probe: start: {e:#}");
            return ExitCode::from(2);
        }
    };
    say(format!("LISTENING {}", args.port));

    let deadline = Instant::now() + Duration::from_secs(args.seconds);
    let mut decided: Vec<u64> = Vec::new();
    let mut coded: Vec<u64> = Vec::new();
    let mut last_report = Instant::now();
    let mut best_decoded = 0u64;
    let mut best_size = (0u32, 0u32);
    let mut best_audio = 0u64;
    let mut snapshot_at = 0u64;

    while Instant::now() < deadline {
        let status = net
            .status()
            .lock()
            .map(|s| format!("{:?}", *s))
            .unwrap_or_default();
        if status.starts_with("PendingConsent") {
            if let Some(id) = connection_in(&status).filter(|id| !decided.contains(id)) {
                decided.push(id);
                say("PENDING".to_string());
                net.decide(ConnectionId::for_test(id), !args.deny, args.remember);
                say(if args.deny { "DENIED" } else { "ALLOWED" }.to_string());
            }
        } else if status.starts_with("ShowingCode") {
            if let (Some(id), Some(code)) = (connection_in(&status), code_in(&status)) {
                if !coded.contains(&id) {
                    coded.push(id);
                    if let Some(path) = &args.code_file {
                        if let Err(e) = write_private(path, code.as_bytes()) {
                            eprintln!("receiver_probe: code file: {e}");
                        }
                    }
                    say("CODE_SHOWN".to_string());
                }
            }
        }

        #[cfg(feature = "probe")]
        phone.poll(&net, &say, last_report.elapsed() >= Duration::from_secs(1));

        if last_report.elapsed() >= Duration::from_secs(1) {
            last_report = Instant::now();
            for tile in net.tiles() {
                let (decoded, size, rgba) = match tile.frame.lock() {
                    Ok(slot) => match &slot.frame {
                        Some(f) => (slot.sequence, (f.width, f.height), Some(f.rgba.clone())),
                        None => (slot.sequence, (0, 0), None),
                    },
                    Err(_) => (0, (0, 0), None),
                };
                let (frames, video_bytes, audio_bytes) =
                    tile.counters.as_ref().map_or((0, 0, 0), |c| {
                        (c.frames(), c.video_bytes(), c.audio_bytes())
                    });
                say(format!(
                    "MEDIA connected={} frames={frames} decoded={decoded} size={}x{} video_bytes={video_bytes} audio_bytes={audio_bytes}",
                    tile.connected, size.0, size.1
                ));
                if decoded >= best_decoded {
                    best_decoded = decoded;
                    best_size = size;
                }
                best_audio = best_audio.max(audio_bytes);
                // The latest frame, rewritten each second once the cast is
                // well under way, so the file ends as the last picture shown.
                if let (Some(path), Some(rgba)) = (&args.snapshot, rgba) {
                    if decoded >= 30 && decoded != snapshot_at {
                        match write_ppm(path, size.0, size.1, &rgba) {
                            Ok(()) => {
                                if snapshot_at == 0 {
                                    say(format!("SNAPSHOT {}", path.display()));
                                }
                                snapshot_at = decoded;
                            }
                            Err(e) => eprintln!("receiver_probe: snapshot: {e}"),
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    #[cfg(feature = "probe")]
    phone.summary(&say);
    say(format!(
        "SUMMARY decoded={best_decoded} size={}x{} audio_bytes={best_audio} prompts={} codes={}",
        best_size.0,
        best_size.1,
        decided.len(),
        coded.len()
    ));
    if best_decoded >= args.min_frames {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// The phone abilities against the receiver's real hubs, with fakes for the
/// system services. Prints counts and test markers only: never a key code, a
/// notice's text or a frame.
#[cfg(feature = "probe")]
mod phone {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use openplay_abilities::camera_link::{DeviceError, DevicePath, StreamParams, VirtualCamera};
    use openplay_abilities::platform::InputEvent;
    use openplay_abilities::Ability;
    use openplay_receiver::probe::{DesktopCall, FakeInputInjector, Fakes, ProbeCamera};
    use openplay_receiver::NetHandle;

    use super::{write_private, Args};

    /// What the fake virtual camera was asked to do.
    #[derive(Default)]
    struct CameraLog {
        opens: u32,
        closes: u32,
        writes: u64,
        bytes: u64,
        open: bool,
        size: (u32, u32),
        /// Key frames: access units holding an IDR slice (NAL type 5).
        idr: u64,
        /// From the first SPS seen: `profile_idc` and `constraint_set1_flag`.
        sps: Option<(u8, bool)>,
        out: Option<std::fs::File>,
    }

    struct ProbeVirtualCamera {
        path: DevicePath,
        log: Arc<Mutex<CameraLog>>,
    }

    /// The NAL unit types in an Annex B access unit, and the first SPS's
    /// profile and constraint_set1 flag.
    fn nal_types(au: &[u8]) -> (Vec<u8>, Option<(u8, bool)>) {
        let mut types = Vec::new();
        let mut sps = None;
        let mut i = 0;
        while i + 3 <= au.len() {
            let start = if au[i..].starts_with(&[0, 0, 1]) {
                3
            } else if au[i..].starts_with(&[0, 0, 0, 1]) {
                4
            } else {
                i += 1;
                continue;
            };
            let at = i + start;
            if let Some(&header) = au.get(at) {
                let kind = header & 0x1f;
                types.push(kind);
                if kind == 7 && sps.is_none() {
                    if let (Some(&profile), Some(&flags)) = (au.get(at + 1), au.get(at + 2)) {
                        sps = Some((profile, flags & 0x40 != 0));
                    }
                }
            }
            i = at;
        }
        (types, sps)
    }

    impl VirtualCamera for ProbeVirtualCamera {
        fn path(&self) -> &DevicePath {
            &self.path
        }
        fn is_loopback(&self) -> bool {
            true
        }
        fn is_open(&self) -> bool {
            self.log.lock().map(|l| l.open).unwrap_or(false)
        }
        fn open(&mut self, params: &StreamParams) -> Result<(), DeviceError> {
            let mut log = self.log.lock().map_err(|_| DeviceError::Io)?;
            if log.open {
                return Err(DeviceError::AlreadyOpen);
            }
            log.opens += 1;
            log.open = true;
            log.size = (params.width(), params.height());
            Ok(())
        }
        fn write(&mut self, frame: &[u8]) -> Result<(), DeviceError> {
            use std::io::Write;
            let mut log = self.log.lock().map_err(|_| DeviceError::Io)?;
            if !log.open {
                return Err(DeviceError::Io);
            }
            log.writes += 1;
            log.bytes += frame.len() as u64;
            let (types, sps) = nal_types(frame);
            if types.contains(&5) {
                log.idr += 1;
            }
            if log.sps.is_none() {
                log.sps = sps;
            }
            if let Some(out) = log.out.as_mut() {
                out.write_all(frame).map_err(|_| DeviceError::Io)?;
            }
            Ok(())
        }
        fn close(&mut self) {
            if let Ok(mut log) = self.log.lock() {
                if log.open {
                    log.open = false;
                    log.closes += 1;
                }
            }
        }
    }

    pub(super) struct Phone {
        allow: Vec<String>,
        deny: Vec<String>,
        stop: Option<(String, u64)>,
        expect_keys: Option<Vec<u32>>,
        markers: Vec<String>,
        input: Arc<FakeInputInjector>,
        desktop: Arc<Mutex<Vec<DesktopCall>>>,
        camera: Arc<Mutex<CameraLog>>,
        answered: Vec<(u64, u64)>,
        drawn: bool,
        switched: bool,
        on_since: Vec<(Ability, Instant)>,
        stopped: Vec<Ability>,
        last: String,
    }

    fn kind(ability: Ability) -> &'static str {
        match ability {
            Ability::Input => "input",
            Ability::Camera => "camera",
            Ability::Notices => "notices",
            _ => "other",
        }
    }

    impl Phone {
        pub(super) fn new(args: &Args) -> (Fakes, Phone) {
            let input = Arc::new(FakeInputInjector::default());
            let desktop = Arc::new(Mutex::new(Vec::new()));
            let out = args.camera_out.as_ref().and_then(|path: &PathBuf| {
                write_private(path, b"").ok()?;
                std::fs::OpenOptions::new().append(true).open(path).ok()
            });
            let camera = Arc::new(Mutex::new(CameraLog {
                out,
                ..CameraLog::default()
            }));
            let log = Arc::clone(&camera);
            let fakes = Fakes {
                input: Arc::clone(&input),
                desktop: Arc::clone(&desktop),
                camera: Arc::new(move || {
                    let path = DevicePath::parse("/dev/video42").ok()?;
                    let cam: ProbeCamera = Box::new(ProbeVirtualCamera {
                        path,
                        log: Arc::clone(&log),
                    });
                    Some(cam)
                }),
            };
            let phone = Phone {
                allow: args.allow_abilities.clone(),
                deny: args.deny_abilities.clone(),
                stop: args.stop_ability.clone().map(|k| (k, args.stop_after)),
                expect_keys: args.expect_keys.clone(),
                markers: args.notice_markers.clone(),
                input,
                desktop,
                camera,
                answered: Vec::new(),
                drawn: false,
                switched: false,
                on_since: Vec::new(),
                stopped: Vec::new(),
                last: String::new(),
            };
            (fakes, phone)
        }

        pub(super) fn poll(&mut self, net: &NetHandle, say: &impl Fn(String), report: bool) {
            let view = net.phone();
            if let Some(ask) = &view.ask {
                let key = (connection_number(&ask.connection), ask.prompt_number());
                if !self.answered.contains(&key) {
                    let k = kind(ask.ability);
                    say(format!("ABILITY_ASKED {k}"));
                    if self.allow.iter().any(|a| a == k) {
                        self.answered.push(key);
                        net.decide_phone(ask, true);
                        say(format!("ABILITY_ALLOWED {k}"));
                    } else if self.deny.iter().any(|a| a == k) {
                        self.answered.push(key);
                        net.decide_phone(ask, false);
                        say(format!("ABILITY_DENIED {k}"));
                    }
                }
            }
            if let Some(shown) = &view.input {
                if !shown.drawn && !self.drawn {
                    self.drawn = true;
                    net.input_indicator_drawn(shown.connection);
                    say("INPUT_INDICATOR_DRAWN".to_string());
                }
                self.mark_on(Ability::Input);
            } else {
                self.drawn = false;
                self.mark_off(Ability::Input);
            }
            if view.camera.is_some() {
                self.mark_on(Ability::Camera);
            } else {
                self.mark_off(Ability::Camera);
            }
            match view.notices.first() {
                Some(peer) => {
                    if !peer.show && !self.switched {
                        self.switched = true;
                        net.show_notices(peer.connection, true);
                        say("NOTICES_SWITCH_ON".to_string());
                    }
                    if peer.connected {
                        self.mark_on(Ability::Notices);
                    }
                }
                None => {
                    self.switched = false;
                    self.mark_off(Ability::Notices);
                }
            }
            if let Some((k, after)) = self.stop.clone() {
                let due = self
                    .on_since
                    .iter()
                    .find(|(a, since)| kind(*a) == k && since.elapsed().as_secs() >= after)
                    .map(|(a, _)| *a);
                if let Some(ability) = due.filter(|a| !self.stopped.contains(a)) {
                    let connection = view
                        .input
                        .as_ref()
                        .map(|s| s.connection)
                        .filter(|_| ability == Ability::Input)
                        .or_else(|| {
                            view.camera
                                .as_ref()
                                .map(|c| c.connection)
                                .filter(|_| ability == Ability::Camera)
                        })
                        .or_else(|| {
                            view.notices
                                .first()
                                .map(|n| n.connection)
                                .filter(|_| ability == Ability::Notices)
                        });
                    if let Some(connection) = connection {
                        self.stopped.push(ability);
                        net.stop_phone(connection, ability);
                        say(format!("ABILITY_STOPPED_HERE {k}"));
                    }
                }
            }
            if report {
                let line = self.counts();
                if line != self.last {
                    say(line.clone());
                    self.last = line;
                }
            }
        }

        fn mark_on(&mut self, ability: Ability) {
            if !self.on_since.iter().any(|(a, _)| *a == ability) {
                self.on_since.push((ability, Instant::now()));
            }
        }

        fn mark_off(&mut self, ability: Ability) {
            self.on_since.retain(|(a, _)| *a != ability);
        }

        fn counts(&self) -> String {
            let events = self.input.injected();
            let (mut keys, mut buttons, mut motion, mut scroll) = (0, 0, 0, 0);
            let (mut motion_x, mut scroll_y) = (0.0f64, 0.0f64);
            let mut pressed = Vec::new();
            let mut held: Vec<(bool, u32)> = Vec::new();
            for e in &events {
                match e {
                    InputEvent::Key { code, pressed: p } => {
                        keys += 1;
                        if *p {
                            pressed.push(*code);
                            held.push((false, *code));
                        } else {
                            held.retain(|h| *h != (false, *code));
                        }
                    }
                    InputEvent::Button { code, pressed: p } => {
                        buttons += 1;
                        if *p {
                            held.push((true, *code));
                        } else {
                            held.retain(|h| *h != (true, *code));
                        }
                    }
                    InputEvent::PointerMotion { dx, .. } => {
                        motion += 1;
                        motion_x += dx;
                    }
                    InputEvent::Scroll { dy, .. } => {
                        scroll += 1;
                        scroll_y += dy;
                    }
                }
            }
            let keys_match = match &self.expect_keys {
                Some(want) => format!(" keys_match={}", *want == pressed),
                None => String::new(),
            };
            let cam = self.camera.lock();
            let camera = match cam {
                Ok(c) => format!(
                    "CAMERA opens={} open={} closes={} size={}x{} frames={} bytes={} idr={} sps_profile={} constrained={}",
                    c.opens,
                    c.open,
                    c.closes,
                    c.size.0,
                    c.size.1,
                    c.writes,
                    c.bytes,
                    c.idr,
                    c.sps.map_or(0, |s| s.0),
                    c.sps.is_some_and(|s| s.1)
                ),
                Err(_) => "CAMERA poisoned".to_string(),
            };
            let calls = self.desktop.lock().map(|d| d.clone()).unwrap_or_default();
            let mut shown = 0;
            let mut withdrawn = 0;
            let mut seen: Vec<&str> = Vec::new();
            for call in &calls {
                match call {
                    DesktopCall::Show {
                        app_name,
                        summary,
                        body,
                        ..
                    } => {
                        shown += 1;
                        for m in &self.markers {
                            let hit = app_name.contains(m.as_str())
                                || summary.contains(m.as_str())
                                || body.contains(m.as_str());
                            if hit && !seen.contains(&m.as_str()) {
                                seen.push(m.as_str());
                            }
                        }
                    }
                    DesktopCall::Withdraw { .. } => withdrawn += 1,
                }
            }
            format!(
                "INPUT events={} keys={keys} buttons={buttons} motion={motion} motion_x_sum={motion_x:.0} scroll={scroll} scroll_y_sum={scroll_y:.0} held_now={}{keys_match}\n{camera}\nNOTICES shown={shown} withdrawn={withdrawn} markers_seen=[{}]",
                events.len(),
                held.len(),
                seen.join(",")
            )
        }

        pub(super) fn summary(&self, say: &impl Fn(String)) {
            say(format!("ABILITIES_SUMMARY\n{}", self.counts()));
        }
    }

    /// The number in a connection's `Debug` form, `ConnectionId(7)`.
    fn connection_number(c: &openplay_receiver::ConnectionId) -> u64 {
        super::connection_in(&format!("connection: {c:?}")).unwrap_or(0)
    }

    trait PromptNumber {
        fn prompt_number(&self) -> u64;
    }

    impl PromptNumber for openplay_receiver::probe::PhoneAsk {
        fn prompt_number(&self) -> u64 {
            let s = format!("{:?}", self.prompt);
            s.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_connection_and_the_code_from_the_debug_form() {
        let s = r#"ShowingCode { sender_name: "Phone", code: "012345", connection: ConnectionId(17), via_relay: false }"#;
        assert_eq!(connection_in(s), Some(17));
        assert_eq!(code_in(s).as_deref(), Some("012345"));
        let p = r#"PendingConsent { sender_name: "x", connection: ConnectionId(3), via_relay: false, files_only: false }"#;
        assert_eq!(connection_in(p), Some(3));
        assert_eq!(code_in(p), None);
    }
}
