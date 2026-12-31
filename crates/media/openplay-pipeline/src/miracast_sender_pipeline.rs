//! Miracast sender pipeline: the screen as H.264 in MPEG-TS, in RTP, sent by UDP.
//! Chain: capture → videoconvert → videoscale → videorate → capsfilter → queue →
//! encoder → h264parse → mpegtsmux → rtpmp2tpay → udpsink.
use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use tracing::{error, info};

use crate::capture_config::CaptureConfig;
use crate::encoder::{build_capture_element, configure_encoder, EncoderType};
use crate::PipelineError;

/// Miracast sending pipeline.
///
/// Captures the screen, encodes to H.264, muxes into MPEG2-TS, wraps it in RTP
/// and sends it over UDP to the Miracast sink.
///
/// Pipeline: [capture src] → capsfilter(fps) → queue → encoder → h264parse → mpegtsmux → rtpmp2tpay → udpsink
pub struct MiracastSenderPipeline {
    pipeline: gst::Pipeline,
    encoder_type: EncoderType,
}

impl MiracastSenderPipeline {
    /// Creates a new Miracast sender pipeline.
    pub fn new(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
        sink_host: &str,
        sink_port: u16,
    ) -> Result<Self> {
        Self::new_negotiated(
            capture,
            encoder_type,
            bitrate_kbps,
            sink_host,
            sink_port,
            None,
        )
    }

    /// Like [`Self::new`], but scales the picture to the size and framerate the sink
    /// agreed to in WFD negotiation, as `(width, height, fps)`. A sink only decodes the
    /// formats it advertised, so sending the raw screen size can fail on a TV. The
    /// picture is letterboxed, never stretched, when the aspect ratios differ.
    pub fn new_negotiated(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
        sink_host: &str,
        sink_port: u16,
        output: Option<(u32, u32, u32)>,
    ) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-miracast-sender");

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

        let videoscale = gst::ElementFactory::make("videoscale")
            .property("add-borders", true)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("videoscale: {e}")))?;

        let fps = output.map_or(capture.framerate, |(_, _, fps)| fps).max(1);
        let mut caps = gst::Caps::builder("video/x-raw")
            // Force 4:2:0, so the encoder never picks 4:4:4 for an RGB desktop.
            .field("format", "NV12")
            .field("framerate", gst::Fraction::new(fps as i32, 1));
        if let Some((w, h, _)) = output.filter(|&(w, h, _)| w > 0 && h > 0) {
            caps = caps.field("width", w as i32).field("height", h as i32);
        }
        let capsfilter = gst::ElementFactory::make("capsfilter")
            .property("caps", caps.build())
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("capsfilter: {e}")))?;

        let video_queue = gst::ElementFactory::make("queue")
            .name("video_queue")
            .property("max-size-buffers", 1u32)
            .property_from_str("leaky", "downstream")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;

        let encoder = gst::ElementFactory::make(encoder_type.factory_name())
            .build()
            .map_err(|e| {
                PipelineError::MissingElement(format!("{}: {e}", encoder_type.factory_name()))
            })?;
        configure_encoder(&encoder, encoder_type, bitrate_kbps);

        let h264parse = gst::ElementFactory::make("h264parse")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264parse: {e}")))?;

        // MPEG-TS muxer. align=7 gives 1316-byte packets, as WFD requires.
        let mpegtsmux = gst::ElementFactory::make("mpegtsmux")
            .property("alignment", 7i32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("mpegtsmux: {e}")))?;

        let rtppay = gst::ElementFactory::make("rtpmp2tpay")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtpmp2tpay: {e}")))?;

        let udpsink = gst::ElementFactory::make("udpsink")
            .property("host", sink_host)
            .property("port", sink_port as i32)
            .property("sync", false)
            .property("async", false)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("udpsink: {e}")))?;

        pipeline
            .add_many([
                &src,
                &videoconvert,
                &videoscale,
                &videorate,
                &capsfilter,
                &video_queue,
                &encoder,
                &h264parse,
                &mpegtsmux,
                &rtppay,
                &udpsink,
            ])
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;

        gst::Element::link_many([
            &src,
            &videoconvert,
            &videoscale,
            &videorate,
            &capsfilter,
            &video_queue,
            &encoder,
            &h264parse,
            &mpegtsmux,
            &rtppay,
            &udpsink,
        ])
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;

        info!(
            encoder = encoder_type.factory_name(),
            bitrate_kbps,
            framerate = capture.framerate,
            sink_host,
            sink_port,
            "Miracast sender pipeline created"
        );

        Ok(Self {
            pipeline,
            encoder_type,
        })
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    pub fn encoder_type(&self) -> EncoderType {
        self.encoder_type
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Miracast sender pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Null)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Miracast sender pipeline stopped");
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

impl Drop for MiracastSenderPipeline {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            error!("Failed to stop Miracast pipeline on drop: {e}");
        }
    }
}
