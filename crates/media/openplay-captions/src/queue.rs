//! The bounded audio queue between the GStreamer streaming thread and the
//! engine thread. Pure logic: the locking or channel around it belongs to the
//! slice that wires the tap. Never grows past its capacity; when full it drops
//! the **oldest** audio, because captions of old speech help nobody.

use std::collections::VecDeque;

/// Counters. They hold numbers only, never audio or text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueStats {
    /// Samples ever offered to [`AudioQueue::push`].
    pub pushed: u64,
    /// Samples dropped because the queue was full.
    pub dropped: u64,
    /// Samples handed to the engine thread by [`AudioQueue::pop`].
    pub popped: u64,
}

/// A fixed-capacity queue of samples that drops the oldest on overflow.
pub struct AudioQueue {
    buf: VecDeque<f32>,
    capacity: usize,
    stats: QueueStats,
}

impl AudioQueue {
    /// `capacity` is in samples and must be at least 1.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buf: VecDeque::with_capacity(capacity),
            capacity,
            stats: QueueStats::default(),
        }
    }

    /// Adds `samples`, dropping the oldest queued audio (or the oldest part of
    /// `samples` itself, if it alone exceeds capacity) to stay within bounds.
    pub fn push(&mut self, samples: &[f32]) {
        self.stats.pushed += samples.len() as u64;
        let samples = if samples.len() > self.capacity {
            let cut = samples.len() - self.capacity;
            self.stats.dropped += cut as u64;
            &samples[cut..]
        } else {
            samples
        };
        let overflow = (self.buf.len() + samples.len()).saturating_sub(self.capacity);
        if overflow > 0 {
            self.buf.drain(..overflow);
            self.stats.dropped += overflow as u64;
        }
        self.buf.extend(samples);
    }

    /// Takes up to `max` of the oldest queued samples, in order.
    pub fn pop(&mut self, max: usize) -> Vec<f32> {
        let n = max.min(self.buf.len());
        self.stats.popped += n as u64;
        self.buf.drain(..n).collect()
    }

    /// Drops the oldest `n` queued samples (the watchdog's first response to an
    /// engine that is too slow). Counted as dropped.
    pub fn drop_oldest(&mut self, n: usize) {
        let n = n.min(self.buf.len());
        self.buf.drain(..n);
        self.stats.dropped += n as u64;
    }

    /// Samples waiting in the queue.
    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    /// Samples pushed, dropped and popped so far.
    pub fn stats(&self) -> QueueStats {
        self.stats
    }
}

impl std::fmt::Debug for AudioQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "AudioQueue(len: {}, cap: {})",
            self.buf.len(),
            self.capacity
        )
    }
}

/// The energy gate: true when the root mean square of `pcm` is below
/// `threshold`. Whisper invents text on silence, so silence is not fed to it.
/// An empty slice counts as silent.
pub fn is_silent(pcm: &[f32], threshold: f32) -> bool {
    if pcm.is_empty() {
        return true;
    }
    let sum: f32 = pcm.iter().map(|s| s * s).sum();
    (sum / pcm.len() as f32).sqrt() < threshold
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: usize, n: usize) -> Vec<f32> {
        (from..from + n).map(|i| i as f32).collect()
    }

    #[test]
    fn overflow_drops_oldest_and_keeps_newest() {
        let mut q = AudioQueue::new(10);
        q.push(&ramp(0, 8));
        q.push(&ramp(8, 6));
        assert_eq!(q.len(), 10);
        assert_eq!(q.pop(100), ramp(4, 10));
        assert_eq!(q.stats().dropped, 4);
        assert_eq!(q.stats().pushed, 14);
        assert_eq!(q.stats().popped, 10);
    }

    #[test]
    fn single_oversize_push_keeps_its_tail() {
        let mut q = AudioQueue::new(5);
        q.push(&ramp(0, 12));
        assert_eq!(q.pop(5), ramp(7, 5));
        assert_eq!(q.stats().dropped, 7);
    }

    #[test]
    fn never_exceeds_capacity() {
        let mut q = AudioQueue::new(7);
        for i in 0..50 {
            q.push(&ramp(i * 3, 3));
            assert!(q.len() <= 7);
        }
        assert_eq!(q.stats().pushed, q.stats().dropped + q.len() as u64);
    }

    #[test]
    fn pop_is_fifo_and_partial() {
        let mut q = AudioQueue::new(10);
        q.push(&ramp(0, 6));
        assert_eq!(q.pop(2), ramp(0, 2));
        assert_eq!(q.pop(2), ramp(2, 2));
        assert_eq!(q.len(), 2);
    }

    #[test]
    fn drop_oldest_counts() {
        let mut q = AudioQueue::new(10);
        q.push(&ramp(0, 6));
        q.drop_oldest(4);
        assert_eq!(q.pop(10), ramp(4, 2));
        assert_eq!(q.stats().dropped, 4);
    }

    #[test]
    fn energy_gate() {
        assert!(is_silent(&[0.0; 160], 0.01));
        assert!(is_silent(&[], 0.01));
        assert!(!is_silent(&[0.5; 160], 0.01));
        // One loud sample in a long quiet window is still quiet on average.
        let mut v = vec![0.0; 1000];
        v[0] = 0.1;
        assert!(is_silent(&v, 0.01));
    }
}
