//! Live captions of one cast's sound (slice 3 of #117, `docs/live-captions-design.md`).
//!
//! Built only with the `captions` feature, and dormant even then: the app has
//! no [`CaptionProvider`] (no speech engine is approved or shipped), so no
//! caption control is ever shown. Tests inject a provider that returns a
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
//! test (`tests/captions_hygiene.rs`) scans the source.

use std::collections::VecDeque;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use openplay_captions::{
    is_silent, sanitise_caption, AudioQueue, CaptionEngine, CaptionLimits, RtfWatchdog, Segment,
    Verdict, SAMPLE_RATE,
};
use openplay_pipeline::{AudioControl, CaptionTap};
use openplay_signaling::ConnectionId;

use crate::net::Tile;

/// No speech engine could be made (no model, or none built in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptionUnavailable;

/// Makes a speech engine when the person turns captions on. The real app has
/// none in this slice. `start` may be slow (loading a model), so the runner
/// calls it on its own thread, never on the window's.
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
    pub fn text(self) -> &'static str {
        match self {
            Notice::NeedsFasterComputer => "Captions need a faster computer",
            Notice::NoEngine => "Captions need a speech engine and model",
            Notice::EngineProblem => "Captions are off: the speech engine did not work",
        }
    }
}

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

/// Sizes and limits of one runner. The numbers are untuned guesses until a
/// real engine exists (design note, section 8): UNKNOWN what suits whisper.
#[derive(Clone, Copy)]
pub struct RunnerConfig {
    /// Samples handed to the engine in one call.
    pub window_samples: usize,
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
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            window_samples: 2 * SAMPLE_RATE,
            queue_samples: 10 * SAMPLE_RATE,
            silence_rms: 0.005,
            poll: Duration::from_millis(100),
            watchdog_window: 3,
            rtf_limit: 1.0,
            watchdog_sustain: 3,
            limits: CaptionLimits::default(),
        }
    }
}

struct Shared {
    queue: Mutex<AudioQueue>,
    wake: Condvar,
    stop: AtomicBool,
    state: Mutex<CaptionState>,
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

    /// Blocks until a full window is queued, or returns `None` on stop.
    fn next_window(&self, cfg: &RunnerConfig) -> Option<Vec<f32>> {
        let mut queue = lock(&self.queue);
        loop {
            if self.stopped() {
                return None;
            }
            if queue.len() >= cfg.window_samples {
                return Some(queue.pop(cfg.window_samples));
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
    loop {
        let window = shared.next_window(cfg)?;
        if is_silent(&window, cfg.silence_rms) {
            continue;
        }
        let began = Instant::now();
        let segments = match engine.transcribe(&window) {
            Ok(segments) => segments,
            Err(_) => return Some(Notice::EngineProblem),
        };
        let took = began.elapsed();
        show(shared, &segments, cfg.limits);
        match watchdog.record(took, window.len()) {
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

/// Sanitises the model's text and keeps the newest lines.
fn show(shared: &Shared, segments: &[Segment], limits: CaptionLimits) {
    let fresh: Vec<String> = segments
        .iter()
        .filter_map(|s| sanitise_caption(s.text(), limits))
        .flat_map(|text| text.lines().to_vec())
        .collect();
    if fresh.is_empty() {
        return;
    }
    shared.update(|state| {
        let mut all: VecDeque<String> = std::mem::take(&mut state.lines).into();
        all.extend(fresh);
        while all.len() > limits.max_lines.max(1) {
            all.pop_front();
        }
        state.lines = all.into();
    });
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
/// makes none (no provider).
pub struct CaptionHub {
    provider: Arc<dyn CaptionProvider>,
    repaint: Repaint,
    config: RunnerConfig,
    active: Option<Active>,
}

impl CaptionHub {
    pub fn new(provider: Arc<dyn CaptionProvider>, repaint: Repaint) -> Self {
        Self::with_config(provider, repaint, RunnerConfig::default())
    }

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
            queue_samples: 4 * WINDOW,
            silence_rms: 0.01,
            poll: Duration::from_millis(5),
            watchdog_window: 8,
            rtf_limit: 1.0,
            watchdog_sustain: 3,
            limits: CaptionLimits::default(),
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
        tap(&all);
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
