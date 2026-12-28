//! Playing an iPhone's or Mac's screen: the AirPlay mirror stream, already
//! decrypted by `openplay-airplay-rx` into H.264 access units in Annex B
//! form, decoded to the same RGBA frames the OpenPlay receiver paints.
//!
//! Pipeline: appsrc(H.264 byte-stream, one access unit per buffer) →
//! h264parse → decoder ([`build_decoder_element`]) → videoconvert →
//! capsfilter(RGBA) → appsink
//!
//! Frames are shown as they arrive: no clock, no jitter buffer (`sync=false`
//! on the appsink; buffers carry a rising time only), which is the
//! lower-latency choice for screen mirroring on a LAN.
//!
//! What [`AirPlayReceiverPipeline::push`] adds on top of the elements:
//!
//! - **Never more than a few frames late.** At most [`MAX_QUEUED_FRAMES`]
//!   wait for the decoder. A frame that does not fit is dropped, and so is
//!   every frame after it until the next keyframe, so the decoder never sees
//!   a frame whose reference is missing. A keyframe is always queued.
//! - **SPS and PPS in front of every keyframe.** A sender sends them once
//!   (the codec packet); the last ones seen are put in front of an IDR that
//!   comes without them, so a decoder can start at any keyframe.
//! - **A decoder that refuses the stream** (an error on the bus, such as
//!   not-negotiated) is replaced once by the software decoder `avdec_h264`;
//!   the last keyframe is fed to it again and later frames wait for the next
//!   keyframe. If that fails too, [`AirPlayReceiverPipeline::undecodable`]
//!   says so, for the window to show.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use tracing::{error, info, trace, warn};

use crate::encoder::build_decoder_element;
use crate::receiver_pipeline::{FrameHandler, ReceiverPipeline};
use crate::PipelineError;

/// Access units waiting for the decoder before new ones are dropped: about
/// 100 ms at 60 frames a second.
pub const MAX_QUEUED_FRAMES: u32 = 6;
/// The appsrc's own limits, a hard bound behind [`MAX_QUEUED_FRAMES`] that
/// only a flood of keyframes can reach. It drops the oldest; that is noticed
/// (`dropped`) and handled as any other drop.
const HARD_MAX_BUFFERS: u64 = 4 * MAX_QUEUED_FRAMES as u64;
const HARD_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Makes the decoder used after the first one failed.
pub type DecoderFactory = Box<dyn Fn() -> Result<gst::Element, PipelineError> + Send + Sync>;

/// What [`AirPlayReceiverPipeline::push`] did with an access unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    Queued,
    /// Dropped: the decoder is behind, the stream waits for a keyframe, or
    /// nothing here can decode it.
    Dropped,
}

/// What an access unit holds.
#[derive(Debug, Default, PartialEq, Eq)]
struct Units {
    sps: bool,
    pps: bool,
    idr: bool,
    /// The SPS and PPS units, each with a 4-byte start code.
    parameters: Vec<u8>,
}

/// Walks the NAL units of an Annex B access unit (3- or 4-byte start codes).
fn scan(au: &[u8]) -> Units {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut u = Units::default();
    for (n, &start) in starts.iter().enumerate() {
        let Some(&header) = au.get(start) else {
            continue;
        };
        // Up to the next start code, less its zero bytes.
        let mut end = starts.get(n + 1).map_or(au.len(), |next| next - 3);
        while end > start && au[end - 1] == 0 {
            end -= 1;
        }
        match header & 0x1f {
            5 => u.idr = true,
            t @ (7 | 8) => {
                if t == 7 {
                    u.sps = true;
                } else {
                    u.pps = true;
                }
                u.parameters.extend_from_slice(&[0, 0, 0, 1]);
                u.parameters.extend_from_slice(&au[start..end]);
            }
            _ => {}
        }
    }
    u
}

/// The GStreamer elements; replaced when the decoder fails.
struct Chain {
    pipeline: gst::Pipeline,
    appsrc: gst_app::AppSrc,
    /// An error was posted on the bus.
    failed: Arc<AtomicBool>,
    /// Buffers are stamped with the time since this, rising: some decoders
    /// (VideoToolbox) hold frames that have no time. The appsink does not
    /// sync, so the value only has to rise.
    epoch: std::time::Instant,
}

impl Chain {
    fn build(decoder: gst::Element, on_frame: FrameHandler) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-airplay-receiver");
        let make = |factory: &str| {
            gst::ElementFactory::make(factory)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("{factory}: {e}")))
        };
        let appsrc = gst_app::AppSrc::builder()
            .name("airplay_video_src")
            .caps(
                &gst::Caps::builder("video/x-h264")
                    .field("stream-format", "byte-stream")
                    .field("alignment", "au")
                    .build(),
            )
            .format(gst::Format::Time)
            .is_live(true)
            .max_bytes(HARD_MAX_BYTES)
            .block(false)
            .build();
        if appsrc.has_property("max-buffers", None) {
            appsrc.set_property("max-buffers", HARD_MAX_BUFFERS);
        }
        if appsrc.has_property("leaky-type", None) {
            appsrc.set_property_from_str("leaky-type", "downstream");
        } else {
            warn!("This GStreamer's appsrc has no leaky-type (1.20 or later): a stalled decoder makes it queue up to the byte limit");
        }
        let parse = make("h264parse")?;
        let convert = make("videoconvert")?;
        let rgba = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("format", "RGBA")
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rgba capsfilter: {e}")))?;
        let appsink = gst_app::AppSink::builder()
            .name("airplay_video_sink")
            .max_buffers(2)
            .drop(true)
            .sync(false)
            .build();
        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    match ReceiverPipeline::frame_from_sample(&sample) {
                        Some(frame) => {
                            trace!(width = frame.width, height = frame.height, "Decoded frame");
                            on_frame(frame);
                        }
                        None => warn!("Dropped a frame that could not be read as RGBA"),
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let chain = [
            appsrc.upcast_ref(),
            &parse,
            &decoder,
            &convert,
            &rgba,
            appsink.upcast_ref(),
        ];
        pipeline
            .add_many(chain)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;
        gst::Element::link_many(chain)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;

        // Errors and warnings are logged (GStreamer's text, never stream
        // bytes); an error marks the chain failed. Nothing else is kept, so
        // the bus does not fill up.
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        let bus = pipeline
            .bus()
            .ok_or_else(|| PipelineError::Gstreamer("pipeline has no bus".into()))?;
        bus.set_sync_handler(move |_, msg| {
            use gst::MessageView;
            let from = msg.src().map(|s| s.name().to_string()).unwrap_or_default();
            match msg.view() {
                MessageView::Error(e) => {
                    error!(element = %from, "AirPlay video pipeline error: {}", e.error());
                    flag.store(true, Ordering::SeqCst);
                }
                MessageView::Warning(w) => {
                    warn!(element = %from, "AirPlay video pipeline warning: {}", w.error());
                }
                _ => {}
            }
            gst::BusSyncReply::Drop
        });
        Ok(Self {
            pipeline,
            appsrc,
            failed,
            epoch: std::time::Instant::now(),
        })
    }

    fn queued(&self) -> u64 {
        if self.appsrc.has_property("current-level-buffers", None) {
            self.appsrc.property::<u64>("current-level-buffers")
        } else {
            0
        }
    }

    fn dropped(&self) -> u64 {
        if self.appsrc.has_property("dropped", None) {
            self.appsrc.property::<u64>("dropped")
        } else {
            0
        }
    }

    fn set_playing(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        Ok(())
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// Decodes the H.264 access units of an AirPlay mirror stream into RGBA frames for the frame handler.
pub struct AirPlayReceiverPipeline {
    chain: Chain,
    on_frame: FrameHandler,
    /// Taken when the first decoder fails.
    fallback: Option<DecoderFactory>,
    playing: bool,
    /// The last SPS and PPS seen.
    parameters: Option<Vec<u8>>,
    /// The last keyframe (with SPS and PPS), fed again to a new decoder.
    last_keyframe: Option<Vec<u8>>,
    waiting_for_keyframe: bool,
    undecodable: bool,
}

fn software_decoder() -> Result<gst::Element, PipelineError> {
    gst::ElementFactory::make("avdec_h264")
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("avdec_h264 (software): {e}")))
}

impl AirPlayReceiverPipeline {
    /// Builds the pipeline with the platform's best decoder, `avdec_h264`
    /// behind it; each decoded frame goes to `on_frame`, on a GStreamer
    /// streaming thread. Call [`Self::start`] to play.
    pub fn new(on_frame: FrameHandler) -> Result<Self> {
        Self::with_decoders(
            on_frame,
            build_decoder_element()?,
            Box::new(software_decoder),
        )
    }

    /// [`Self::new`] with a chosen first decoder and fallback, for tests.
    #[doc(hidden)]
    pub fn with_decoders(
        on_frame: FrameHandler,
        first: gst::Element,
        fallback: DecoderFactory,
    ) -> Result<Self> {
        Ok(Self {
            chain: Chain::build(first, on_frame.clone())?,
            on_frame,
            fallback: Some(fallback),
            playing: false,
            parameters: None,
            last_keyframe: None,
            waiting_for_keyframe: true,
            undecodable: false,
        })
    }

    /// Neither the first decoder nor the software one could decode this
    /// stream. Nothing more will be shown.
    pub fn undecodable(&self) -> bool {
        self.undecodable
    }

    /// The decoder failed: one rebuild with the fallback, fed the last
    /// keyframe; after that, undecodable.
    fn recover(&mut self) -> Result<()> {
        let Some(fallback) = self.fallback.take() else {
            if !self.undecodable {
                error!("The software decoder could not decode the AirPlay stream either");
            }
            self.undecodable = true;
            return Ok(());
        };
        warn!("The video decoder refused the AirPlay stream; trying the software decoder");
        let chain = match fallback().and_then(|d| {
            Chain::build(d, self.on_frame.clone())
                .map_err(|e| PipelineError::Gstreamer(e.to_string()))
        }) {
            Ok(chain) => chain,
            Err(e) => {
                error!("No software decoder: {e}");
                self.undecodable = true;
                return Ok(());
            }
        };
        self.chain = chain;
        if self.playing {
            self.chain.set_playing()?;
        }
        self.waiting_for_keyframe = true;
        if let Some(k) = self.last_keyframe.clone() {
            let _ = self.chain.push(k)?;
        }
        Ok(())
    }

    /// Hands one access unit (Annex B) to the decoder. `keyframe`: the
    /// sender's mark that SPS and PPS come first. Never blocks; see the
    /// module docs for what is dropped.
    pub fn push(&mut self, access_unit: Vec<u8>, keyframe: bool) -> Result<Pushed> {
        let units = scan(&access_unit);
        if units.sps && units.pps {
            self.parameters = Some(units.parameters);
        }
        let complete = units.sps && units.pps;
        let au = match &self.parameters {
            Some(p) if units.idr && !complete => [p.as_slice(), &access_unit].concat(),
            _ => access_unit,
        };
        // A decoder can start here.
        let start = (units.idr || keyframe) && self.parameters.is_some();
        if start {
            self.last_keyframe = Some(au.clone());
        }
        if self.chain.failed.load(Ordering::SeqCst) && !self.undecodable {
            self.recover()?;
        }
        if self.undecodable || (self.waiting_for_keyframe && !start) {
            return Ok(Pushed::Dropped);
        }
        if !start && self.chain.queued() >= u64::from(MAX_QUEUED_FRAMES) {
            trace!("Decoder behind: dropping until the next keyframe");
            self.waiting_for_keyframe = true;
            return Ok(Pushed::Dropped);
        }
        // The appsrc's hard limit dropped an older unit: what follows waits.
        self.waiting_for_keyframe = self.chain.push(au)?;
        Ok(Pushed::Queued)
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.chain.pipeline
    }

    /// Sets the pipeline to Playing.
    pub fn start(&mut self) -> Result<()> {
        self.chain.set_playing()?;
        self.playing = true;
        info!("AirPlay receive pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&mut self) -> Result<()> {
        self.chain
            .pipeline
            .set_state(gst::State::Null)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        self.playing = false;
        info!("AirPlay receive pipeline stopped");
        Ok(())
    }
}

impl Chain {
    /// Push, and notice if the appsrc's own limit dropped an older unit.
    fn push(&self, au: Vec<u8>) -> Result<bool> {
        let before = self.dropped();
        let mut buffer = gst::Buffer::from_mut_slice(au);
        let nanos = u64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if let Some(b) = buffer.get_mut() {
            b.set_pts(gst::ClockTime::from_nseconds(nanos));
        }
        self.appsrc
            .push_buffer(buffer)
            .map_err(|e| PipelineError::Gstreamer(format!("push: {e:?}")))?;
        Ok(self.dropped() > before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_finds_parameters_and_idr_with_either_start_code() {
        let au = [
            &[0, 0, 0, 1, 0x67, 1, 2][..],
            &[0, 0, 1, 0x68, 3],
            &[0, 0, 0, 1, 0x65, 9, 9],
        ]
        .concat();
        let u = scan(&au);
        assert!(u.sps && u.pps && u.idr);
        assert_eq!(u.parameters, [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
        let p = scan(&[0, 0, 0, 1, 0x41, 7]);
        assert_eq!(p, Units::default());
        // Truncated and empty input never panics.
        for au in [
            &[][..],
            &[0],
            &[0, 0, 1],
            &[0, 0, 0, 1],
            &[0, 0, 1, 0, 0, 1],
        ] {
            let _ = scan(au);
        }
    }
}
