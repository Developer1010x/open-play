//! AirPlay sender pipeline: the screen as H.264 in byte-stream form on an appsink.
//! Chain: capture → videoconvert → videorate → capsfilter → queue → encoder →
//! h264parse → capsfilter → appsink.
use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use tracing::{error, info};

use crate::capture_config::CaptureConfig;
use crate::encoder::{build_capture_element, configure_encoder, EncoderType};
use crate::PipelineError;

/// AirPlay sending pipeline.
///
/// Captures the screen, encodes to H.264 and gives raw NALUs through `appsink`
/// for the AirPlay mirror stream protocol.
///
/// Pipeline: [capture src] → capsfilter(fps) → queue → encoder → h264parse → capsfilter(h264,byte-stream) → appsink
pub struct AirPlaySenderPipeline {
    pipeline: gst::Pipeline,
    appsink: gst_app::AppSink,
    encoder_type: EncoderType,
}

impl AirPlaySenderPipeline {
    /// Creates a new AirPlay sender pipeline.
    pub fn new(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
    ) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-airplay-sender");

        // Screen capture source for this platform
        let src = build_capture_element(
            #[cfg(target_os = "linux")]
            capture.pw_fd,
            #[cfg(target_os = "linux")]
            capture.node_id,
            #[cfg(target_os = "macos")]
            capture.screen_index,
        )?;

        // The portal decides the pixel format and may give a variable framerate,
        // so we have to convert both before the capsfilter.
        let videoconvert = gst::ElementFactory::make("videoconvert")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("videoconvert: {e}")))?;

        let videorate = gst::ElementFactory::make("videorate")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("videorate: {e}")))?;

        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    // Force 4:2:0, so the encoder never picks 4:4:4 for an RGB desktop.
                    .field("format", "NV12")
                    .field("framerate", gst::Fraction::new(capture.framerate as i32, 1))
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("capsfilter: {e}")))?;

        // Video queue. Leaky, so that a slow encoder does not stall things.
        let video_queue = gst::ElementFactory::make("queue")
            .name("video_queue")
            .property("max-size-buffers", 1u32)
            .property_from_str("leaky", "downstream")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;

        // Encoder
        let encoder = gst::ElementFactory::make(encoder_type.factory_name())
            .build()
            .map_err(|e| {
                PipelineError::MissingElement(format!("{}: {e}", encoder_type.factory_name()))
            })?;
        configure_encoder(&encoder, encoder_type, bitrate_kbps);

        // H.264 output caps (byte-stream, for raw NALUs).
        //
        // This is linked *after* h264parse, not before. `vtenc_h264` gives only
        // `stream-format=avc` on its src pad. If we ask byte-stream directly
        // from the encoder, no caps match and the link fails on macOS. h264parse
        // does the avc to byte-stream conversion. `x264enc` supports both
        // formats, so the old order worked on Linux and the bug was hidden.
        //
        // We do not restrict `profile` on purpose. `vtenc_h264` has no profile
        // property and does not give that field, so fixing it here will only
        // move the negotiation failure to the next element.
        let h264_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-h264")
                    .field("stream-format", "byte-stream")
                    .field("alignment", "au")
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264 capsfilter: {e}")))?;

        // H.264 parser, normalizes the NALUs
        let h264parse = gst::ElementFactory::make("h264parse")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264parse: {e}")))?;

        // App sink. We pull buffers from here and send over the mirror stream.
        let appsink = gst_app::AppSink::builder()
            .name("airplay_sink")
            // Never drop here. These are encoded frames and later frames depend
            // on earlier ones. Back-pressure goes to the raw frame queue, and
            // skipping is safe there.
            .max_buffers(2)
            .drop(false)
            .sync(false)
            .build();

        appsink.set_caps(Some(
            &gst::Caps::builder("video/x-h264")
                .field("stream-format", "byte-stream")
                .field("alignment", "au")
                .build(),
        ));

        pipeline
            .add_many([
                &src,
                &videoconvert,
                &videorate,
                &capsfilter,
                &video_queue,
                &encoder,
                &h264parse,
                &h264_caps,
                appsink.upcast_ref(),
            ])
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;

        gst::Element::link_many([
            &src,
            &videoconvert,
            &videorate,
            &capsfilter,
            &video_queue,
            &encoder,
            &h264parse,
            &h264_caps,
            appsink.upcast_ref(),
        ])
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;

        info!(
            encoder = encoder_type.factory_name(),
            bitrate_kbps,
            framerate = capture.framerate,
            "AirPlay sender pipeline created"
        );

        Ok(Self {
            pipeline,
            appsink,
            encoder_type,
        })
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    /// Where the H.264 comes out, in byte-stream form.
    pub fn appsink(&self) -> &gst_app::AppSink {
        &self.appsink
    }

    pub fn encoder_type(&self) -> EncoderType {
        self.encoder_type
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("AirPlay sender pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Null)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("AirPlay sender pipeline stopped");
        Ok(())
    }

    /// Installs `callback` as the bus's sync handler; it runs on the thread that posts each message.
    pub fn setup_bus_watch<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static,
    {
        let bus = self.pipeline.bus().context("Pipeline has no bus")?;
        bus.set_sync_handler(callback);
        Ok(())
    }
}

impl Drop for AirPlaySenderPipeline {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            error!("Failed to stop AirPlay pipeline on drop: {e}");
        }
    }
}
