//! Live captions of one cast's sound (slice 3 of #117, `docs/live-captions-design.md`).
//!
//! Built only with the `captions` feature. A caption control is shown only
//! when the app gives a [`CaptionProvider`], which it does only in a
//! `captions-whisper` build. Tests inject a provider that returns a
//! `FakeEngine`.
//!
//! How it fits together:
//! - [`CaptionHub`] holds at most one active caption stream. It is only given a
//!   [`Tile`], and a tile exists only after the sender passed Allow and the
//!   code, so nothing here can touch the sound of an unapproved connection.
//! - [`Runner`] is one dedicated thread that owns the engine. The GStreamer
//!   tap callback only copies samples into a bounded drop-oldest queue; it
//!   never waits for the engine.
//! - State is session-only: off at every start, cleared on toggle off, tile
//!   removal and drop. Nothing is written to disk, logged, sent or copied.
//!
//! Privacy rule for this file: no audio and no caption text in logs, `Debug`,
//! errors, panics or files. This file has no `tracing` use on purpose and a
//! test (`caption_sources_have_no_logging_files_clipboard_or_network`, below)
//! scans the source.

use std::collections::VecDeque;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use openplay_captions::{
    is_silent, AudioQueue, CaptionEngine, CaptionLimits, Committer, Pager, RtfWatchdog, Segment,
    Verdict, SAMPLE_RATE,
};
use openplay_pipeline::{AudioControl, CaptionTap};
use openplay_signaling::ConnectionId;

use crate::net::Tile;

/// No speech engine could be made (no model, or none built in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptionUnavailable;

/// Makes a speech engine when the person turns captions on. The real app has
/// one only with `captions-whisper`. `start` may be slow (loading a model), so
/// the runner calls it on its own thread, never on the window's.
pub trait CaptionProvider: Send + Sync {
    fn start(&self) -> Result<Box<dyn CaptionEngine>, CaptionUnavailable>;
}

/// Wakes the window when the captions changed. Must be cheap and thread-safe
/// (`egui::Context::request_repaint`).
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// Why captions went off by themselves. The text is fixed and never contains
/// what was said. None of it uses the words reserved for a cast that is over
/// ("ended", "failed", "stopped", "error").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// The engine could not keep up with the sound (RTF above the limit).
    NeedsFasterComputer,
    /// No engine or model is available.
    NoEngine,
    /// The engine returned a problem or panicked.
    EngineProblem,
}

impl Notice {
    /// The sentence shown for this notice.
    pub fn text(self) -> &'static str {
        match self {
            Notice::NeedsFasterComputer => "Captions need a faster computer",
            Notice::NoEngine => "Captions need a speech engine and model",
            Notice::EngineProblem => "Captions are off: the speech engine did not work",
        }
    }
}

/// Whether the captions of one tile are starting, on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The engine is being made.
    Starting,
    On,
    Off,
}

/// What the window shows for one tile. `Debug` prints the line count only.
#[derive(Clone)]
pub struct CaptionState {
    pub phase: Phase,
    pub notice: Option<Notice>,
    /// The newest sanitised lines, at most `CaptionLimits::max_lines`.
    pub lines: Vec<String>,
}

impl fmt::Debug for CaptionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CaptionState({:?}, {:?}, <{} lines>)",
            self.phase,
            self.notice,
            self.lines.len()
        )
    }
}

/// Sizes and limits of one runner. The defaults come from the slice 0
/// measurements of whisper tiny on one idle machine (design note, "Slice 0
/// findings"): not tried while video decodes, so still to be tuned.
#[derive(Clone, Copy)]
pub struct RunnerConfig {
    /// Samples handed to the engine in one call.
    pub window_samples: usize,
    /// New samples between two calls. Below `window_samples` the windows
    /// overlap; the repeated words are dropped by [`Committer`]. Equal to it,
    /// the windows do not overlap.
    pub hop_samples: usize,
    /// Most samples queued between the tap and the engine.
    pub queue_samples: usize,
    /// RMS below this is silence and never reaches the engine.
    pub silence_rms: f32,
    /// How often the engine thread looks at the stop flag while idle.
    pub poll: Duration,
    pub watchdog_window: usize,
    pub rtf_limit: f64,
    pub watchdog_sustain: usize,
    pub limits: CaptionLimits,
    /// Lines are cleared once nothing new was shown for this long, so the band
    /// does not keep the last words on screen after the speaker stops (or the
    /// sender stops sending sound at all).
    pub clear_after: Duration,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            // 5 s windows, a new one every 4 s. Whisper pads every call to 30 s
            // whatever the window, so a short window is the slow way to spend a
            // call: tiny took about 1.6 s per call, RTF 0.8 on 2 s of audio.
            window_samples: 5 * SAMPLE_RATE,
            hop_samples: 4 * SAMPLE_RATE,
            queue_samples: 10 * SAMPLE_RATE,
            silence_rms: 0.005,
            poll: Duration::from_millis(100),
            // The watchdog's RTF is decode time per second of NEW audio (the
            // hop), which is what decides whether the queue grows. 0.7 leaves
            // a margin under 1.0; tiny with English forced measured 0.44, one machine.
            watchdog_window: 3,
            rtf_limit: 0.7,
            watchdog_sustain: 3,
            limits: CaptionLimits::default(),
            // Two hops without a new word: long enough to read two lines.
            clear_after: Duration::from_secs(8),
        }
    }
}

struct Shared {
    queue: Mutex<AudioQueue>,
    wake: Condvar,
    stop: AtomicBool,
    state: Mutex<CaptionState>,
    /// When a line was last added; `None` while the band is empty.
    shown_at: Mutex<Option<Instant>>,
    /// Set when `expire` cleared the band; the engine thread then forgets its
    /// words too, so nothing said lingers in memory after the band is empty.
    expired: AtomicBool,
    repaint: Repaint,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Changes the state unless a stop was asked for. Checked under the state
    /// lock, and `Runner::stop` clears under the same lock after raising the
    /// flag, so a late write can never outlive a stop.
    fn update(&self, change: impl FnOnce(&mut CaptionState)) {
        let mut state = lock(&self.state);
        if self.stopped() {
            return;
        }
        change(&mut state);
        drop(state);
        (self.repaint)();
    }

    /// Clears the lines if nothing new was shown for `clear_after`.
    fn expire(&self, cfg: &RunnerConfig) {
        let mut shown_at = lock(&self.shown_at);
        if shown_at.is_some_and(|t| t.elapsed() >= cfg.clear_after) {
            *shown_at = None;
            drop(shown_at);
            self.expired.store(true, Ordering::SeqCst);
            self.update(|state| state.lines.clear());
        }
    }

    /// Puts the page that is due on the band and keeps the newest lines.
    fn turn_page(&self, pager: &mut Pager, limits: CaptionLimits) {
        let fresh = pager.due(Instant::now());
        if fresh.is_empty() {
            return;
        }
        *lock(&self.shown_at) = Some(Instant::now());
        self.update(|state| {
            let mut all: VecDeque<String> = std::mem::take(&mut state.lines).into();
            all.extend(fresh);
            while all.len() > limits.max_lines.max(1) {
                all.pop_front();
            }
            state.lines = all.into();
        });
    }

    /// Blocks until `need` samples are queued and takes them (the oldest
    /// first), or returns `None` on stop. While it waits it shows the lines
    /// still waiting in `pager` and clears stale ones.
    fn next_samples(&self, need: usize, cfg: &RunnerConfig, pager: &mut Pager) -> Option<Vec<f32>> {
        let mut queue = lock(&self.queue);
        loop {
            if self.stopped() {
                return None;
            }
            self.turn_page(pager, cfg.limits);
            self.expire(cfg);
            if queue.len() >= need {
                return Some(queue.pop(need));
            }
            queue = match self.wake.wait_timeout(queue, cfg.poll) {
                Ok((q, _)) => q,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

/// One caption stream: a named thread which owns the engine.
pub struct Runner {
    shared: Arc<Shared>,
}

impl Runner {
    /// Starts the thread. If the thread cannot be made, the runner is already
    /// off with [`Notice::EngineProblem`].
    pub fn start(
        provider: Arc<dyn CaptionProvider>,
        cfg: RunnerConfig,
        repaint: Repaint,
    ) -> Runner {
        let shared = Arc::new(Shared {
            queue: Mutex::new(AudioQueue::new(cfg.queue_samples)),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            state: Mutex::new(CaptionState {
                phase: Phase::Starting,
                notice: None,
                lines: Vec::new(),
            }),
            shown_at: Mutex::new(None),
            expired: AtomicBool::new(false),
            repaint,
        });
        let worker = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("openplay-captions".into())
            .spawn(move || run(&worker, provider.as_ref(), &cfg));
        if spawned.is_err() {
            let mut state = lock(&shared.state);
            state.phase = Phase::Off;
            state.notice = Some(Notice::EngineProblem);
        }
        // The thread is detached: a decode in progress cannot be interrupted,
        // and the window must never wait for it. It sees the stop flag next.
        Runner { shared }
    }

    /// The callback for `AudioControl::set_caption_tap`. It copies into the
    /// bounded queue and wakes the engine thread; it never waits for the
    /// engine and never grows without bound.
    pub fn tap(&self) -> CaptionTap {
        let shared = Arc::clone(&self.shared);
        Box::new(move |pcm| {
            if shared.stopped() {
                return;
            }
            lock(&shared.queue).push(pcm);
            shared.wake.notify_one();
        })
    }

    /// A copy of what the window shows for this tile.
    pub fn state(&self) -> CaptionState {
        lock(&self.shared.state).clone()
    }

    /// Whether the runner is off, by itself or by [`Runner::stop`].
    pub fn is_off(&self) -> bool {
        lock(&self.shared.state).phase == Phase::Off
    }

    /// Stops the thread (it exits after its current decode) and clears every
    /// line. Safe to call twice.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        {
            let mut state = lock(&self.shared.state);
            state.phase = Phase::Off;
            state.notice = None;
            state.lines.clear();
        }
        {
            let mut queue = lock(&self.shared.queue);
            let all = queue.len();
            queue.drop_oldest(all);
        }
        self.shared.wake.notify_all();
        (self.shared.repaint)();
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The thread body. A panic anywhere in the engine ends in captions off and
/// nothing else; the payload is dropped unread.
fn run(shared: &Shared, provider: &dyn CaptionProvider, cfg: &RunnerConfig) {
    let outcome = catch_unwind(AssertUnwindSafe(|| work(shared, provider, cfg)));
    let notice = match outcome {
        Ok(notice) => notice,
        Err(_) => Some(Notice::EngineProblem),
    };
    if let Some(notice) = notice {
        shared.update(|state| {
            state.phase = Phase::Off;
            state.notice = Some(notice);
            state.lines.clear();
        });
    }
}

/// Returns why captions went off, or `None` when asked to stop.
fn work(shared: &Shared, provider: &dyn CaptionProvider, cfg: &RunnerConfig) -> Option<Notice> {
    let mut engine = match provider.start() {
        Ok(engine) => engine,
        Err(CaptionUnavailable) => return Some(Notice::NoEngine),
    };
    shared.update(|state| state.phase = Phase::On);
    let mut watchdog = RtfWatchdog::new(cfg.watchdog_window, cfg.rtf_limit, cfg.watchdog_sustain);
    let mut committer = Committer::new();
    let mut pager = Pager::new(cfg.limits);
    let hop = cfg.hop_samples.clamp(1, cfg.window_samples);
    // The last `window - hop` samples of the previous window, which the next
    // window starts with.
    let mut carry: Vec<f32> = Vec::new();
    loop {
        let fresh = shared.next_samples(cfg.window_samples - carry.len(), cfg, &mut pager)?;
        if shared.expired.swap(false, Ordering::SeqCst) {
            committer.reset();
        }
        let mut window = std::mem::take(&mut carry);
        window.extend_from_slice(&fresh);
        if hop < window.len() {
            carry = window[hop..].to_vec();
        }
        // The hard gate: a window with no sound in it never reaches the
        // engine, which would invent text for it. After a quiet window the
        // same words may be said again.
        if is_silent(&window, cfg.silence_rms) {
            committer.reset();
            continue;
        }
        let began = Instant::now();
        let segments = match engine.transcribe(&window) {
            Ok(segments) => segments,
            Err(_) => return Some(Notice::EngineProblem),
        };
        let took = began.elapsed();
        pager.add(&new_words(&mut committer, &segments));
        shared.turn_page(&mut pager, cfg.limits);
        match watchdog.record(took, fresh.len()) {
            Verdict::Ok => {}
            Verdict::DropOldest => {
                let mut queue = lock(&shared.queue);
                let half = queue.len() / 2;
                queue.drop_oldest(half);
            }
            Verdict::SwitchOff => return Some(Notice::NeedsFasterComputer),
        }
    }
}

/// The words of one decode that were not shown yet, not sanitised.
fn new_words(committer: &mut Committer, segments: &[Segment]) -> String {
    let said = segments
        .iter()
        .map(Segment::text)
        .collect::<Vec<_>>()
        .join(" ");
    committer.commit(&said)
}

/// Why captions could not be turned on for a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnableError {
    /// The tile has no sound yet (its pipeline does not exist), so there is no
    /// tap to set. Also what an unapproved sender looks like: it has no tile.
    NoSound,
}

struct Active {
    id: ConnectionId,
    audio: AudioControl,
    runner: Runner,
    /// The tap was taken off after the runner went off by itself.
    tap_cleared: bool,
}

impl Active {
    fn release(&self) {
        self.runner.stop();
        self.audio.set_caption_tap(None);
    }
}

/// Holds the one active caption stream. Held by the window; the real app
/// makes one only with `captions-whisper`.
pub struct CaptionHub {
    provider: Arc<dyn CaptionProvider>,
    repaint: Repaint,
    config: RunnerConfig,
    active: Option<Active>,
}

impl CaptionHub {
    /// A hub with the default runner settings.
    pub fn new(provider: Arc<dyn CaptionProvider>, repaint: Repaint) -> Self {
        Self::with_config(provider, repaint, RunnerConfig::default())
    }

    /// A hub with the given runner settings.
    pub fn with_config(
        provider: Arc<dyn CaptionProvider>,
        repaint: Repaint,
        config: RunnerConfig,
    ) -> Self {
        Self {
            provider,
            repaint,
            config,
            active: None,
        }
    }

    /// Turns captions on for `tile`, moving them from any other tile. Only a
    /// tile can be passed, and a tile exists only once the sender is let in.
    pub fn enable(&mut self, tile: &Tile) -> Result<(), EnableError> {
        let audio = tile.audio.clone().ok_or(EnableError::NoSound)?;
        self.release();
        let runner = Runner::start(
            Arc::clone(&self.provider),
            self.config,
            Arc::clone(&self.repaint),
        );
        audio.set_caption_tap(Some(runner.tap()));
        self.active = Some(Active {
            id: tile.id,
            audio,
            runner,
            tap_cleared: false,
        });
        Ok(())
    }

    /// Turns captions off for `id`. Another tile's captions are not touched.
    pub fn disable(&mut self, id: ConnectionId) {
        if self.active.as_ref().is_some_and(|a| a.id == id) {
            self.release();
        }
    }

    /// Whether captions are on (or starting) for `id`.
    pub fn is_on(&self, id: ConnectionId) -> bool {
        self.state(id).is_some_and(|s| s.phase != Phase::Off)
    }

    /// What to draw for `id`, or `None` if it has no caption state.
    pub fn state(&self, id: ConnectionId) -> Option<CaptionState> {
        self.active
            .as_ref()
            .filter(|a| a.id == id)
            .map(|a| a.runner.state())
    }

    /// Keeps the hub in step with the tiles on screen. Call once a frame. A
    /// tile which is gone loses its captions; every other tile keeps its own.
    /// A runner which went off by itself gets its tap taken off, so the valve
    /// closes.
    pub fn sync(&mut self, tiles: &[Tile]) {
        let gone = self
            .active
            .as_ref()
            .is_some_and(|a| !tiles.iter().any(|t| t.id == a.id));
        if gone {
            self.release();
            return;
        }
        if let Some(active) = &mut self.active {
            if !active.tap_cleared && active.runner.is_off() {
                active.audio.set_caption_tap(None);
                active.tap_cleared = true;
            }
        }
    }

    fn release(&mut self) {
        if let Some(active) = self.active.take() {
            active.release();
        }
    }

    #[cfg(test)]
    pub(crate) fn tap_of(&self, id: ConnectionId) -> Option<CaptionTap> {
        self.active
            .as_ref()
            .filter(|a| a.id == id)
            .map(|a| a.runner.tap())
    }
}

impl Drop for CaptionHub {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openplay_captions::FakeEngine;
    use openplay_captions::{EngineError, Segment};
    use std::sync::atomic::AtomicUsize;

    const WINDOW: usize = 1600;

    fn cfg() -> RunnerConfig {
        RunnerConfig {
            window_samples: WINDOW,
            hop_samples: WINDOW,
            queue_samples: 4 * WINDOW,
            silence_rms: 0.01,
            poll: Duration::from_millis(5),
            watchdog_window: 8,
            rtf_limit: 1.0,
            watchdog_sustain: 3,
            limits: CaptionLimits::default(),
            clear_after: Duration::from_secs(60),
        }
    }

    /// Wraps a `FakeEngine` and shares what it saw with the test.
    struct Probe {
        inner: FakeEngine,
        fed: Arc<Mutex<Vec<f32>>>,
        calls: Arc<AtomicUsize>,
        sleep: Duration,
        panic: bool,
    }

    impl CaptionEngine for Probe {
        fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            lock(&self.fed).extend_from_slice(pcm);
            if self.panic {
                panic!("engine blew up");
            }
            std::thread::sleep(self.sleep);
            self.inner.transcribe(pcm)
        }
    }

    type Make = Box<dyn Fn() -> Result<Box<dyn CaptionEngine>, CaptionUnavailable> + Send + Sync>;

    struct TestProvider {
        make: Make,
        starts: AtomicUsize,
    }

    impl CaptionProvider for TestProvider {
        fn start(&self) -> Result<Box<dyn CaptionEngine>, CaptionUnavailable> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            (self.make)()
        }
    }

    struct Rig {
        provider: Arc<TestProvider>,
        fed: Arc<Mutex<Vec<f32>>>,
        calls: Arc<AtomicUsize>,
    }

    fn rig(inner: impl Fn() -> FakeEngine + Send + Sync + 'static, sleep: Duration) -> Rig {
        rig_with(inner, sleep, false)
    }

    fn rig_with(
        inner: impl Fn() -> FakeEngine + Send + Sync + 'static,
        sleep: Duration,
        panic: bool,
    ) -> Rig {
        let fed = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (f, c) = (Arc::clone(&fed), Arc::clone(&calls));
        let make: Make = Box::new(move || {
            Ok(Box::new(Probe {
                inner: inner(),
                fed: Arc::clone(&f),
                calls: Arc::clone(&c),
                sleep,
                panic,
            }))
        });
        Rig {
            provider: Arc::new(TestProvider {
                make,
                starts: AtomicUsize::new(0),
            }),
            fed,
            calls,
        }
    }

    fn quiet_repaint() -> Repaint {
        Arc::new(|| {})
    }

    /// Waits up to five seconds for `cond`.
    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `n` loud samples; each value is distinct so order can be checked.
    fn loud(from: usize, n: usize) -> Vec<f32> {
        (from..from + n).map(|i| 0.1 + i as f32 * 1e-5).collect()
    }

    fn start(r: &Rig) -> Runner {
        Runner::start(r.provider.clone(), cfg(), quiet_repaint())
    }

    #[test]
    fn the_engine_sees_exactly_the_loud_windows_in_order() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let runner = start(&r);
        let tap = runner.tap();
        wait_for("engine", || runner.state().phase == Phase::On);
        let mut want = Vec::new();
        for i in 0..3 {
            let w = loud(i * WINDOW, WINDOW);
            want.extend_from_slice(&w);
            tap(&w);
            // Silence between loud windows never reaches the engine.
            tap(&vec![0.0; WINDOW]);
            wait_for("a decode", || lock(&r.fed).len() == want.len());
        }
        assert_eq!(*lock(&r.fed), want);
        assert_eq!(r.calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn silence_alone_never_calls_the_engine() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let runner = start(&r);
        let tap = runner.tap();
        wait_for("engine", || runner.state().phase == Phase::On);
        for _ in 0..10 {
            tap(&vec![0.0; WINDOW]);
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(r.calls.load(Ordering::SeqCst), 0);
    }

    /// The engine is not yet up while audio arrives, so the queue fills. The
    /// oldest audio is the part lost.
    #[test]
    fn overflow_drops_the_oldest_audio() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let fed = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (g, f, c) = (Arc::clone(&gate), Arc::clone(&fed), Arc::clone(&calls));
        let make: Make = Box::new(move || {
            let (open, cv) = &*g;
            let mut open = lock(open);
            while !*open {
                open = cv.wait(open).unwrap();
            }
            Ok(Box::new(Probe {
                inner: FakeEngine::new(),
                fed: Arc::clone(&f),
                calls: Arc::clone(&c),
                sleep: Duration::ZERO,
                panic: false,
            }))
        });
        let provider = Arc::new(TestProvider {
            make,
            starts: AtomicUsize::new(0),
        });
        let runner = Runner::start(provider, cfg(), quiet_repaint());
        let tap = runner.tap();
        let all = loud(0, 10 * WINDOW);
        // As the real tap delivers it: many small pushes, not one big one.
        for chunk in all.chunks(WINDOW / 2) {
            tap(chunk);
        }
        {
            *lock(&gate.0) = true;
            gate.1.notify_all();
        }
        let newest = &all[all.len() - 4 * WINDOW..];
        wait_for("four windows", || lock(&fed).len() == newest.len());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(lock(&fed).as_slice(), newest);
    }

    #[test]
    fn a_slow_engine_never_blocks_the_producer() {
        let r = rig(FakeEngine::new, Duration::from_secs(2));
        let runner = start(&r);
        let tap = runner.tap();
        tap(&loud(0, WINDOW));
        wait_for("the engine to be busy", || {
            r.calls.load(Ordering::SeqCst) == 1
        });
        let began = Instant::now();
        for i in 0..2000 {
            tap(&loud(i, 160));
        }
        assert!(
            began.elapsed() < Duration::from_millis(800),
            "the tap waited for the engine: {:?}",
            began.elapsed()
        );
        assert!(lock(&runner.shared.queue).len() <= 4 * WINDOW);
    }

    #[test]
    fn text_is_sanitised_and_capped() {
        let nasty = "a\u{202E}b\u{0007}c\nd ".to_string() + &"word ".repeat(60);
        let r = rig(
            move || FakeEngine::new().on_samples(WINDOW, &[nasty.as_str()]),
            Duration::ZERO,
        );
        let runner = start(&r);
        runner.tap()(&loud(0, WINDOW));
        wait_for("lines", || !runner.state().lines.is_empty());
        let lines = runner.state().lines;
        assert!(lines.len() <= 2, "{} lines", lines.len());
        for line in &lines {
            assert!(line.chars().count() <= 42);
            assert!(!line.chars().any(|c| c.is_control() || c == '\u{202E}'));
        }
    }

    #[test]
    fn toggling_off_clears_the_lines() {
        let r = rig(
            || FakeEngine::new().on_samples(WINDOW, &["hello there"]),
            Duration::ZERO,
        );
        let runner = start(&r);
        runner.tap()(&loud(0, WINDOW));
        wait_for("lines", || !runner.state().lines.is_empty());
        runner.stop();
        let s = runner.state();
        assert!(s.lines.is_empty() && s.phase == Phase::Off && s.notice.is_none());
        // A late sample after the stop is ignored.
        runner.tap()(&loud(0, WINDOW));
        std::thread::sleep(Duration::from_millis(50));
        assert!(runner.state().lines.is_empty());
    }

    #[test]
    fn the_band_empties_when_nothing_new_is_said() {
        let r = rig(
            || FakeEngine::new().on_samples(WINDOW, &["hello there"]),
            Duration::ZERO,
        );
        let config = RunnerConfig {
            clear_after: Duration::from_millis(200),
            ..cfg()
        };
        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        runner.tap()(&loud(0, WINDOW));
        wait_for("lines", || !runner.state().lines.is_empty());
        // No more sound at all: the sender went quiet or stopped sending it.
        wait_for("the band to empty", || runner.state().lines.is_empty());
        assert_eq!(runner.state().phase, Phase::On, "captions stay on");
        // The words were forgotten with the band, so the same ones show again.
        runner.tap()(&loud(WINDOW, WINDOW));
        wait_for("the words again", || !runner.state().lines.is_empty());
    }

    #[test]
    fn an_engine_panic_turns_captions_off_and_nothing_else() {
        let r = rig_with(FakeEngine::new, Duration::ZERO, true);
        let runner = start(&r);
        runner.tap()(&loud(0, WINDOW));
        wait_for("off", || runner.is_off());
        let s = runner.state();
        assert_eq!(s.notice, Some(Notice::EngineProblem));
        assert!(s.lines.is_empty());
        // The tap still returns at once, and the process is still here.
        runner.tap()(&loud(0, WINDOW));
    }

    #[test]
    fn a_failing_engine_turns_captions_off() {
        let r = rig(|| FakeEngine::new().fail_on_samples(WINDOW), Duration::ZERO);
        let runner = start(&r);
        runner.tap()(&loud(0, WINDOW));
        wait_for("off", || runner.is_off());
        assert_eq!(runner.state().notice, Some(Notice::EngineProblem));
    }

    #[test]
    fn a_watchdog_trip_switches_off_with_the_faster_computer_text() {
        let r = rig(FakeEngine::new, Duration::from_millis(250));
        let config = RunnerConfig {
            watchdog_window: 1,
            watchdog_sustain: 2,
            ..cfg()
        };
        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        let tap = runner.tap();
        for i in 0..6 {
            tap(&loud(i * WINDOW, WINDOW));
        }
        wait_for("trip", || runner.is_off());
        let s = runner.state();
        assert_eq!(s.notice, Some(Notice::NeedsFasterComputer));
        assert_eq!(s.notice.unwrap().text(), "Captions need a faster computer");
        assert!(s.lines.is_empty());
    }

    #[test]
    fn the_defaults_are_the_measured_numbers() {
        let c = RunnerConfig::default();
        assert_eq!(c.window_samples, 5 * SAMPLE_RATE);
        assert_eq!(c.hop_samples, 4 * SAMPLE_RATE);
        assert!(c.hop_samples < c.window_samples && c.window_samples <= c.queue_samples);
        assert!((c.rtf_limit - 0.7).abs() < 1e-9);
        assert_eq!(c.silence_rms, 0.005);
    }

    /// Windows overlap: each call after the first is the last `WINDOW - HOP`
    /// samples of the one before plus `HOP` new ones, in order.
    #[test]
    fn windows_slide_by_the_hop_and_overlap() {
        const HOP: usize = WINDOW / 2;
        let r = rig(FakeEngine::new, Duration::ZERO);
        let config = RunnerConfig {
            hop_samples: HOP,
            ..cfg()
        };
        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        let tap = runner.tap();
        wait_for("engine", || runner.state().phase == Phase::On);
        let all = loud(0, WINDOW + 3 * HOP);
        // Not a full window yet: no call.
        tap(&all[..WINDOW - 1]);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(r.calls.load(Ordering::SeqCst), 0);
        tap(&all[WINDOW - 1..WINDOW]);
        wait_for("first window", || r.calls.load(Ordering::SeqCst) == 1);
        // Half a hop is still not enough for the next one.
        tap(&all[WINDOW..WINDOW + HOP - 1]);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(r.calls.load(Ordering::SeqCst), 1);
        tap(&all[WINDOW + HOP - 1..]);
        wait_for("all windows", || r.calls.load(Ordering::SeqCst) == 4);
        let mut want = Vec::new();
        for i in 0..4 {
            want.extend_from_slice(&all[i * HOP..i * HOP + WINDOW]);
        }
        assert_eq!(*lock(&r.fed), want);
    }

    #[test]
    fn a_window_overlap_does_not_repeat_the_same_words() {
        let r = rig(
            || FakeEngine::new().on_samples(WINDOW, &["we hold these truths"]),
            Duration::ZERO,
        );
        let runner = start(&r);
        let tap = runner.tap();
        for i in 0..3 {
            tap(&loud(i * WINDOW, WINDOW));
            wait_for("a decode", || r.calls.load(Ordering::SeqCst) == i + 1);
        }
        wait_for("text", || !runner.state().lines.is_empty());
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(runner.state().lines, vec!["we hold these truths"]);
    }

    #[test]
    fn after_a_quiet_window_the_same_words_may_come_again() {
        let r = rig(
            || FakeEngine::new().on_samples(WINDOW, &["thank you"]),
            Duration::ZERO,
        );
        let runner = start(&r);
        let tap = runner.tap();
        tap(&loud(0, WINDOW));
        wait_for("first", || r.calls.load(Ordering::SeqCst) == 1);
        tap(&vec![0.0; WINDOW]);
        std::thread::sleep(Duration::from_millis(60));
        tap(&loud(WINDOW, WINDOW));
        wait_for("second", || r.calls.load(Ordering::SeqCst) == 2);
        wait_for("both", || runner.state().lines.len() == 2);
    }

    const SPEECH: &str = "And so, my fellow Americans, ask not what your country can do \
                          for you. Ask what you can do for your country.";

    /// Hears the words of [`SPEECH`] spread evenly over `speech` samples. Every
    /// sample holds its own position, so the engine knows which part of the
    /// speech it was given and answers with the words wholly inside it.
    struct Listener {
        speech: usize,
    }

    const STEP: f32 = 1e-6;

    fn spoken(speech: usize) -> Vec<f32> {
        (0..speech).map(|i| 0.1 + i as f32 * STEP).collect()
    }

    impl CaptionEngine for Listener {
        fn transcribe(&mut self, pcm: &[f32]) -> Result<Vec<Segment>, EngineError> {
            let at = |s: &f32| ((s - 0.1) / STEP).round() as usize;
            let mut heard = pcm.iter().filter(|s| **s > 0.0).map(at);
            let Some(from) = heard.next() else {
                return Ok(Vec::new());
            };
            let to = heard.next_back().unwrap_or(from) + 1;
            let words: Vec<&str> = SPEECH.split_whitespace().collect();
            let n = words.len();
            let inside: Vec<&str> = (0..n)
                .filter(|i| i * self.speech / n >= from && (i + 1) * self.speech / n <= to)
                .map(|i| words[i])
                .collect();
            Ok(vec![Segment::new(inside.join(" "))])
        }
    }

    /// Runs `pcm` through a runner with the real window sizes and returns every
    /// line the band ever showed, in order, once `done` says so or after 5 s.
    fn every_line_shown(speech: usize, pcm: &[f32], done: impl Fn(&str) -> bool) -> String {
        let provider = Arc::new(TestProvider {
            make: Box::new(move || Ok(Box::new(Listener { speech }))),
            starts: AtomicUsize::new(0),
        });
        // The repaint hook runs on the engine thread after every change, so no
        // state of the band is missed, however short.
        let band: Arc<std::sync::OnceLock<std::sync::Weak<Shared>>> = Arc::default();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let (b, s) = (Arc::clone(&band), Arc::clone(&seen));
        let repaint: Repaint = Arc::new(move || {
            let Some(shared) = b.get().and_then(std::sync::Weak::upgrade) else {
                return;
            };
            let lines = lock(&shared.state).lines.clone();
            assert!(lines.len() <= CaptionLimits::default().max_lines);
            let mut seen = lock(&s);
            for line in lines {
                if !seen.contains(&line) {
                    seen.push(line);
                }
            }
        });
        let runner = Runner::start(provider, RunnerConfig::default(), repaint);
        band.set(Arc::downgrade(&runner.shared)).unwrap();
        runner.tap()(pcm);
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && !done(&lock(&seen).join(" ")) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Time for a repeat to show up, if there is one.
        std::thread::sleep(Duration::from_millis(100));
        assert!(runner.state().notice.is_none());
        let all = lock(&seen).join(" ");
        all
    }

    /// Speech then silence, the speech reaching 0.3 to 3 s into the second
    /// window: every word is on the band once, first and last ones included.
    #[test]
    fn every_word_is_shown_once_wherever_the_speech_ends() {
        let mut wrong = Vec::new();
        for tenths in [3, 10, 20, 30] {
            let speech = 4 * SAMPLE_RATE + tenths * SAMPLE_RATE / 10;
            let mut pcm = spoken(speech);
            pcm.resize(9 * SAMPLE_RATE, 0.0);
            let shown = every_line_shown(speech, &pcm, |s| s == SPEECH);
            if shown != SPEECH {
                wrong.push(format!("speech ends {tenths}/10 s in: {shown:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Text longer than the band: its last lines wait, and neither turning
    /// captions off nor the clearing time leaves any of it behind.
    #[test]
    fn waiting_lines_are_shown_then_cleared_and_dropped_on_stop() {
        let long = "word ".repeat(20) + "last";
        let r = rig(
            move || FakeEngine::new().on_samples(WINDOW, &[long.as_str()]),
            Duration::ZERO,
        );
        let config = RunnerConfig {
            clear_after: Duration::from_millis(2_500),
            ..cfg()
        };
        let has_last = |r: &Runner| r.state().lines.iter().any(|l| l.ends_with("last"));

        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        runner.tap()(&loud(0, WINDOW));
        wait_for("the first page", || runner.state().lines.len() == 2);
        assert!(!has_last(&runner), "the end waits for the beginning");
        wait_for("the last line", || has_last(&runner));
        wait_for("the band to empty", || runner.state().lines.is_empty());

        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        runner.tap()(&loud(0, WINDOW));
        wait_for("the first page", || runner.state().lines.len() == 2);
        runner.stop();
        std::thread::sleep(Duration::from_millis(2_300));
        assert!(runner.state().lines.is_empty());
    }

    /// Sustained overload first drops the oldest queued audio, and only then
    /// switches off. Eight windows are queued at once and the engine is slow:
    /// each slow decode throws away the oldest half of what is still queued,
    /// so the second window decoded is not the second one that was queued.
    #[test]
    fn overload_drops_the_oldest_audio_before_switching_off() {
        let r = rig(FakeEngine::new, Duration::from_millis(250));
        let config = RunnerConfig {
            watchdog_window: 1,
            watchdog_sustain: 3,
            queue_samples: 8 * WINDOW,
            ..cfg()
        };
        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        let all = loud(0, 8 * WINDOW);
        runner.tap()(&all);
        wait_for("trip", || runner.is_off());
        assert_eq!(runner.state().notice, Some(Notice::NeedsFasterComputer));
        let fed = lock(&r.fed).clone();
        assert_eq!(fed.len(), 3 * WINDOW, "three decodes, then off");
        assert_eq!(fed[..WINDOW], all[..WINDOW]);
        // Without the drops the second decode would be queued window 2.
        assert_ne!(fed[WINDOW..2 * WINDOW], all[WINDOW..2 * WINDOW]);
        // And what was fed is still in order: newer audio only.
        assert!(fed[WINDOW] > all[WINDOW]);
    }

    /// The watchdog's rate is decode time per second of NEW audio (the hop),
    /// not of the whole window: a decode as long as the hop is already 1.0.
    #[test]
    fn the_watchdog_judges_by_new_audio_not_the_window() {
        const HOP: usize = WINDOW / 4;
        let r = rig(FakeEngine::new, Duration::from_millis(120));
        // Decode 0.12 s: 0.12 / 0.1 s window = 1.2 would trip on the window, but
        // against a 0.025 s hop it is far higher. The limit is set between.
        let config = RunnerConfig {
            hop_samples: HOP,
            watchdog_window: 1,
            watchdog_sustain: 1,
            rtf_limit: 2.0,
            ..cfg()
        };
        let runner = Runner::start(r.provider.clone(), config, quiet_repaint());
        let tap = runner.tap();
        tap(&loud(0, WINDOW));
        tap(&loud(WINDOW, HOP));
        wait_for("trip on the hop", || runner.is_off());
        assert_eq!(runner.state().notice, Some(Notice::NeedsFasterComputer));
    }

    #[test]
    fn no_engine_says_so() {
        let provider = Arc::new(TestProvider {
            make: Box::new(|| Err(CaptionUnavailable)),
            starts: AtomicUsize::new(0),
        });
        let runner = Runner::start(provider, cfg(), quiet_repaint());
        wait_for("off", || runner.is_off());
        assert_eq!(runner.state().notice, Some(Notice::NoEngine));
    }

    #[test]
    fn notices_never_use_the_words_of_a_finished_cast() {
        for n in [
            Notice::NeedsFasterComputer,
            Notice::NoEngine,
            Notice::EngineProblem,
        ] {
            let t = n.text().to_lowercase();
            for bad in ["ended", "failed", "stopped", "error"] {
                assert!(!t.contains(bad), "{t}");
            }
        }
    }

    #[test]
    fn debug_of_the_state_has_no_text() {
        let s = CaptionState {
            phase: Phase::On,
            notice: None,
            lines: vec!["SECRETMARKER".into()],
        };
        assert!(!format!("{s:?}").contains("SECRETMARKER"));
    }

    /// Design note, section 11: no logging, files, clipboard or network in the
    /// caption code. Scans the non-test code of both caption files.
    #[test]
    fn caption_sources_have_no_logging_files_clipboard_or_network() {
        let banned = [
            "tracing",
            "println!",
            "eprintln!",
            "dbg!",
            "log::",
            "print!(",
            "std::fs",
            "File::",
            "temp_dir",
            "copy_text",
            "clipboard",
            "TcpStream",
            "UdpSocket",
            "reqwest",
            "tokio",
            "serde",
            "write!(f, \"{:?}\"",
        ];
        for (name, src) in [
            ("captions.rs", include_str!("captions.rs")),
            ("window/captions.rs", include_str!("window/captions.rs")),
            ("captions_model.rs", include_str!("captions_model.rs")),
            ("captions_whisper.rs", include_str!("captions_whisper.rs")),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap();
            for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for b in banned {
                    assert!(!line.contains(b), "{name}: `{b}` in `{line}`");
                }
            }
        }
    }

    // ---- the hub ----

    fn tile(id: u64, sound: bool) -> Tile {
        Tile {
            id: ConnectionId::for_test(id),
            sender_name: format!("sender {id}"),
            connected: true,
            frame: Arc::new(Mutex::new(Default::default())),
            counters: None,
            audio_only: false,
            audio: sound.then(AudioControl::default),
            files_only: false,
        }
    }

    fn hub(r: &Rig) -> CaptionHub {
        CaptionHub::with_config(r.provider.clone(), quiet_repaint(), cfg())
    }

    #[test]
    fn a_tile_without_sound_gets_no_tap_and_no_engine_call() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let mut hub = hub(&r);
        let t = tile(1, false);
        assert_eq!(hub.enable(&t), Err(EnableError::NoSound));
        hub.sync(std::slice::from_ref(&t));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!hub.is_on(t.id));
        assert!(hub.state(t.id).is_none());
        assert_eq!(r.provider.starts.load(Ordering::SeqCst), 0);
        assert_eq!(r.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn captions_are_off_until_asked_for() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let mut hub = hub(&r);
        let t = tile(1, true);
        hub.sync(std::slice::from_ref(&t));
        assert!(!hub.is_on(t.id));
        assert_eq!(r.provider.starts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn turning_it_on_for_another_tile_moves_it() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let mut hub = hub(&r);
        let (a, b) = (tile(1, true), tile(2, true));
        hub.enable(&a).unwrap();
        let tap_a = hub.tap_of(a.id).unwrap();
        hub.enable(&b).unwrap();
        assert!(!hub.is_on(a.id) && hub.state(a.id).is_none());
        assert!(hub.is_on(b.id));
        // The old tap is dead: its audio never reaches an engine.
        tap_a(&loud(0, 2 * WINDOW));
        hub.tap_of(b.id).unwrap()(&loud(0, WINDOW));
        wait_for("b decode", || lock(&r.fed).len() == WINDOW);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(lock(&r.fed).len(), WINDOW);
    }

    #[test]
    fn removing_one_tile_leaves_the_others_captions() {
        let r = rig(FakeEngine::new, Duration::ZERO);
        let mut hub = hub(&r);
        let (a, b) = (tile(1, true), tile(2, true));
        hub.enable(&b).unwrap();
        // A goes away; B is the one with captions and keeps them.
        hub.sync(std::slice::from_ref(&b));
        assert!(hub.is_on(b.id));
        hub.disable(a.id);
        assert!(hub.is_on(b.id), "disabling A turned B's captions off");
        // Now B goes away: its state goes with it.
        hub.sync(std::slice::from_ref(&a));
        assert!(hub.state(b.id).is_none());
        assert!(!hub.is_on(b.id));
    }

    #[test]
    fn a_tripped_runner_keeps_its_notice_and_the_toggle_reads_off() {
        let provider = Arc::new(TestProvider {
            make: Box::new(|| Err(CaptionUnavailable)),
            starts: AtomicUsize::new(0),
        });
        let mut hub = CaptionHub::with_config(provider, quiet_repaint(), cfg());
        let t = tile(1, true);
        hub.enable(&t).unwrap();
        wait_for("notice", || {
            hub.state(t.id).is_some_and(|s| s.phase == Phase::Off)
        });
        hub.sync(std::slice::from_ref(&t));
        assert!(!hub.is_on(t.id));
        assert_eq!(hub.state(t.id).unwrap().notice, Some(Notice::NoEngine));
    }
}
