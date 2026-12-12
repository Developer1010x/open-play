use std::sync::Arc;

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use tracing::{debug, error, info};

use crate::capture_config::{scaled_size, CaptureConfig};
use crate::encoder::{build_capture_element, configure_encoder, EncoderType};
use crate::stats::StreamCounters;
use crate::PipelineError;

/// OpenPlay sender pipeline: screen capture, encode, then WebRTC.
pub struct SenderPipeline {
    pipeline: gst::Pipeline,
    webrtcbin: gst::Element,
    encoder_type: EncoderType,
    counters: Arc<StreamCounters>,
}

impl SenderPipeline {
    /// Creates a new sender pipeline.
    pub fn new(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
    ) -> Result<Self> {
        Self::new_with_profile(capture, encoder_type, bitrate_kbps, false)
    }

    /// Like [`Self::new`]. With `browser_safe` the video is limited to the H.264
    /// profile which every web browser can play (constrained baseline). Without
    /// it, some encoders choose High, which many browsers and TVs cannot decode.
    pub fn new_with_profile(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
        browser_safe: bool,
    ) -> Result<Self> {
        // Screen capture source for this platform
        let src = build_capture_element(
            #[cfg(target_os = "linux")]
            capture.pw_fd,
            #[cfg(target_os = "linux")]
            capture.node_id,
        )?;
        Self::new_with_source(src, capture, encoder_type, bitrate_kbps, browser_safe)
    }

    /// Like [`Self::new_with_profile`], with the video taken from `src` instead of
    /// the screen. Tests use it to put a test picture through the real encoder
    /// and WebRTC chain, because the screen needs a person to approve the portal.
    pub fn new_with_source(
        src: gst::Element,
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
        browser_safe: bool,
    ) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-sender");

        // The compositor decides the pixel format of `pipewiresrc`, and a portal
        // stream often gives only a *maximum* framerate, not a fixed one. If we
        // pass that directly to a hardware encoder, which takes only a few
        // formats, nothing matches and the source fails:
        //
        // ```text
        // pipewiresrc0: stream error: no more input formats
        // streaming stopped, reason not-negotiated (-4)
        // ```
        //
        // `videoconvert` allows any raw format, and `videorate` converts the
        // variable rate into the fixed framerate asked by the capsfilter below.
        // Without it the source cannot satisfy that filter.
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
                    // Force 4:2:0, else `videoconvert` may choose 4:4:4 for an RGB
                    // desktop, and baseline H.264 profile rejects that.
                    .field("format", "NV12")
                    .field("framerate", gst::Fraction::new(capture.framerate as i32, 1))
                    .build(),
            )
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

        // Restrict only the alignment. `vtenc_h264` gives only
        // `stream-format=avc` and has no `profile` field, so asking byte-stream
        // or high profile directly from the encoder breaks this link on macOS.
        // The AirPlay pipeline had the same bug. This chain has no h264parse to
        // convert, but it is not needed: `rtph264pay` accepts both avc and
        // byte-stream, so let them negotiate. It is correct and also simpler.
        let mut h264 = gst::Caps::builder("video/x-h264").field("alignment", "au");
        if browser_safe {
            h264 = h264.field(
                "profile",
                gst::List::new(["constrained-baseline", "baseline"]),
            );
        }
        let h264_caps = gst::ElementFactory::make("capsfilter")
            .property("caps", h264.build())
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264 capsfilter: {e}")))?;

        // `aggregate-mode` is a GEnum. `.property(_, 1i32)` panics inside
        // `.build()` with "can't be set from the given type", so we must use
        // `property_from_str`.
        let rtppay = gst::ElementFactory::make("rtph264pay")
            .property("config-interval", -1i32)
            .property_from_str("aggregate-mode", "zero-latency")
            .property("mtu", 1200u32)
            .property("pt", 96u32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtph264pay: {e}")))?;

        // These four caps fields are compulsory. Without fixed RTP caps the
        // payloader gives `payload` as a *range*, webrtcbin cannot make an
        // m-line from that, and `create-offer` still succeeds but the SDP has
        // no media section at all. So the session negotiates and no video
        // comes, with no error. The types also matter: `payload` and
        // `clock-rate` are gint, and `encoding-name` is upper-case.
        let rtp_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("application/x-rtp")
                    .field("media", "video")
                    .field("encoding-name", "H264")
                    .field("payload", 96i32)
                    .field("clock-rate", 90000i32)
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtp capsfilter: {e}")))?;

        // This queue must never be leaky. It holds RTP packets, not frames. If
        // any one is lost, the picture stays broken till the next keyframe, and
        // a keyframe is a burst of packets which overflows a small queue.
        let rtp_queue = gst::ElementFactory::make("queue")
            .name("rtp_queue")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtp queue: {e}")))?;

        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .name("send")
            .property_from_str("bundle-policy", "max-bundle")
            .property("latency", 40u32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("webrtcbin: {e}")))?;

        // For debugging: if OPENPLAY_DUMP_CAPTURE is set, log what the capture
        // source is really producing, before anything else touches it. A fully
        // green picture at the other end means either blank capture or wrong
        // conversion, and we cannot tell which from downstream. The
        // encode/decode chain is proven fine with videotestsrc.
        if std::env::var("OPENPLAY_DUMP_CAPTURE").is_ok() {
            if let Some(pad) = src.static_pad("src") {
                let seen = std::sync::atomic::AtomicUsize::new(0);
                pad.add_probe(gst::PadProbeType::BUFFER, move |_, probe_info| {
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n < 5 {
                        if let Some(gst::PadProbeData::Buffer(buf)) = &probe_info.data {
                            if let Ok(map) = buf.map_readable() {
                                let d = map.as_slice();
                                let nonzero = d.iter().filter(|b| **b != 0).count();
                                let max = d.iter().copied().max().unwrap_or(0);
                                let sum: u64 = d.iter().map(|b| *b as u64).sum();
                                tracing::warn!(
                                    frame = n,
                                    bytes = d.len(),
                                    nonzero,
                                    pct_nonzero = (nonzero * 100) / d.len().max(1),
                                    max,
                                    mean = sum / d.len().max(1) as u64,
                                    "Captured buffer contents"
                                );
                            }
                        }
                    }
                    gst::PadProbeReturn::Ok
                });
            }
        }

        pipeline
            .add_many([
                &src,
                &videoconvert,
                &videorate,
                &capsfilter,
                &video_queue,
                &encoder,
                &h264_caps,
                &rtppay,
                &rtp_caps,
                &rtp_queue,
                &webrtcbin,
            ])
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;

        gst::Element::link_many([
            &src,
            &videoconvert,
            &videorate,
            &capsfilter,
            &video_queue,
            &encoder,
            &h264_caps,
            &rtppay,
            &rtp_caps,
            &rtp_queue,
        ])
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;

        let rtp_queue_src = rtp_queue
            .static_pad("src")
            .context("No src pad on rtp_queue")?;
        let webrtc_sink = webrtcbin.request_pad_simple("sink_%u").context(
            "webrtcbin refused a sink pad. This is what a missing libnice plugin \
             looks like — install gstreamer1.0-nice and check `gst-inspect-1.0 nicesrc`",
        )?;
        rtp_queue_src
            .link(&webrtc_sink)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link to webrtcbin: {e}")))?;

        // Crop and scale come before the queue, so nothing outside the selected
        // area reaches the encoder, and the encoder has less work.
        let mut extra = Vec::new();
        let crop = capture.crop.fitted(capture.width, capture.height);
        if !crop.is_none() {
            let videocrop = gst::ElementFactory::make("videocrop")
                .property("left", crop.left as i32)
                .property("top", crop.top as i32)
                .property("right", crop.right as i32)
                .property("bottom", crop.bottom as i32)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("videocrop: {e}")))?;
            extra.push(videocrop);
        }
        let (width, height) = (
            capture.width.saturating_sub(crop.left + crop.right),
            capture.height.saturating_sub(crop.top + crop.bottom),
        );
        if let Some((width, height)) = capture
            .max_height
            .and_then(|max| scaled_size(width, height, max))
        {
            let videoscale = gst::ElementFactory::make("videoscale")
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("videoscale: {e}")))?;
            let size = gst::ElementFactory::make("capsfilter")
                .property(
                    "caps",
                    gst::Caps::builder("video/x-raw")
                        .field("width", width as i32)
                        .field("height", height as i32)
                        .build(),
                )
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("size capsfilter: {e}")))?;
            extra.extend([videoscale, size]);
        }
        if !extra.is_empty() {
            pipeline
                .add_many(&extra)
                .map_err(|e| PipelineError::Gstreamer(format!("Failed to add crop/scale: {e}")))?;
            capsfilter.unlink(&video_queue);
            let chain: Vec<&gst::Element> = std::iter::once(&capsfilter)
                .chain(&extra)
                .chain(std::iter::once(&video_queue))
                .collect();
            gst::Element::link_many(chain)
                .map_err(|e| PipelineError::Gstreamer(format!("Failed to link crop/scale: {e}")))?;
        }

        let counters = Arc::new(StreamCounters::default());
        let encoded = encoder.static_pad("src").context("No src pad on encoder")?;
        counters.watch_video(&encoded);

        info!(
            encoder = encoder_type.factory_name(),
            bitrate_kbps,
            framerate = capture.framerate,
            "Sender pipeline created"
        );

        Ok(Self {
            pipeline,
            webrtcbin,
            encoder_type,
            counters,
        })
    }

    /// Adds an audio track from `source`. Call this before [`Self::start`],
    /// because the offer has only what exists at the time of making it.
    pub fn add_audio(&self, source: gst::Element) -> Result<()> {
        attach_audio(&self.pipeline, &self.webrtcbin, source, &self.counters)
    }

    /// Totals of encoded media going out of this pipeline.
    pub fn counters(&self) -> Arc<StreamCounters> {
        Arc::clone(&self.counters)
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    pub fn webrtcbin(&self) -> &gst::Element {
        &self.webrtcbin
    }

    pub fn encoder_type(&self) -> EncoderType {
        self.encoder_type
    }

    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Sender pipeline started");
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Null)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Sender pipeline stopped");
        Ok(())
    }

    pub fn setup_bus_watch<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static,
    {
        let bus = self.pipeline.bus().context("Pipeline has no bus")?;
        bus.set_sync_handler(callback);
        debug!("Bus watch set up");
        Ok(())
    }
}

/// Element which captures the sound playing on the computer.
pub fn system_audio_source() -> Result<gst::Element> {
    #[cfg(target_os = "linux")]
    {
        // Monitor of the default output. Both PulseAudio and PipeWire's
        // PulseAudio server give this. It is not the microphone.
        gst::ElementFactory::make("pulsesrc")
            .property("device", "@DEFAULT_MONITOR@")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("pulsesrc: {e}")).into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(PipelineError::MissingElement("sharing system audio needs Linux".to_string()).into())
    }
}

/// Encodes `source` to Opus and links it to a new pad of `webrtcbin`.
pub fn attach_audio(
    pipeline: &gst::Pipeline,
    webrtcbin: &gst::Element,
    source: gst::Element,
    counters: &Arc<StreamCounters>,
) -> Result<()> {
    let make = |factory: &str| {
        gst::ElementFactory::make(factory)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("{factory}: {e}")))
    };

    let queue = make("queue")?;
    let convert = make("audioconvert")?;
    let resample = make("audioresample")?;
    let encoder = make("opusenc")?;
    let pay = gst::ElementFactory::make("rtpopuspay")
        .property("pt", 97u32)
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("rtpopuspay: {e}")))?;
    // Fixed caps, same reason as in the video payloader.
    let rtp_caps = gst::ElementFactory::make("capsfilter")
        .property(
            "caps",
            gst::Caps::builder("application/x-rtp")
                .field("media", "audio")
                .field("encoding-name", "OPUS")
                .field("payload", 97i32)
                .field("clock-rate", 48000i32)
                .build(),
        )
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("audio rtp capsfilter: {e}")))?;

    let chain = [
        &source, &queue, &convert, &resample, &encoder, &pay, &rtp_caps,
    ];
    pipeline
        .add_many(chain)
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to add audio chain: {e}")))?;
    gst::Element::link_many(chain)
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link audio chain: {e}")))?;

    counters.watch_audio(&encoder.static_pad("src").context("No src pad on opusenc")?);

    let sink = webrtcbin
        .request_pad_simple("sink_%u")
        .context("webrtcbin refused an audio sink pad")?;
    rtp_caps
        .static_pad("src")
        .context("No src pad on audio capsfilter")?
        .link(&sink)
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link audio: {e}")))?;

    Ok(())
}

impl Drop for SenderPipeline {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}
