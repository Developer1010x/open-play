//! Runs the vendored UxPlay (`third_party/uxplay/`) as a child process, so that
//! iPhones, iPads and Macs can mirror to this machine. See `docs/uxplay-wiring.md`.
//!
//! # What this is not
//!
//! This is **not** the OpenPlay approval gate. UxPlay has no hook for "ask a
//! person before this device connects": the only things it offers are its own
//! one-time PIN for a device which has not connected before, and a fixed
//! allow or block list given at start. So this module has no Allow, and the
//! window says so. What protects the screen is UxPlay's PIN: it is shown on
//! this screen, and a new Apple device has to type it. A device which has typed
//! it once is trusted by UxPlay from then on and needs no PIN again.
//!
//! UxPlay is a separate GPL-3.0 program, built by `scripts/build-uxplay`. No
//! FairPlay code is in this crate: it stays inside that program.
//!
//! # Rules kept here
//!
//! - It starts only when [`Supervisor::start`] is called, which the window does
//!   on an explicit tick of "Receive from iPhone or Mac".
//! - No shell. The name goes in as a separate argument after `-n`.
//! - The child is stopped with SIGTERM, then killed after a time limit, and
//!   also on drop. If this process dies without dropping (a crash, SIGKILL),
//!   a small `sh` guard, which holds the other end of a pipe, sees it close and
//!   stops the child.
//! - Linux only, and only where `stdbuf` is found: UxPlay's output is not
//!   line buffered on a pipe, so without it no event arrives in time.
//! - Output lines are read with a length cap and turned into [`Event`]s. Lines
//!   are not stored or logged, and the PIN is held only as a [`Pin`], which
//!   prints as `****`.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

/// Longest name UxPlay is given, and the longest peer name shown.
pub const MAX_NAME_CHARS: usize = 40;

/// The longest output line looked at. The rest of a longer line is dropped, so
/// a flood of text from the child cannot grow memory.
pub const MAX_LINE_BYTES: usize = 512;

/// How long UxPlay gets to leave after SIGTERM before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// Events waiting to be read. If the window falls behind, newer ones are dropped.
const EVENT_QUEUE: usize = 32;

/// Name of the binary, and where it is searched for.
const BINARY_NAME: &str = "uxplay";

/// Four digits which UxPlay asks the Apple device to enter. Never written to a
/// log: `Debug` hides it, and the only way to read it is [`Pin::digits`].
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(String);

impl Pin {
    /// Takes exactly four ASCII digits, nothing else.
    fn parse(text: &str) -> Option<Self> {
        (text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| Self(text.to_string()))
    }

    /// The digits, to put on the screen and nowhere else.
    pub fn digits(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pin(****)")
    }
}

/// What UxPlay's output says happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// An Apple device asked to connect. The name is set by that device, so it
    /// is cleaned before it is kept.
    Request { name: String },
    /// UxPlay wants this PIN typed on the device.
    Pin(Pin),
    /// Mirroring has started.
    Mirroring,
    /// The device is gone.
    Disconnected,
    /// The process ended (SIGTERM, a crash, or a wrong option).
    Exited,
}

/// Cleans a name which came from outside: no control or direction-changing
/// characters, no leading `-`, at most [`MAX_NAME_CHARS`] characters. Empty
/// becomes `fallback`.
pub fn clean_name(raw: &str, fallback: &str) -> String {
    let kept: String = raw.chars().filter(|c| !is_hidden(*c)).collect();
    let kept: String = kept
        .trim_start_matches(|c: char| c == '-' || c.is_whitespace())
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    let kept = kept.trim_end().to_string();
    if kept.is_empty() {
        fallback.to_string()
    } else {
        kept
    }
}

/// Control characters and the ones which hide or reorder text.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// First of the three ports UxPlay is given with `-p` (TCP and UDP each).
pub const UXPLAY_PORT: &str = "47000";
/// What a firewall has to allow, from the local network only, for iPhones and
/// Macs to connect and keep their picture moving.
pub const PORT_RANGE: &str = "47000-47002";

/// The command line for UxPlay. Every value is its own argument, and none is
/// built from the name by joining text.
///
/// - `-rc /dev/null` makes UxPlay ignore `~/.uxplayrc` and `$UXPLAYRC`, which
///   could otherwise remove the PIN.
/// - `-pin` turns the PIN on, with a new random one for each device.
/// - `-reg /dev/null` turns on UxPlay's register of PIN-registered devices,
///   with nothing in it at start and nothing kept after: a device is only
///   accepted if it typed the PIN during this run. Without `-reg`, UxPlay
///   accepts every returning key (`check_register` in `uxplay.cpp`).
/// - `-nh` keeps `@hostname` off the name.
/// - `-p 47000` fixes the ports (TCP and UDP 47000 to 47002). UxPlay picks
///   random ports otherwise, and a firewall cannot be told about those: the
///   phone then stalls at "connecting", or video starts and freezes when the
///   UDP timing packets are dropped. [`PORT_RANGE`] is what to open.
pub fn build_args(display_name: &str, fullscreen: bool) -> Vec<OsString> {
    let name = clean_name(display_name, "OpenPlay");
    let mut args: Vec<OsString> = ["-rc", "/dev/null", "-n"].map(OsString::from).to_vec();
    args.push(OsString::from(name));
    args.extend(["-nh", "-pin", "-reg", "/dev/null", "-p", UXPLAY_PORT].map(OsString::from));
    if fullscreen {
        args.push(OsString::from("-fs"));
    }
    args
}

/// Where the binary is looked for, in order. Every path is absolute: a
/// relative one would run whatever sits in the current directory.
fn candidates(
    explicit: Option<&Path>,
    exe_dir: Option<&Path>,
    checkout: Option<PathBuf>,
) -> Vec<PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .into_iter()
        .chain(exe_dir.map(|d| d.join(BINARY_NAME)))
        .chain(checkout)
        .filter(|p| p.is_absolute())
        .collect()
}

/// Finds the binary: the path the user gave (absolute only), then next to this
/// executable, then, in a debug build only, `target/uxplay/uxplay` of the
/// source checkout this was built from. `None` if none is a file.
pub fn locate(explicit: Option<&Path>) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let checkout = cfg!(debug_assertions).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/uxplay")
            .join(BINARY_NAME)
    });
    candidates(explicit, exe.as_deref().and_then(Path::parent), checkout)
        .into_iter()
        .find(|p| p.is_file())
}

/// What the page shows. Held apart from the window so it can be tested.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing seen yet.
    #[default]
    Idle,
    /// Last seen: a device asked to connect.
    Requested(String),
    /// Last seen: mirroring started. UxPlay does not always say when it ends.
    Mirroring,
}

/// The page's view of the events: the phase, and the PIN while one is wanted.
#[derive(Debug, Default)]
pub struct Seen {
    pub phase: Phase,
    pub pin: Option<Pin>,
}

impl Seen {
    /// Takes one event. [`Event::Exited`] is the caller's to handle.
    ///
    /// UxPlay logs the PIN when the device starts pairing, which is *before* its
    /// "connection request" line, so a PIN is taken while idle or requested and
    /// is dropped by the next request, by mirroring and by a disconnect. While
    /// mirroring no PIN is taken: nobody is pairing then.
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Request { name } => {
                self.phase = Phase::Requested(name);
                self.pin = None;
            }
            Event::Pin(pin) => {
                if !matches!(self.phase, Phase::Mirroring) {
                    self.pin = Some(pin);
                }
            }
            Event::Mirroring => {
                self.phase = Phase::Mirroring;
                self.pin = None;
            }
            Event::Disconnected => {
                self.phase = Phase::Idle;
                self.pin = None;
            }
            Event::Exited => {
                self.phase = Phase::Idle;
                self.pin = None;
            }
        }
    }
}

/// Reads one line of UxPlay's output into an [`Event`], or `None` for the rest.
///
/// The three text forms come from `uxplay.cpp` (`report_client_request`) and
/// `lib/` (`raop_handler_pairpinstart`, `raop_rtp_mirror`) of v1.73.7. They
/// are not a stable interface: a newer UxPlay may word them differently, and
/// then no event arrives. Nothing breaks, the page just shows less.
pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix("connection request from ") {
        // "NAME (MODEL) with deviceID = ID": the name is everything before the
        // last " (", and the model is not shown.
        let name = rest.rsplit_once(" (").map_or(rest, |(name, _)| name);
        return Some(Event::Request {
            name: clean_name(name, "an Apple device"),
        });
    }
    if let Some(rest) = line.strip_prefix("*** CLIENT MUST NOW ENTER PIN = \"") {
        let digits = rest.split('"').next()?;
        return Pin::parse(digits).map(Event::Pin);
    }
    if line == "raop_rtp_mirror starting mirroring" {
        return Some(Event::Mirroring);
    }
    if line.contains("lost connection with client")
        || line == "raop_rtp_mirror->running is no longer true"
    {
        return Some(Event::Disconnected);
    }
    None
}

/// Reads `reader` line by line, never keeping more than [`MAX_LINE_BYTES`] of a
/// line, and calls `each` with the text of every line. Ends at end of input.
fn read_capped_lines<R: Read>(reader: R, mut each: impl FnMut(&str)) {
    let mut reader = BufReader::new(reader);
    let mut line: Vec<u8> = Vec::with_capacity(MAX_LINE_BYTES);
    loop {
        line.clear();
        let mut over = false;
        loop {
            let (done, used) = match reader.fill_buf() {
                Ok([]) => return,
                Ok(chunk) => {
                    let end = chunk.iter().position(|b| *b == b'\n');
                    let take = end.map_or(chunk.len(), |i| i + 1);
                    let room = MAX_LINE_BYTES.saturating_sub(line.len());
                    let body = &chunk[..end.unwrap_or(take)];
                    line.extend_from_slice(&body[..body.len().min(room)]);
                    over |= body.len() > room;
                    (end.is_some(), take)
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            reader.consume(used);
            if done {
                break;
            }
        }
        // A cut line may end inside a character; lossy keeps the rest usable.
        // A line which was cut is not looked at: it is not one of ours.
        if !over {
            each(&String::from_utf8_lossy(&line));
        }
    }
}

/// A running UxPlay. Stopped on [`Supervisor::stop`] and on drop.
pub struct Supervisor {
    child: Child,
    /// Shell which stops `child` if the pipe below closes without a stop.
    guard: Child,
    guard_pipe: Option<ChildStdin>,
    events: Receiver<Event>,
    reader: Option<JoinHandle<()>>,
    grace: Duration,
    exit_reported: bool,
}

impl Supervisor {
    /// Starts `binary` with `args`. Wraps it in `stdbuf -oL` where that exists,
    /// because UxPlay prints with `printf`, which waits for 4 KB when output is
    /// a pipe: without it a connection would show up minutes late.
    pub fn start(binary: &Path, args: &[OsString], grace: Duration) -> io::Result<Self> {
        // Under `stdbuf` a missing binary would start fine and then exit.
        if !binary.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the UxPlay binary is not there",
            ));
        }
        let mut command = match line_buffer_tool() {
            Some(stdbuf) => {
                let mut c = Command::new(stdbuf);
                c.arg("-oL").arg(binary);
                c
            }
            None => Command::new(binary),
        };
        command
            .args(args)
            // A UXPLAYRC in the environment must not change what we asked for.
            .env_remove("UXPLAYRC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("child has no stdout"))?;
        let mut guard = match spawn_guard(child.id()) {
            Ok(g) => g,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let guard_pipe = guard.stdin.take();
        let (tx, events) = mpsc::sync_channel(EVENT_QUEUE);
        let reader = std::thread::Builder::new()
            .name("uxplay-output".into())
            .spawn(move || pump(stdout, &tx))?;
        Ok(Self {
            child,
            guard,
            guard_pipe,
            events,
            reader: Some(reader),
            grace,
            exit_reported: false,
        })
    }

    /// Everything which happened since the last call. Gives [`Event::Exited`]
    /// once when the process has ended by itself.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out: Vec<Event> = self.events.try_iter().collect();
        if !self.exit_reported && matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
            self.exit_reported = true;
            out.extend(self.events.try_iter());
            out.push(Event::Exited);
        }
        out
    }

    /// Asks UxPlay to leave with SIGTERM, and kills it if it has not left after
    /// the grace time. Returns once the process is gone.
    pub fn stop(&mut self) {
        // The guard goes first, by SIGKILL, so that it cannot signal a process
        // number which has been reused once the child is gone.
        let _ = self.guard.kill();
        let _ = self.guard.wait();
        self.guard_pipe = None;
        if matches!(self.child.try_wait(), Ok(None)) {
            let sent = Command::new("kill")
                .args(["-TERM", &self.child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            let deadline = Instant::now() + self.grace;
            while sent && Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if matches!(self.child.try_wait(), Ok(None)) {
                warn!("UxPlay did not leave after SIGTERM: killing it");
                let _ = self.child.kill();
            }
        }
        let _ = self.child.wait();
        // The pipe closes with the child, which ends the reader.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The orphan guard: waits for end of input on its stdin, which is closed when
/// this process dies, and then stops `pid` (SIGTERM, then SIGKILL after 3 s if
/// it is still there). The pid is a separate argument, not part of the script.
fn spawn_guard(pid: u32) -> io::Result<Child> {
    Command::new("sh")
        .arg("-c")
        .arg(
            r#"read -r _; kill -TERM "$0" 2>/dev/null; sleep 3; kill -0 "$0" 2>/dev/null && kill -KILL "$0" 2>/dev/null; exit 0"#,
        )
        .arg(pid.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Reader thread body: turns lines into events and drops them when the window
/// is not keeping up.
fn pump(stdout: impl Read, tx: &SyncSender<Event>) {
    read_capped_lines(stdout, |line| {
        if let Some(event) = parse_line(line) {
            // Debug of an event hides the PIN.
            debug!(?event, "UxPlay event");
            // Full or closed: the event is dropped, the reader keeps going.
            let _ = tx.try_send(event);
        }
    });
}

/// `stdbuf` (GNU coreutils) on the path, if there is one. The page is only
/// offered where this exists: see [`available`].
fn line_buffer_tool() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("stdbuf"))
            .find(|p| p.is_file())
    })
}

/// True where UxPlay's output can be read in time: `stdbuf` is installed.
pub fn available() -> bool {
    line_buffer_tool().is_some()
}

#[cfg(test)]
mod tests;
