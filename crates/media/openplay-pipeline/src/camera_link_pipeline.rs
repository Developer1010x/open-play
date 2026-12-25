//! Camera Link (#191), the computer's end: H.264 access units from the phone
//! go in, raw video for a v4l2loopback device comes out.
//!
//! `appsrc → queue → h264parse → decoder → videoconvert → videoscale → YUY2 → sink`.
//! The decoder is the one the receiver uses for casts
//! ([`build_decoder_element`]). YUY2 at the size the phone announced is what
//! v4l2loopback is given, because it is the raw format most webcam readers
//! accept.
//!
//! The access units arrive as Annex-B byte stream, one whole access unit per
//! buffer. Nothing here logs or keeps a frame.

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use tracing::{info, warn};

use crate::encoder::build_decoder_element;
use crate::PipelineError;

/// The raw format written to the virtual camera.
pub const CAMERA_LINK_FORMAT: &str = "YUY2";

/// Decodes a phone's camera stream into `sink`.
pub struct CameraLinkPipeline {
    pipeline: gst::Pipeline,
    src: gst_app::AppSrc,
}

impl std::fmt::Debug for CameraLinkPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CameraLinkPipeline { .. }")
    }
}

impl CameraLinkPipeline {
    /// A pipeline that writes to the v4l2loopback node `device`. The caller
    /// has already checked that `device` is one (`openplay_abilities`'s
    /// `is_v4l2loopback`); this never creates a device.
    pub fn v4l2loopback(device: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        let sink = gst::ElementFactory::make("v4l2sink")
            .property("device", device)
            // Live input: show the newest frame, do not wait on the clock.
            .property("sync", false)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("v4l2sink: {e}")))?;
        Self::new(width, height, fps, sink)
    }

    /// Whether [`CameraLinkPipeline::desktop`] can work here.
    pub fn desktop_available() -> bool {
        cfg!(target_os = "linux")
            && crate::init().is_ok()
            && gst::ElementFactory::find("pipewiresink").is_some()
    }

    /// A pipeline that offers the picture to the desktop as a PipeWire camera
    /// called `name`. No kernel driver, no root, and no `/dev/video` node any
    /// program could open later: the camera exists only while this pipeline
    /// does, and sandboxed apps reach it only through the camera portal, which
    /// asks the person.
    pub fn desktop(name: &str, width: u32, height: u32, fps: u32) -> Result<Self> {
        crate::init()?;
        let properties = gst::Structure::builder("props")
            .field("media.class", "Video/Source")
            .field("media.role", "Camera")
            .field("node.name", "openplay-camera")
            .field("node.description", name)
            .build();
        let sink = gst::ElementFactory::make("pipewiresink")
            .property_from_str("mode", "provide")
            .property("client-name", "OpenPlay")
            .property("stream-properties", properties)
            .property("sync", false)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("pipewiresink: {e}")))?;
        // The sink blocks while no app looks at the camera. Then the oldest
        // picture goes, so an app that opens it sees now and not a minute ago.
        let newest = gst::ElementFactory::make("queue")
            .property("max-size-buffers", 1u32)
            .property("max-size-bytes", 0u32)
            .property("max-size-time", 0u64)
            .property_from_str("leaky", "downstream")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;
        let bin = gst::Bin::new();
        bin.add_many([&newest, &sink])
            .map_err(|e| PipelineError::Gstreamer(format!("camera sink: {e}")))?;
        newest
            .link(&sink)
            .map_err(|e| PipelineError::Gstreamer(format!("camera sink link: {e}")))?;
        let pad = newest.static_pad("sink").context("queue has no sink pad")?;
        let ghost = gst::GhostPad::with_target(&pad)
            .map_err(|e| PipelineError::Gstreamer(format!("camera sink pad: {e}")))?;
        bin.add_pad(&ghost)
            .map_err(|e| PipelineError::Gstreamer(format!("camera sink pad: {e}")))?;
        Self::new(width, height, fps, bin.upcast())
    }

    /// A pipeline that gives `sink` raw [`CAMERA_LINK_FORMAT`] video at
    /// `width`×`height`. Built and set playing.
    pub fn new(width: u32, height: u32, fps: u32, sink: gst::Element) -> Result<Self> {
        crate::init()?;
        let (w, h) = (
            i32::try_from(width).context("width")?,
            i32::try_from(height).context("height")?,
        );
        let fps = i32::try_from(fps).context("fps")?;
        let src = gst_app::AppSrc::builder()
            .caps(
                &gst::Caps::builder("video/x-h264")
                    .field("stream-format", "byte-stream")
                    .field("alignment", "au")
                    .build(),
            )
            .format(gst::Format::Time)
            .is_live(true)
            .do_timestamp(true)
            .build();
        let make = |name: &str| {
            gst::ElementFactory::make(name)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("{name}: {e}")))
        };
        // A few frames at most: a slow decoder drops the oldest, it does not
        // buffer seconds of someone's camera.
        let queue = gst::ElementFactory::make("queue")
            .property("max-size-buffers", 8u32)
            .property("max-size-bytes", 0u32)
            .property("max-size-time", 0u64)
            .property_from_str("leaky", "downstream")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;
        let parse = make("h264parse")?;
        let decoder = build_decoder_element()?;
        let convert = make("videoconvert")?;
        let scale = make("videoscale")?;
        let caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("format", CAMERA_LINK_FORMAT)
                    .field("width", w)
                    .field("height", h)
                    .field("framerate", gst::Fraction::new(fps, 1))
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("capsfilter: {e}")))?;
        let rate = make("videorate")?;

        let pipeline = gst::Pipeline::new();
        let chain: [&gst::Element; 9] = [
            src.upcast_ref(),
            &queue,
            &parse,
            &decoder,
            &convert,
            &scale,
            &rate,
            &caps,
            &sink,
        ];
        pipeline
            .add_many(chain)
            .map_err(|e| PipelineError::Gstreamer(format!("camera chain: {e}")))?;
        gst::Element::link_many(chain)
            .map_err(|e| PipelineError::Gstreamer(format!("camera chain link: {e}")))?;
        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("camera chain: {e}")))?;
        info!("Camera Link decode chain started");
        Ok(Self { pipeline, src })
    }

    /// Hands one access unit to the decoder.
    pub fn push(&self, access_unit: &[u8]) -> Result<()> {
        self.src
            .push_buffer(gst::Buffer::from_slice(access_unit.to_vec()))
            .map(|_| ())
            .map_err(|e| PipelineError::Gstreamer(format!("camera push: {e:?}")).into())
    }

    /// Whether the pipeline has posted an error since it started.
    pub fn failed(&self) -> bool {
        self.pipeline
            .bus()
            .is_some_and(|bus| bus.pop_filtered(&[gst::MessageType::Error]).is_some())
    }

    /// Stops and lets go of the device.
    pub fn stop(&self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            warn!("Could not stop the Camera Link pipeline: {e}");
        }
    }
}

impl Drop for CameraLinkPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}
