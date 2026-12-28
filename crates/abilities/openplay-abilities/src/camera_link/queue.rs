//! Frames between the phone and the virtual camera: a bounded drop-oldest
//! queue with counters, and a watchdog on size, rate and stalls.

use std::collections::VecDeque;

use thiserror::Error;

use super::params::StreamParams;
use crate::input::Millis;

/// One encoded access unit. Its bytes are never printed.
pub struct Frame {
    bytes: Vec<u8>,
}

impl Frame {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Frame { .. }")
    }
}

/// What a [`FrameQueue`] has counted since it was made.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueueCounters {
    pub pushed: u64,
    pub delivered: u64,
    /// Oldest frames thrown away because the queue was full.
    pub dropped_oldest: u64,
}

/// Holds at most `capacity` frames. When full the oldest is dropped, because a
/// camera wants the newest picture, and the drop is counted.
#[derive(Debug)]
pub struct FrameQueue {
    frames: VecDeque<Frame>,
    capacity: usize,
    counters: QueueCounters,
}

impl FrameQueue {
    /// A capacity of 0 is raised to 1.
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            capacity: capacity.max(1),
            counters: QueueCounters::default(),
        }
    }
    /// Adds a frame. When the queue is full the oldest one is dropped and counted.
    pub fn push(&mut self, frame: Frame) {
        self.counters.pushed += 1;
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
            self.counters.dropped_oldest += 1;
        }
        self.frames.push_back(frame);
    }
    /// Takes the oldest frame and counts it as delivered.
    pub fn pop(&mut self) -> Option<Frame> {
        let f = self.frames.pop_front()?;
        self.counters.delivered += 1;
        Some(f)
    }
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
    pub fn counters(&self) -> QueueCounters {
        self.counters
    }
    /// Drops what is queued (not counted as delivered). Counters stay.
    pub fn clear(&mut self) {
        self.frames.clear();
    }
}

/// The limits a [`Watchdog`] applies to a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchdogConfig {
    /// No accepted frame for this long: the stream is stalled.
    pub stall_ms: u64,
    /// Largest encoded frame accepted.
    pub max_frame_bytes: usize,
    /// This many refused frames in a row end the stream.
    pub max_bad_in_row: u32,
}

impl Default for WatchdogConfig {
    fn default() -> Self {
        Self {
            stall_ms: 3_000,
            max_frame_bytes: 4 * 1024 * 1024,
            max_bad_in_row: 30,
        }
    }
}

/// Why one frame was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FrameRefused {
    #[error("the frame is empty")]
    Empty,
    #[error("the frame is larger than the limit")]
    TooLarge,
    #[error("frames are arriving faster than the announced frame rate allows")]
    TooFast,
}

/// Checks each frame against the announced stream. Rate: at most `2 * fps`
/// frames in any fixed one-second window.
#[derive(Debug)]
pub struct Watchdog {
    cfg: WatchdogConfig,
    max_per_window: u32,
    last_ok: Millis,
    window_start: Millis,
    in_window: u32,
    bad_in_row: u32,
    pub refused_empty: u64,
    pub refused_large: u64,
    pub refused_fast: u64,
}

impl Watchdog {
    pub fn new(cfg: WatchdogConfig, params: &StreamParams, now: Millis) -> Self {
        Self {
            cfg,
            max_per_window: params.fps().saturating_mul(2),
            last_ok: now,
            window_start: now,
            in_window: 0,
            bad_in_row: 0,
            refused_empty: 0,
            refused_large: 0,
            refused_fast: 0,
        }
    }

    /// Judge one frame of `len` bytes arriving at `now`.
    pub fn admit(&mut self, len: usize, now: Millis) -> Result<(), FrameRefused> {
        let verdict = self.judge(len, now);
        match verdict {
            Ok(()) => {
                self.bad_in_row = 0;
                self.last_ok = now;
            }
            Err(e) => {
                self.bad_in_row = self.bad_in_row.saturating_add(1);
                match e {
                    FrameRefused::Empty => self.refused_empty += 1,
                    FrameRefused::TooLarge => self.refused_large += 1,
                    FrameRefused::TooFast => self.refused_fast += 1,
                }
            }
        }
        verdict
    }

    fn judge(&mut self, len: usize, now: Millis) -> Result<(), FrameRefused> {
        if len == 0 {
            return Err(FrameRefused::Empty);
        }
        if len > self.cfg.max_frame_bytes {
            return Err(FrameRefused::TooLarge);
        }
        if now.since(self.window_start) >= 1_000 {
            self.window_start = now;
            self.in_window = 0;
        }
        if self.in_window >= self.max_per_window {
            return Err(FrameRefused::TooFast);
        }
        self.in_window += 1;
        Ok(())
    }

    /// Too many refused frames in a row.
    pub fn is_misbehaving(&self) -> bool {
        self.bad_in_row >= self.cfg.max_bad_in_row
    }

    /// No accepted frame for `stall_ms`. A clock that went backwards is not a stall.
    pub fn is_stalled(&self, now: Millis) -> bool {
        now.since(self.last_ok) >= self.cfg.stall_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dog(fps: u32) -> Watchdog {
        let p = StreamParams::new("h264", 1280, 720, fps, 4000).unwrap();
        Watchdog::new(WatchdogConfig::default(), &p, Millis(0))
    }

    #[test]
    fn queue_drops_the_oldest_and_counts() {
        let mut q = FrameQueue::new(2);
        for b in 1..=3u8 {
            q.push(Frame::new(vec![b]));
        }
        assert_eq!(q.len(), 2);
        assert_eq!(q.counters().dropped_oldest, 1);
        assert_eq!(q.pop().unwrap().bytes(), &[2]);
        assert_eq!(q.pop().unwrap().bytes(), &[3]);
        assert!(q.pop().is_none());
        let c = q.counters();
        assert_eq!((c.pushed, c.delivered), (3, 2));
    }

    #[test]
    fn queue_never_grows_past_capacity() {
        let mut q = FrameQueue::new(0);
        for _ in 0..100 {
            q.push(Frame::new(vec![1]));
        }
        assert_eq!(q.len(), 1);
        assert_eq!(q.counters().dropped_oldest, 99);
    }

    #[test]
    fn frame_debug_shows_no_bytes() {
        let s = format!("{:?}", Frame::new(b"SECRETPIXELS".to_vec()));
        assert!(!s.contains("SECRET") && !s.contains("83"));
    }

    #[test]
    fn refuses_empty_and_oversized_frames() {
        let mut w = dog(30);
        assert_eq!(w.admit(0, Millis(1)), Err(FrameRefused::Empty));
        let max = WatchdogConfig::default().max_frame_bytes;
        assert_eq!(w.admit(max + 1, Millis(2)), Err(FrameRefused::TooLarge));
        assert_eq!(w.admit(max, Millis(3)), Ok(()));
        assert_eq!((w.refused_empty, w.refused_large), (1, 1));
    }

    #[test]
    fn rate_limit_is_twice_the_announced_fps_per_second() {
        let mut w = dog(5);
        for i in 0..10 {
            assert_eq!(w.admit(10, Millis(i)), Ok(()));
        }
        assert_eq!(w.admit(10, Millis(10)), Err(FrameRefused::TooFast));
        assert_eq!(w.refused_fast, 1);
        // The next window opens.
        assert_eq!(w.admit(10, Millis(1_000)), Ok(()));
    }

    #[test]
    fn stall_after_the_limit_and_not_before() {
        let mut w = dog(30);
        assert!(!w.is_stalled(Millis(2_999)));
        assert!(w.is_stalled(Millis(3_000)));
        w.admit(10, Millis(2_000)).unwrap();
        assert!(!w.is_stalled(Millis(4_999)));
        assert!(w.is_stalled(Millis(5_000)));
        // A clock jump back is not a stall.
        assert!(!w.is_stalled(Millis(0)));
    }

    #[test]
    fn a_run_of_bad_frames_is_misbehaviour_and_a_good_one_resets_it() {
        let mut w = dog(30);
        for _ in 0..29 {
            let _ = w.admit(0, Millis(1));
        }
        assert!(!w.is_misbehaving());
        w.admit(10, Millis(2)).unwrap();
        for _ in 0..29 {
            let _ = w.admit(0, Millis(3));
        }
        assert!(!w.is_misbehaving());
        let _ = w.admit(0, Millis(3));
        assert!(w.is_misbehaving());
    }
}
