//! "Sound Only" sender pipeline for OpenPlay: an audio source, Opus, then
//! `webrtcbin`, with no video. The audio chain is `attach_audio` in `sender_pipeline.rs`.
use std::sync::Arc;

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use tracing::{debug, error, info};

use crate::sender_pipeline::attach_audio;
use crate::stats::StreamCounters;
use crate::webrtc::stop_pipeline;
use crate::PipelineError;

/// OpenPlay sender pipeline for "Sound Only": an audio source, Opus, then
/// WebRTC. There is no screen capture, no encoder probe and no video pad, so
/// the offer has only an `m=audio` line and the receiver knows from that that
/// no picture is coming.
pub struct SoundSenderPipeline {
    pipeline: gst::Pipeline,
    webrtcbin: gst::Element,
    counters: Arc<StreamCounters>,
}

impl SoundSenderPipeline {
    /// Creates the pipeline around `source` (for a real cast, from
    /// [`system_audio_source`](crate::system_audio_source)).
    pub fn new(source: gst::Element) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-sound-sender");
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .name("send")
            .property_from_str("bundle-policy", "max-bundle")
            .property("latency", 40u32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("webrtcbin: {e}")))?;
        pipeline
            .add(&webrtcbin)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add webrtcbin: {e}")))?;

        let counters = Arc::new(StreamCounters::default());
        attach_audio(&pipeline, &webrtcbin, source, &counters)?;
        info!("Sound sender pipeline created");
        Ok(Self {
            pipeline,
            webrtcbin,
            counters,
        })
    }

    /// Totals of encoded media going out of this pipeline.
    pub fn counters(&self) -> Arc<StreamCounters> {
        Arc::clone(&self.counters)
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    /// The `webrtcbin` element, for the WebRTC session layer (`webrtc.rs`).
    pub fn webrtcbin(&self) -> &gst::Element {
        &self.webrtcbin
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Sound sender pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        stop_pipeline(&self.pipeline, &self.webrtcbin)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Sound sender pipeline stopped");
        Ok(())
    }

    /// Installs `callback` as the bus's sync handler; it runs on the thread that posts each message.
    pub fn setup_bus_watch<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static,
    {
        let bus = self.pipeline.bus().context("Pipeline has no bus")?;
        bus.set_sync_handler(callback);
        debug!("Sound bus watch set up");
        Ok(())
    }
}

impl Drop for SoundSenderPipeline {
    fn drop(&mut self) {
        if let Err(e) = stop_pipeline(&self.pipeline, &self.webrtcbin) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}
