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
    };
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
            other => return Err(format!("unknown argument {other}")),
        }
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
    let net = match openplay_receiver::start(&config) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_connection_and_the_code_from_the_debug_form() {
        let s = r#"ShowingCode { sender_name: "Phone", code: "012345", connection: ConnectionId(17), via_relay: false }"#;
        assert_eq!(connection_in(s), Some(17));
        assert_eq!(code_in(s).as_deref(), Some("012345"));
        let p =
            r#"PendingConsent { sender_name: "x", connection: ConnectionId(3), via_relay: false }"#;
        assert_eq!(connection_in(p), Some(3));
        assert_eq!(code_in(p), None);
    }
}
