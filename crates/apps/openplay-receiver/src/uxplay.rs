//! Runs the vendored UxPlay (`third_party/uxplay/`) as a child process, so that
//! iPhones, iPads and Macs can mirror to this machine. See `docs/uxplay-wiring.md`.
//!
//! # What this is not
//!
//! This is **not** the OpenPlay approval gate. UxPlay has no hook for "ask a
//! person before this device connects": the only things it offers are a PIN
//! for a device which has not connected before, and a fixed allow or block
//! list given at start. So this module has no Allow, and the window says so.
//! What protects the screen is the PIN: OpenPlay picks it, it is shown on this
//! screen, and a device has to type it. A device which has typed it is trusted
//! by that run of UxPlay and needs no PIN again until UxPlay is restarted,
//! which forgets every device (see [`Rotation`]).
//!
//! UxPlay is a separate GPL-3.0 program, built by `scripts/build-uxplay` with
//! the patches in `patches/uxplay/`. No FairPlay code is in this crate: it
//! stays inside that program.
//!
//! # Where events come from
//!
//! **Never from UxPlay's output.** UxPlay logs text chosen by the connecting
//! device, unescaped and before any PIN check (request headers, the pairing
//! `user` string, the device name), so a device can print any line it likes.
//! Its stdout and stderr go to `/dev/null`. Events come only from the event
//! descriptor that `patches/uxplay/0002-openplay-event-channel.patch` adds:
//! UxPlay's fd 0 is the write end of a pipe only this process reads, named by
//! `OPENPLAY_EVENT_FD=0`, and the patch writes fixed tokens there and nothing
//! else ([`parse_event`]). No device name is shown: none reaches us by a
//! trusted path.
//!
//! # Rules kept here
//!
//! - It starts only when the window's switch is turned on.
//! - No shell. The name goes in as a separate argument after `-n`.
//! - The code goes in a private file, never on the command line, and UxPlay
//!   has to confirm on the event descriptor that it serves with exactly that
//!   code ([`Confirmation`]); otherwise it is killed and nothing is shown.
//! - Wrong codes are counted on the reader thread, and the last allowed one
//!   kills UxPlay from that thread at once.
//! - The child is stopped with SIGTERM, then killed after a time limit, and
//!   also on drop. If this process dies without dropping (a crash, SIGKILL),
//!   a small `sh` guard, which holds the other end of a pipe, sees it close and
//!   stops the child.
//! - Lines are read with a length cap, and the PIN is held only as a [`Pin`],
//!   which prints as `****`.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

/// Longest name UxPlay is given.
pub const MAX_NAME_CHARS: usize = 40;

/// The longest event line looked at. The rest of a longer line is dropped.
pub const MAX_LINE_BYTES: usize = 512;

/// How long UxPlay gets to leave after SIGTERM before it is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// How long UxPlay gets to say `ready` with our code before it is stopped.
pub const READY_TIMEOUT: Duration = Duration::from_secs(10);

/// The environment variable the patch reads, and the descriptor it names.
pub const EVENT_FD_ENV: &str = "OPENPLAY_EVENT_FD";

/// Events waiting to be read. If the window falls behind, newer ones are
/// dropped. Wrong codes, the `ready` answer and the end of the process never
/// go through it.
const EVENT_QUEUE: usize = 32;

/// Name of the binary, and where it is searched for.
const BINARY_NAME: &str = "uxplay";

/// Four digits a device has to type. Never written to a log: `Debug` hides it,
/// and the only way to read it is [`Pin::digits`].
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(String);

/// The codes OpenPlay picks from: `0001` to `9999`. UxPlay refuses `-pin 0000`
/// and exits (`get_value` in `uxplay.cpp` rejects 0 when a maximum is given).
pub const PIN_RANGE: std::ops::Range<u32> = 1..10_000;

impl Pin {
    /// A new code from the system's random source, in [`PIN_RANGE`].
    pub fn random() -> Self {
        use rand::Rng;
        Self(format!("{:04}", rand::rngs::OsRng.gen_range(PIN_RANGE)))
    }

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

/// One line of the event descriptor. Every variant is a fixed token written
/// by patch 0002; none carries text from a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `ready pin NNNN`: the server started, serving with this fixed PIN.
    Ready(Pin),
    /// `refused ...`: UxPlay was not given a fixed PIN and exits.
    Refused,
    /// `pin-requested`: a device asked for the PIN screen.
    PinRequested,
    /// `pair-failed`: a wrong code (or a bad pairing request).
    PairingFailed,
    /// `pair-ok`: a device typed the right code.
    Paired,
    /// `mirror-start`.
    Mirroring,
    /// `mirror-end`: the mirror stream ended.
    MirrorEnded,
    /// The process ended. Not a line: seen by [`Supervisor::poll`].
    Exited,
}

/// Reads one line of the event descriptor. Exact tokens only: anything else,
/// with extra text or spaces, is `None`.
pub fn parse_event(line: &str) -> Option<Event> {
    if let Some(digits) = line.strip_prefix("ready pin ") {
        return Pin::parse(digits).map(Event::Ready);
    }
    Some(match line {
        "refused no-fixed-pin" | "refused no-registration-list" | "refused no-dev-null" => {
            Event::Refused
        }
        "pin-requested" => Event::PinRequested,
        "pair-failed" => Event::PairingFailed,
        "pair-ok" => Event::Paired,
        "mirror-start" => Event::Mirroring,
        "mirror-end" => Event::MirrorEnded,
        _ => return None,
    })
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

/// How many wrong codes one code takes before UxPlay is stopped.
pub const TRIES_PER_CODE: u32 = 3;

/// The longest wait before a new code, after wrong codes keep coming.
pub const MAX_ROTATE_WAIT: Duration = Duration::from_secs(60);

/// With no wrong code for this long, the wait goes back to its shortest.
pub const WAIT_DECAY: Duration = Duration::from_secs(30 * 60);

/// How long [`Supervisor::stop`] waits for the reader thread after the child
/// is gone. Something UxPlay started may still hold the event pipe open; the
/// thread is then left to end by itself rather than blocking the window.
pub const READER_JOIN: Duration = Duration::from_secs(2);

/// Where the .deb installs UxPlay (`packaging/build-deb.sh`).
pub const INSTALLED: &str = "/usr/lib/openplay/uxplay";

/// UxPlay's startup file, holding only the code. Readable by this user only,
/// and removed on drop. The code is not put on the command line, which other
/// users of this computer can read.
pub struct PinFile {
    path: PathBuf,
}

impl PinFile {
    /// Writes `pin` to a new file in `dir`. Never replaces a file that is there.
    pub fn create(dir: &Path, pin: &Pin) -> io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = dir.join(format!(
            "openplay-uxplay-{}-{}.rc",
            std::process::id(),
            rand::random::<u32>()
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let written = file.write_all(format!("pin {}\n", pin.digits()).as_bytes());
        let file = Self { path };
        written?;
        Ok(file)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Removes code files left in `dir` by an OpenPlay process which is gone
    /// (killed before it could remove its own). Files of a running process,
    /// and anything not a plain file with exactly our name, are left alone.
    pub fn sweep_stale(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(stale_pid) else {
                continue;
            };
            let plain = entry.file_type().is_ok_and(|t| t.is_file());
            let gone = !Path::new("/proc").join(pid.to_string()).exists();
            if plain && gone && pid != std::process::id() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// The process number in a code file's name, `openplay-uxplay-{pid}-{n}.rc`.
fn stale_pid(name: &str) -> Option<u32> {
    let (pid, n) = name
        .strip_prefix("openplay-uxplay-")?
        .strip_suffix(".rc")?
        .split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(pid) && digits(n))
        .then(|| pid.parse().ok())
        .flatten()
}

impl Drop for PinFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// When to stop UxPlay and when to start it with a new code. Pure, so it can
/// be tested with any clock.
///
/// UxPlay's own random code, a new one for each attempt, was refused by an
/// iPhone (iOS AirPlay/1005.13.1, 22 Dec 2026) while a fixed code was
/// accepted. So OpenPlay picks one code for each run of UxPlay. A wrong code
/// does not clear a fixed code in UxPlay (`raop_handler_pairsetup_pin` in
/// `lib/raop_handlers.h` only clears a random one), so the limit is kept here:
///
/// - Wrong codes for the current code are counted across runs: a restart for
///   any other reason keeps the count. After [`TRIES_PER_CODE`], UxPlay is
///   killed at once (from the reader thread, see [`Supervisor::start`]), so no
///   guess can be made while waiting, and the count starts again at 0 for the
///   new code. UxPlay starts with that new code when the wait ends.
/// - The wait is 2, 4, 8, 16, 32 s, then [`MAX_ROTATE_WAIT`] (60 s) for every
///   later round. It goes back to 2 s only with time: when a wrong code comes
///   after [`WAIT_DECAY`] (30 minutes) with none. Nothing UxPlay reports makes
///   a wait shorter, and a wait that has started is never moved.
/// - When the mirror stream ends (`mirror-end`), UxPlay is restarted with a
///   new code, unless a later event says another device came in (`pin-requested`,
///   `pair-ok`, `mirror-start`): that one is not cut off.
///
/// Steady state for a guesser who never stops: at most 3 guesses per round,
/// and a round is at least 60 s, so at most 3 guesses a minute (180 an hour),
/// each round against a fresh code from 9,999. Each round succeeds with
/// chance 3 in 9,999; about 1.8% in an hour, 35% in a day, half the time after
/// about 38 hours. Only after 30 minutes with no wrong code does a guesser get
/// the short waits again (15 guesses in about a minute). UxPlay's own
/// per-attempt code (`-pin` with no number, `random_pin` in `lib/pairing.c`)
/// has no limit at all: each guess has chance about 1 in 9,999, and the
/// number of guesses a minute is bounded only by the network and the
/// computer; it was not measured. The price of this limit is that a guesser
/// can keep UxPlay stopped most of the time, so a real device may have to
/// wait up to a minute.
#[derive(Debug, Default)]
pub struct Rotation {
    /// Wrong codes for the current code, over every run that used it.
    failures: u32,
    /// How many of the running UxPlay's wrong codes are already counted.
    taken: u32,
    /// Rounds of wrong codes. Sets the wait.
    rounds: u32,
    last_wrong: Option<Instant>,
    /// While UxPlay is stopped for wrong codes: when to start it again.
    locked_until: Option<Instant>,
    /// The mirror stream ended, and no device came in since.
    left: bool,
}

impl Rotation {
    /// Takes one event. Only the restart after a device left depends on
    /// events: the count and the waits never do.
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::MirrorEnded => self.left = true,
            Event::PinRequested | Event::Paired | Event::Mirroring => self.left = false,
            Event::Ready(_) | Event::Refused | Event::PairingFailed | Event::Exited => {}
        }
    }

    /// A new run of UxPlay starts: its own count starts at 0. The count for
    /// the code is kept.
    pub fn new_run(&mut self) {
        self.taken = 0;
    }

    /// How many wrong codes the next run may take before it is killed.
    pub fn tries_left(&self) -> u32 {
        TRIES_PER_CODE.saturating_sub(self.failures).max(1)
    }

    /// `run_failures` wrong codes counted so far by the running UxPlay. True
    /// when the code has had [`TRIES_PER_CODE`]: the caller stops UxPlay now
    /// and waits. Never moves a wait that has started.
    pub fn count(&mut self, run_failures: u32, now: Instant) -> bool {
        let new = run_failures.saturating_sub(self.taken);
        if new > 0 {
            self.taken = run_failures;
            if self
                .last_wrong
                .is_none_or(|at| now.saturating_duration_since(at) >= WAIT_DECAY)
            {
                self.rounds = 0;
            }
            self.last_wrong = Some(now);
            self.failures = self.failures.saturating_add(new);
        }
        if self.failures < TRIES_PER_CODE || self.locked_until.is_some() {
            return false;
        }
        self.failures = 0;
        self.rounds = self.rounds.saturating_add(1);
        let wait = Duration::from_secs(1 << self.rounds.min(6)).min(MAX_ROTATE_WAIT);
        self.locked_until = Some(now + wait);
        self.left = false;
        true
    }

    /// While stopped for wrong codes, the time left before a new code.
    pub fn locked_for(&self, now: Instant) -> Option<Duration> {
        self.locked_until
            .map(|at| at.saturating_duration_since(now))
    }

    /// True once, when the wait for wrong codes is over: start UxPlay again.
    pub fn take_unlocked(&mut self, now: Instant) -> bool {
        match self.locked_until {
            Some(at) if now >= at => {
                self.locked_until = None;
                true
            }
            _ => false,
        }
    }

    /// True once after the mirror stream ended with nobody coming in since:
    /// restart UxPlay with a new code.
    pub fn take_left(&mut self) -> bool {
        std::mem::take(&mut self.left)
    }
}

/// Seconds to show for a wait: rounded up, so it never reads 0 while waiting.
pub fn whole_seconds(wait: Duration) -> u64 {
    wait.as_secs() + u64::from(wait.subsec_nanos() > 0)
}

/// The command line for UxPlay. Every value is its own argument, and none is
/// built from the name by joining text.
///
/// - `-rc FILE` makes UxPlay read only our [`PinFile`], and not
///   `~/.uxplayrc` or `$UXPLAYRC`, which could otherwise remove the PIN.
/// - The file turns the PIN on, with the code OpenPlay picked. There is no
///   `-pin` on the command line: a bare `-pin` with no file read means code
///   `0000` for a device which skips pair-pin-start (`raop->pin` is 0 in
///   `raop_handler_pairsetup_pin`). Patch 0002 refuses to start without a
///   fixed PIN, and [`Supervisor`] kills a run which does not confirm ours.
/// - `-reg /dev/null` turns on UxPlay's register of PIN-registered devices,
///   with nothing in it at start and nothing kept after: a device is only
///   accepted if it typed the PIN during this run. Without `-reg`, UxPlay
///   accepts every returning key (`check_register` in `uxplay.cpp`).
/// - `-nh` keeps `@hostname` off the name.
/// - `-p 47000` fixes the ports (TCP and UDP 47000 to 47002). UxPlay picks
///   random ports otherwise, and a firewall cannot be told about those: the
///   phone then stalls at "connecting", or video starts and freezes when the
///   UDP timing packets are dropped. [`PORT_RANGE`] is what to open.
pub fn build_args(display_name: &str, fullscreen: bool, pin_file: &Path) -> Vec<OsString> {
    let name = clean_name(display_name, "OpenPlay");
    let mut args = vec![
        OsString::from("-rc"),
        pin_file.as_os_str().to_owned(),
        OsString::from("-n"),
        OsString::from(name),
    ];
    args.extend(["-nh", "-reg", "/dev/null", "-p", UXPLAY_PORT].map(OsString::from));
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
    installed: Option<&Path>,
    checkout: Option<PathBuf>,
) -> Vec<PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .into_iter()
        .chain(exe_dir.map(|d| d.join(BINARY_NAME)))
        .chain(installed.map(Path::to_path_buf))
        .chain(checkout)
        .filter(|p| p.is_absolute())
        .collect()
}

/// Finds the binary: the path the user gave (absolute only), then next to this
/// executable, then where the .deb puts it ([`INSTALLED`]), then, in a debug
/// build only, `target/uxplay/uxplay` of the
/// source checkout this was built from. `None` if none is a file.
pub fn locate(explicit: Option<&Path>) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let checkout = cfg!(debug_assertions).then(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/uxplay")
            .join(BINARY_NAME)
    });
    candidates(
        explicit,
        exe.as_deref().and_then(Path::parent),
        Some(Path::new(INSTALLED)),
        checkout,
    )
    .into_iter()
    .find(|p| p.is_file())
}

/// What the page shows. Held apart from the window so it can be tested.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Nothing seen with this code yet.
    #[default]
    Idle,
    /// Last seen: a device typed the code.
    Paired,
    /// Last seen: mirroring started.
    Mirroring,
}

/// How long the big code stays in the middle of the screen after a device
/// asked for the PIN screen.
pub const CODE_SHOWN_FOR: Duration = Duration::from_secs(120);

/// The page's view of the events of one run.
#[derive(Debug, Default)]
pub struct Seen {
    pub phase: Phase,
    /// When a device last asked for the PIN screen, if none paired since.
    asked: Option<Instant>,
}

impl Seen {
    /// Takes one event at `now`.
    pub fn apply(&mut self, event: &Event, now: Instant) {
        match event {
            Event::PinRequested => self.asked = Some(now),
            Event::Paired => {
                self.phase = Phase::Paired;
                self.asked = None;
            }
            Event::Mirroring => {
                self.phase = Phase::Mirroring;
                self.asked = None;
            }
            Event::MirrorEnded => self.phase = Phase::Idle,
            Event::Ready(_) | Event::Refused | Event::PairingFailed | Event::Exited => {}
        }
    }

    /// Whether a device is asking for the code now.
    pub fn asking(&self, now: Instant) -> bool {
        self.asked
            .is_some_and(|at| now.saturating_duration_since(at) < CODE_SHOWN_FOR)
    }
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

/// Whether UxPlay said it serves with our code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    /// No `ready` line yet.
    Waiting,
    /// `ready pin NNNN` with our digits.
    Ours,
    /// Another code, or `refused`: the process is killed.
    Wrong,
}

const WAITING: u8 = 0;
const OURS: u8 = 1;
const WRONG: u8 = 2;

/// A running UxPlay. Stopped on [`Supervisor::stop`] and on drop.
pub struct Supervisor {
    /// Shared with the reader thread, which kills it after too many wrong
    /// codes or a wrong `ready`. Whoever holds the lock may reap it, so a kill
    /// under the lock never reaches a reused process number.
    child: Arc<Mutex<Child>>,
    /// Wrong codes typed during this run. Counted on the reader thread.
    failures: Arc<AtomicU32>,
    /// [`Confirmation`], set once by the reader thread.
    confirmed: Arc<AtomicU8>,
    /// Shell which stops `child` if the pipe below closes without a stop.
    guard: Child,
    guard_pipe: Option<ChildStdin>,
    events: Receiver<Event>,
    reader: Option<JoinHandle<()>>,
    grace: Duration,
    exit_reported: bool,
}

/// What the reader thread checks, and what it does about it.
struct Watch<'a> {
    expect: &'a Pin,
    kill_after: u32,
    failures: &'a AtomicU32,
    confirmed: &'a AtomicU8,
}

impl Supervisor {
    /// Starts `binary` with `args`. Events come on its fd 0, the write end of
    /// a pipe that only this process reads; stdout and stderr, which carry
    /// text chosen by devices, go nowhere. The process is killed from the
    /// reader thread after `kill_after` wrong codes (at least 1), or when it
    /// says it serves with a code other than `expect`.
    pub fn start(
        binary: &Path,
        args: &[OsString],
        grace: Duration,
        expect: &Pin,
        kill_after: u32,
    ) -> io::Result<Self> {
        if !binary.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the UxPlay binary is not there",
            ));
        }
        let (event_rx, event_tx) = io::pipe()?;
        let mut command = Command::new(binary);
        command
            .args(args)
            // A UXPLAYRC in the environment must not change what we asked for.
            .env_remove("UXPLAYRC")
            .env(EVENT_FD_ENV, "0")
            .stdin(Stdio::from(event_tx))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let spawned = command.spawn();
        // Our copy of the write end goes with the command: the reader then
        // sees the end of input when the child (and anything it started) ends.
        drop(command);
        let mut child = spawned?;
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
        let child = Arc::new(Mutex::new(child));
        let failures = Arc::new(AtomicU32::new(0));
        let confirmed = Arc::new(AtomicU8::new(WAITING));
        let (to_kill, counted, seen) = (
            Arc::clone(&child),
            Arc::clone(&failures),
            Arc::clone(&confirmed),
        );
        let expect = expect.clone();
        let kill_after = kill_after.max(1);
        let reader = std::thread::Builder::new()
            .name("uxplay-events".into())
            .spawn(move || {
                let watch = Watch {
                    expect: &expect,
                    kill_after,
                    failures: &counted,
                    confirmed: &seen,
                };
                pump(event_rx, &tx, &watch, || {
                    let mut child = lock(&to_kill);
                    // Not reaped yet, so the number is still this process's.
                    if matches!(child.try_wait(), Ok(None)) {
                        let _ = child.kill();
                    }
                });
            });
        let reader = match reader {
            Ok(reader) => reader,
            Err(e) => {
                let mut child = lock(&child);
                let _ = child.kill();
                let _ = child.wait();
                let _ = guard.kill();
                let _ = guard.wait();
                return Err(e);
            }
        };
        Ok(Self {
            child,
            failures,
            confirmed,
            guard,
            guard_pipe,
            events,
            reader: Some(reader),
            grace,
            exit_reported: false,
        })
    }

    /// Wrong codes typed during this run so far. Never lost: they are counted
    /// on the reader thread, not sent through the event queue.
    pub fn failures(&self) -> u32 {
        self.failures.load(Ordering::SeqCst)
    }

    /// Whether UxPlay said it serves with our code.
    pub fn confirmed(&self) -> Confirmation {
        match self.confirmed.load(Ordering::SeqCst) {
            OURS => Confirmation::Ours,
            WRONG => Confirmation::Wrong,
            _ => Confirmation::Waiting,
        }
    }

    /// Everything which happened since the last call. Gives [`Event::Exited`]
    /// once when the process has ended (by itself, or killed by the reader
    /// thread): this does not go through the queue, so it is never lost.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out: Vec<Event> = self.events.try_iter().collect();
        let ended = matches!(lock(&self.child).try_wait(), Ok(Some(_)) | Err(_));
        if !self.exit_reported && ended {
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
        // Each signal is sent under the lock, after a check that the child is
        // not reaped: the reader thread may reap it between two steps.
        let running = |child: &mut Child| matches!(child.try_wait(), Ok(None));
        let sent = {
            let mut child = lock(&self.child);
            running(&mut child)
                && Command::new("kill")
                    .args(["-TERM", &child.id().to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
        };
        let deadline = Instant::now() + self.grace;
        while sent && Instant::now() < deadline && running(&mut lock(&self.child)) {
            std::thread::sleep(Duration::from_millis(25));
        }
        {
            let mut child = lock(&self.child);
            if running(&mut child) {
                warn!("UxPlay did not leave in time: killing it");
                let _ = child.kill();
            }
        }
        let _ = lock(&self.child).wait();
        // The pipe closes with the child, which ends the reader. Bounded: a
        // process UxPlay started could still hold the pipe open.
        if let Some(reader) = self.reader.take() {
            let deadline = Instant::now() + READER_JOIN;
            while !reader.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if reader.is_finished() {
                let _ = reader.join();
            } else {
                warn!("The UxPlay event pipe is still open: not waiting for it");
            }
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The lock on the child, also after a panic elsewhere while it was held.
fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reader thread body. Wrong codes and the `ready` answer are kept in
/// atomics, which no flood of other events can push out, and `kill` is called
/// there and then: at the `kill_after`th wrong code, on a `ready` with a code
/// other than ours, and on `refused`. The rest goes through the queue, and is
/// dropped when the window is not keeping up.
fn pump(events: impl Read, tx: &SyncSender<Event>, watch: &Watch<'_>, kill: impl Fn()) {
    read_capped_lines(events, |line| {
        let Some(event) = parse_event(line) else {
            debug!("Unknown UxPlay event line ignored");
            return;
        };
        match &event {
            Event::PairingFailed => {
                // Add one, stopping at u32::MAX; `before` is the count before.
                let mut before = watch.failures.load(Ordering::SeqCst);
                while let Err(now) = watch.failures.compare_exchange_weak(
                    before,
                    before.saturating_add(1),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    before = now;
                }
                if before.saturating_add(1) == watch.kill_after {
                    warn!("Too many wrong codes: stopping UxPlay");
                    kill();
                }
            }
            Event::Ready(pin) => {
                // Only the first answer counts.
                let verdict = if pin == watch.expect { OURS } else { WRONG };
                let first = watch
                    .confirmed
                    .compare_exchange(WAITING, verdict, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok();
                if first && verdict == WRONG {
                    warn!("UxPlay serves with another code: stopping it");
                    kill();
                }
            }
            Event::Refused => {
                watch.confirmed.store(WRONG, Ordering::SeqCst);
                kill();
            }
            _ => {
                debug!(?event, "UxPlay event");
                // Full or closed: the event is dropped, the reader keeps going.
                let _ = tx.try_send(event);
            }
        }
    });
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

#[cfg(test)]
mod tests;
