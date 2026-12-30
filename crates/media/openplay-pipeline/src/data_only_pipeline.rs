//! Sender pipeline with no media for OpenPlay: a `webrtcbin` and nothing else,
//! so the connection carries data channels only ("Quick Send" without a cast).
use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use tracing::{debug, error, info};

use crate::webrtc::stop_pipeline;
use crate::PipelineError;

/// OpenPlay sender pipeline that sends no picture and no sound. There is no
/// capture, no encoder and no media pad, so the offer has only an
/// `m=application` line. The data channels are made by the caller
/// ([`create_data_channel`](crate::create_data_channel)).
///
/// The order differs from a cast. With no media pad, `webrtcbin` asks for
/// negotiation as soon as the base channel exists, and an offer made then
/// often has no data section. So: make the base channel with the element in
/// READY, [`start`](Self::start), and only then attach the peer with
/// [`WebRtcPeer::new_offering_by_hand`](crate::WebRtcPeer::new_offering_by_hand)
/// and call its `create_offer`.
pub struct DataOnlyPipeline {
    pipeline: gst::Pipeline,
    webrtcbin: gst::Element,
}

impl DataOnlyPipeline {
    /// Creates the pipeline.
    pub fn new() -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-data-sender");
        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .name("send")
            .property_from_str("bundle-policy", "max-bundle")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("webrtcbin: {e}")))?;
        pipeline
            .add(&webrtcbin)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add webrtcbin: {e}")))?;
        info!("Data-only sender pipeline created");
        Ok(Self {
            pipeline,
            webrtcbin,
        })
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
        info!("Data-only sender pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        stop_pipeline(&self.pipeline, &self.webrtcbin)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Data-only sender pipeline stopped");
        Ok(())
    }

    /// Installs `callback` as the bus's sync handler; it runs on the thread that posts each message.
    pub fn setup_bus_watch<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static,
    {
        let bus = self.pipeline.bus().context("Pipeline has no bus")?;
        bus.set_sync_handler(callback);
        debug!("Data-only bus watch set up");
        Ok(())
    }
}

impl Drop for DataOnlyPipeline {
    fn drop(&mut self) {
        if let Err(e) = stop_pipeline(&self.pipeline, &self.webrtcbin) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}
