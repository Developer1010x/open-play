//! Counters of the frames and bytes that pass through a pipeline, read for live stats.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gstreamer as gst;
use gstreamer::prelude::*;

/// Running totals of media in one direction. The UI reads this for live stats.
#[derive(Debug, Default)]
pub struct StreamCounters {
    frames: AtomicU64,
    video_bytes: AtomicU64,
    audio_bytes: AtomicU64,
}

impl StreamCounters {
    /// Number of encoded video frames till now.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Number of encoded video bytes till now.
    pub fn video_bytes(&self) -> u64 {
        self.video_bytes.load(Ordering::Relaxed)
    }

    /// Number of encoded audio bytes till now.
    pub fn audio_bytes(&self) -> u64 {
        self.audio_bytes.load(Ordering::Relaxed)
    }

    /// Counts each buffer going out of `pad` as one video frame.
    pub(crate) fn watch_video(self: &Arc<Self>, pad: &gst::Pad) {
        let counters = Arc::clone(self);
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(gst::PadProbeData::Buffer(buffer)) = &info.data {
                counters.frames.fetch_add(1, Ordering::Relaxed);
                counters
                    .video_bytes
                    .fetch_add(buffer.size() as u64, Ordering::Relaxed);
            }
            gst::PadProbeReturn::Ok
        });
    }

    /// Counts audio bytes going out of `pad`.
    pub(crate) fn watch_audio(self: &Arc<Self>, pad: &gst::Pad) {
        let counters = Arc::clone(self);
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(gst::PadProbeData::Buffer(buffer)) = &info.data {
                counters
                    .audio_bytes
                    .fetch_add(buffer.size() as u64, Ordering::Relaxed);
            }
            gst::PadProbeReturn::Ok
        });
    }
}
