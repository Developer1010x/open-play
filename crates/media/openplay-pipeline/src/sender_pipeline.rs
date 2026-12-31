//! OpenPlay sender pipeline: screen capture, H.264, then `webrtcbin`; sound is optional.
//! Chain: capture → crop and scale (when asked for) → videoconvert → videorate or `steady` →
//! capsfilter → queue → encoder → capsfilter → rtph264pay → capsfilter → queue → webrtcbin.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer_webrtc as gst_webrtc;
use tracing::{debug, error, info};

use crate::capture_config::{scaled_size, CaptureConfig, Crop};
use crate::encoder::{build_capture_element, configure_encoder, set_encoder_bitrate, EncoderType};
use crate::pace::pace;
use crate::stats::StreamCounters;
use crate::steady::steady_rate;
use crate::webrtc::stop_pipeline;
use crate::PipelineError;

/// Seconds between regular keyframes.
const KEYFRAME_SECONDS: u32 = 3;

/// Keyframes asked for sooner than this after the last one wait their turn.
const KEYFRAME_SPACING: gst::ClockTime = gst::ClockTime::from_mseconds(300);

/// OpenPlay sender pipeline: screen capture, encode, then WebRTC.
pub struct SenderPipeline {
    pipeline: gst::Pipeline,
    webrtcbin: gst::Element,
    encoder: gst::Element,
    encoder_type: EncoderType,
    counters: Arc<StreamCounters>,
    /// Whether a keyframe is forced each second (see `receiver_repairs_losses`).
    every_second: Arc<AtomicBool>,
}

impl SenderPipeline {
    /// Creates a new sender pipeline.
    pub fn new(
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
    ) -> Result<Self> {
        // Screen capture source for this platform
        let src = build_capture_element(
            #[cfg(target_os = "linux")]
            capture.pw_fd,
            #[cfg(target_os = "linux")]
            capture.node_id,
            #[cfg(target_os = "macos")]
            capture,
        )?;
        // A Wayland compositor sends only what changes, and so does the extra
        // display of a Second Screen on a Mac: see `steady`.
        #[cfg(target_os = "macos")]
        let steady = capture.display_id.is_some();
        #[cfg(not(target_os = "macos"))]
        let steady = cfg!(target_os = "linux");
        Self::build(src, capture, encoder_type, bitrate_kbps, steady)
    }

    /// The same pipeline fed by `src` instead of the screen. The tests use it to
    /// send a known picture through the real chain.
    pub fn with_source(
        src: gst::Element,
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
    ) -> Result<Self> {
        Self::build(src, capture, encoder_type, bitrate_kbps, false)
    }

    /// `steady`: the source sends a frame only when the picture changes.
    fn build(
        src: gst::Element,
        capture: &CaptureConfig,
        encoder_type: EncoderType,
        bitrate_kbps: u32,
        steady: bool,
    ) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-sender");
        if steady {
            // `pipewiresrc` offers a clock which follows the stream, so it may
            // stand still with the screen.
            pipeline.use_clock(Some(&gst::SystemClock::obtain()));
        }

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

        let (rate_in, rate_out) = if steady {
            let (into, out) = steady_rate(capture.framerate)?;
            (into, Some(out))
        } else {
            let videorate = gst::ElementFactory::make("videorate")
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("videorate: {e}")))?;
            (videorate, None)
        };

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
        // A keyframe every few seconds, for a receiver that repairs losses
        // (NACK) and asks for a keyframe when it cannot. Fewer of them leave
        // more bits for the rest: in `tests/picture.rs` (x264, 1440x900 text,
        // 6 Mbps asked) every 30 frames gave 26.1 dB at 5.9 Mbps, every 90 gave
        // 27.5 dB at 4.8 Mbps. Until the answer shows the receiver is such a
        // one, and for good if it is not, one a second is forced as before
        // (see `Self::receiver_repairs_losses`).
        set_keyframe_interval(
            &encoder,
            encoder_type,
            capture.framerate.saturating_mul(KEYFRAME_SECONDS),
        );
        let every_second = Arc::new(AtomicBool::new(true));
        force_keyframes_every(&encoder, capture.framerate, Arc::clone(&every_second))?;
        // The receiver asks for a keyframe for each loss it could not repair. In
        // a burst of losses, answering every one would send keyframes (the
        // largest frames there are) into a link that is already failing.
        if encoder.has_property("min-force-key-unit-interval", None) {
            encoder.set_property("min-force-key-unit-interval", KEYFRAME_SPACING.nseconds());
        }

        // Restrict only the alignment. `vtenc_h264` gives only
        // `stream-format=avc` and has no `profile` field, so asking byte-stream
        // or high profile directly from the encoder breaks this link on macOS.
        // The AirPlay pipeline had the same bug. This chain has no h264parse to
        // convert, but it is not needed: `rtph264pay` accepts both avc and
        // byte-stream, so let them negotiate. It is correct and also simpler.
        let h264_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-h264")
                    .field("alignment", "au")
                    .build(),
            )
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

        // Crop and scale come first, before any conversion, so a 4K desktop cast
        // at 720p does not convert and rate-convert full-size frames. The chain
        // always ends in an even, fixed (or even-stepped) size: encoders refuse
        // or garble odd sizes, also after a window resize.
        let size_chain = size_chain(capture)?;
        let source_size = source_size_filter(capture)?;

        let mut all: Vec<&gst::Element> = vec![&src];
        all.extend(source_size.iter());
        all.extend(size_chain.iter());
        all.extend([&videoconvert, &rate_in]);
        let before = all.len();
        all.extend(rate_out.iter());
        all.extend([
            &capsfilter,
            &video_queue,
            &encoder,
            &h264_caps,
            &rtppay,
            &rtp_caps,
            &rtp_queue,
        ]);
        pipeline
            .add_many(all.iter().copied().chain(std::iter::once(&webrtcbin)))
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add elements: {e}")))?;
        // The steady rate is two ends with a thread between them, not a link.
        let chains = if rate_out.is_some() {
            vec![&all[..before], &all[before..]]
        } else {
            vec![&all[..]]
        };
        for chain in chains {
            gst::Element::link_many(chain)
                .map_err(|e| PipelineError::Gstreamer(format!("Failed to link elements: {e}")))?;
        }

        let rtp_queue_src = rtp_queue
            .static_pad("src")
            .context("No src pad on rtp_queue")?;
        pace(&rtp_queue_src);
        let webrtc_sink = webrtcbin.request_pad_simple("sink_%u").context(
            "webrtcbin refused a sink pad. This is what a missing libnice plugin \
             looks like — install gstreamer1.0-nice and check `gst-inspect-1.0 nicesrc`",
        )?;
        // Keep the last packets and send one again when the receiver misses it.
        // A receiver without this simply never asks (its answer has no `nack`).
        // Video only: a lost video packet breaks every frame until the next
        // keyframe, while Opus hides a lost 20 ms packet itself, and the sound
        // plays 100 ms behind, so a resent one would mostly come too late.
        webrtc_sink
            .property::<gst_webrtc::WebRTCRTPTransceiver>("transceiver")
            .set_property("do-nack", true);
        rtp_queue_src
            .link(&webrtc_sink)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link to webrtcbin: {e}")))?;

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
            encoder,
            encoder_type,
            counters,
            every_second,
        })
    }

    /// Tells the pipeline what the receiver answered. A receiver whose answer
    /// has NACK for video repairs losses and asks for keyframes, so the
    /// forced keyframe each second stops. One without it (an older receiver)
    /// keeps it, so a loss there breaks the picture for a second at most.
    pub fn receiver_repairs_losses(&self, answer_sdp: &str) {
        let repairs = video_has_nack(answer_sdp);
        self.every_second.store(!repairs, Ordering::Relaxed);
        info!(repairs, "Receiver's answer read");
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

    /// The `webrtcbin` element, for the WebRTC session layer (`webrtc.rs`).
    pub fn webrtcbin(&self) -> &gst::Element {
        &self.webrtcbin
    }

    /// Asks the encoder for a keyframe with fresh SPS/PPS right now. Call it
    /// when the link connects, so the receiver does not wait for the next one.
    pub fn request_keyframe(&self) {
        if let Some(pad) = self.encoder.static_pad("src") {
            force_keyframe(&pad);
        }
    }

    pub fn encoder_type(&self) -> EncoderType {
        self.encoder_type
    }

    /// Changes the video bitrate while the cast runs. See
    /// [`set_encoder_bitrate`] for how each encoder takes it. Returns `false`
    /// if this encoder cannot change it.
    pub fn set_bitrate(&self, bitrate_kbps: u32) -> bool {
        set_encoder_bitrate(&self.encoder, self.encoder_type, bitrate_kbps)
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Sender pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        stop_pipeline(&self.pipeline, &self.webrtcbin)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Sender pipeline stopped");
        Ok(())
    }

    /// Installs `callback` as the bus's sync handler; it runs on the thread that posts each message.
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

/// Sends the upstream force-key-unit event from `encoder_src`'s pad.
fn force_keyframe(encoder_src: &gst::Pad) {
    let event = gstreamer_video::UpstreamForceKeyUnitEvent::builder()
        .all_headers(true)
        .build();
    if !encoder_src.send_event(event) {
        debug!("Encoder did not take the keyframe request");
    }
}

/// Asks `encoder` for a keyframe every `frames` input frames while `on` is set.
fn force_keyframes_every(encoder: &gst::Element, frames: u32, on: Arc<AtomicBool>) -> Result<()> {
    let frames = frames.max(1);
    let sink = encoder
        .static_pad("sink")
        .context("No sink pad on encoder")?;
    let src = encoder.static_pad("src").context("No src pad on encoder")?;
    let seen = AtomicU32::new(0);
    sink.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
        let n = seen.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(frames) && on.load(Ordering::Relaxed) {
            force_keyframe(&src);
        }
        gst::PadProbeReturn::Ok
    });
    Ok(())
}

/// Whether the video section of an SDP has plain NACK feedback
/// (`a=rtcp-fb:<pt> nack`, not only `nack pli`).
pub fn video_has_nack(sdp: &str) -> bool {
    let mut in_video = false;
    for line in sdp.lines().map(str::trim) {
        if line.starts_with("m=") {
            in_video = line.starts_with("m=video ");
        } else if in_video && line.starts_with("a=rtcp-fb:") && line.ends_with(" nack") {
            return true;
        }
    }
    false
}

/// Sets how many frames lie between keyframes, for whatever property name this
/// encoder has. A missing property is skipped: this is only a refinement.
fn set_keyframe_interval(encoder: &gst::Element, encoder_type: EncoderType, frames: u32) {
    let frames = frames.max(1);
    let name = match encoder_type {
        EncoderType::VaH264 | EncoderType::VaH264Lp | EncoderType::X264 => "key-int-max",
        EncoderType::VaapiH264 => "keyframe-period",
        EncoderType::NvH264 => "gop-size",
        EncoderType::VtH264 => "max-keyframe-interval",
        EncoderType::MfH264 => "gop-size",
    };
    let Some(spec) = encoder.find_property(name) else {
        return;
    };
    // The property types differ (signed or unsigned), so set by value type.
    if spec.value_type() == glib::Type::I32 {
        encoder.set_property(name, frames as i32);
    } else if spec.value_type() == glib::Type::U32 {
        encoder.set_property(name, frames);
    }
}

/// Size asked of a source that leaves the size to us when nobody picked one.
/// GNOME offers its virtual monitor with this as the default.
const UNPICKED_SIZE: (u32, u32) = (1280, 720);

/// For a source with no size of its own (a Second Screen, some windows): a
/// filter right after the source which says what size we want. Nothing may
/// stand between the two, because a scaler would accept any size upstream.
/// `None` when the size is known.
///
/// * `capture.virtual_size` picked: that size and no other.
/// * Not picked: the receiver's screen, or [`UNPICKED_SIZE`], first, then any size, for a source that has
///   a size but did not tell us. Without the first choice we would only say
///   "any even size from 2x2", and GNOME takes the smallest: a Second Screen of
///   2x2 pixels, which no receiver could show (25 Dec 2026).
fn source_size_filter(capture: &CaptureConfig) -> Result<Option<gst::Element>> {
    if capture.virtual_size.is_none() && capture.size_known {
        return Ok(None);
    }
    let (width, height) = capture
        .virtual_size
        .or(capture.preferred_size)
        .unwrap_or(UNPICKED_SIZE);
    let sized = gst::Structure::builder("video/x-raw")
        .field("width", width as i32)
        .field("height", height as i32)
        .build();
    let mut caps = gst::Caps::builder_full().structure(sized);
    if capture.virtual_size.is_none() {
        caps = caps.structure(gst::Structure::new_empty("video/x-raw"));
    }
    gst::ElementFactory::make("capsfilter")
        .name("source_size")
        .property("caps", caps.build())
        .build()
        .map(Some)
        .map_err(|e| PipelineError::MissingElement(format!("source size capsfilter: {e}")).into())
}

/// Crop, then scale, ending in a size an encoder can take. Goes before any
/// colour or rate conversion.
///
/// * Size known: crop as asked. If the picture is taller than `max_height`,
///   fix the even target size; else allow any even size.
/// * Size unknown (Second Screen, some windows): the numbers in `capture` are
///   a guess, so no crop and no fixed size. Only limit the height, keep square
///   pixels and even sizes, and let videoscale keep the aspect ratio.
fn size_chain(capture: &CaptureConfig) -> Result<Vec<gst::Element>> {
    let even = |min: i32, max: i32| gst::IntRange::<i32>::with_step(min, max, 2);
    let mut chain = Vec::new();
    let mut caps = gst::Caps::builder("video/x-raw");
    if capture.size_known {
        let asked = capture.crop.fitted(capture.width, capture.height);
        let crop = odd_cut(asked, capture.width, capture.height);
        // Always there, so a window resized to an odd size is cut too
        // (with nothing to cut it passes frames through untouched).
        let videocrop = gst::ElementFactory::make("videocrop")
            .property("left", crop.left as i32)
            .property("top", crop.top as i32)
            .property("right", crop.right as i32)
            .property("bottom", crop.bottom as i32)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("videocrop: {e}")))?;
        recut_on_resize(&videocrop, asked)?;
        chain.push(videocrop);
        let (width, height) = (
            capture.width.saturating_sub(crop.left + crop.right),
            capture.height.saturating_sub(crop.top + crop.bottom),
        );
        caps = match capture
            .max_height
            .and_then(|max| scaled_size(width, height, max))
        {
            Some((w, h)) => caps.field("width", w as i32).field("height", h as i32),
            None => caps
                .field("width", even(2, 16384))
                .field("height", even(2, 16384)),
        };
    } else {
        caps = caps
            .field("width", even(2, 16384))
            .field(
                "height",
                even(
                    2,
                    capture.max_height.map_or(16384, |h| (h.max(2) & !1) as i32),
                ),
            )
            .field("pixel-aspect-ratio", gst::Fraction::new(1, 1));
    }
    let videoscale = gst::ElementFactory::make("videoscale")
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("videoscale: {e}")))?;
    let size = gst::ElementFactory::make("capsfilter")
        .property("caps", caps.build())
        .build()
        .map_err(|e| PipelineError::MissingElement(format!("size capsfilter: {e}")))?;
    chain.extend([videoscale, size]);
    Ok(chain)
}

/// `crop` plus a cut of an odd last column and row, for a `width` x `height`
/// picture. 4:2:0 needs an even size, and cutting one pixel keeps every other
/// pixel as it was, where scaling by a fraction of a pixel blurs them all
/// (13 dB against the source for 641x479, in `tests/picture.rs`). A side of 1
/// or 2 pixels is left whole (a 1-pixel one would become 0); `videoscale`
/// then scales it like any size the caps after it do not allow.
fn odd_cut(crop: Crop, width: u32, height: u32) -> Crop {
    let odd = |left: u32| u32::from(left > 2 && left % 2 == 1);
    Crop {
        right: crop.right + odd(width.saturating_sub(crop.left + crop.right)),
        bottom: crop.bottom + odd(height.saturating_sub(crop.top + crop.bottom)),
        ..crop
    }
}

/// Redoes the odd cut of `videocrop` whenever the size coming in changes (a
/// window resized during the cast), before the element sees the new size.
fn recut_on_resize(videocrop: &gst::Element, asked: Crop) -> Result<()> {
    let pad = videocrop
        .static_pad("sink")
        .context("No sink pad on videocrop")?;
    pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |pad, info| {
        let Some(gst::PadProbeData::Event(event)) = &info.data else {
            return gst::PadProbeReturn::Ok;
        };
        let gst::EventView::Caps(caps) = event.view() else {
            return gst::PadProbeReturn::Ok;
        };
        let Some(s) = caps.caps().structure(0) else {
            return gst::PadProbeReturn::Ok;
        };
        let (Ok(width), Ok(height)) = (s.get::<i32>("width"), s.get::<i32>("height")) else {
            return gst::PadProbeReturn::Ok;
        };
        let crop = odd_cut(asked, width.max(0) as u32, height.max(0) as u32);
        if let Some(videocrop) = pad.parent_element() {
            videocrop.set_property("right", crop.right as i32);
            videocrop.set_property("bottom", crop.bottom as i32);
        }
        gst::PadProbeReturn::Ok
    })
    .context("Could not watch the captured size")?;
    Ok(())
}

/// Whether this build can capture the sound playing on the computer at all.
/// The window asks this before it offers "Share computer sound", so the box
/// is not offered where a cast with it would only fail.
///
/// Linux: yes. Windows: yes by code (WASAPI loopback), never run on a Windows
/// computer. macOS: no, GStreamer has no element for it.
pub fn system_audio_supported() -> bool {
    cfg!(any(target_os = "linux", target_os = "windows"))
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
    #[cfg(target_os = "windows")]
    {
        // What the default output device plays, by WASAPI loopback. It is not
        // the microphone. `wasapi2src` is the current element (its `loopback`
        // is there from GStreamer 1.20); `wasapisrc` is the older one with
        // the same property. Never run on a Windows computer.
        let loopback = |factory: &str| {
            gst::ElementFactory::make(factory)
                .property("loopback", true)
                .property("low-latency", true)
                .build()
        };
        loopback("wasapi2src")
            .or_else(|_| loopback("wasapisrc"))
            .map_err(|e| {
                PipelineError::MissingElement(format!("wasapi2src, wasapisrc: {e}")).into()
            })
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err(PipelineError::MissingElement(
            "sharing computer sound is not built for this system".to_string(),
        )
        .into())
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
        if let Err(e) = stop_pipeline(&self.pipeline, &self.webrtcbin) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gstreamer_app as gst_app;

    /// Where the window does not offer "Share computer sound", asking for the
    /// source fails with a sentence, it does not panic or give another device.
    #[test]
    fn the_sound_source_is_refused_where_it_is_not_supported() {
        gst::init().unwrap();
        assert_eq!(
            system_audio_supported(),
            cfg!(any(target_os = "linux", target_os = "windows"))
        );
        if !system_audio_supported() {
            let refused = system_audio_source().unwrap_err().to_string();
            assert!(refused.contains("not built for this system"), "{refused}");
        }
    }

    /// On Windows the source is the loopback of the output device, never the
    /// microphone: the element exists and takes both properties.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_windows_sound_source_is_a_wasapi_loopback() {
        gst::init().unwrap();
        let source = system_audio_source().expect("wasapi2src or wasapisrc with loopback");
        assert!(source.property::<bool>("loopback"));
        let factory = source.factory().expect("a factory").name();
        assert!(
            factory == "wasapi2src" || factory == "wasapisrc",
            "{factory}"
        );
    }

    fn config(width: u32, height: u32, max_height: Option<u32>, known: bool) -> CaptureConfig {
        #[cfg(target_os = "linux")]
        let mut c = CaptureConfig::new(0, 0, width, height, 30);
        #[cfg(not(target_os = "linux"))]
        let mut c = CaptureConfig::new(width, height, 30);
        c.max_height = max_height;
        c.size_known = known;
        c
    }

    /// A still desktop (two frames a second) must reach the encoder's far side
    /// at the full rate, or a phone's decoder shows it late.
    #[test]
    fn a_still_screen_is_encoded_at_the_full_rate() {
        gst::init().unwrap();
        let src = gst::parse::bin_from_description(
            "videotestsrc is-live=true ! capsfilter caps=video/x-raw,format=BGRx,width=1280,height=800,framerate=2/1",
            true,
        )
        .unwrap();
        let capture = config(1280, 800, None, true);
        let sender =
            SenderPipeline::build(src.upcast(), &capture, EncoderType::X264, 2000, true).unwrap();
        // Nobody takes the packets here: a full queue would stop the encoder.
        let packets = sender.pipeline.by_name("rtp_queue").unwrap();
        packets.set_property("max-size-buffers", 0u32);
        packets.set_property("max-size-bytes", 0u32);
        packets.set_property("max-size-time", 0u64);
        let encoded = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&encoded);
        sender.encoder.static_pad("src").unwrap().add_probe(
            gst::PadProbeType::BUFFER,
            move |_, _| {
                seen.fetch_add(1, Ordering::Relaxed);
                gst::PadProbeReturn::Ok
            },
        );
        sender.start().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        sender.stop().unwrap();
        let frames = encoded.load(Ordering::Relaxed);
        assert!(frames > 60, "{frames} frames encoded in 3 s");
    }

    /// Pushes a `w` x `h` test picture through the size chain, returns the size out.
    fn size_after(capture: &CaptureConfig, w: i32, h: i32) -> (i32, i32) {
        gst::init().unwrap();
        let src = gst::ElementFactory::make("videotestsrc")
            .property("num-buffers", 2i32)
            .build()
            .unwrap();
        let input = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("width", w)
                    .field("height", h)
                    .build(),
            )
            .build()
            .unwrap();
        let sink = gst_app::AppSink::builder().build();
        let pipeline = gst::Pipeline::new();
        let chain = size_chain(capture).unwrap();
        let mut all: Vec<&gst::Element> = vec![&src, &input];
        all.extend(chain.iter());
        all.push(sink.upcast_ref());
        pipeline.add_many(all.iter().copied()).unwrap();
        gst::Element::link_many(all).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sample = sink.pull_sample().expect("a frame");
        let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
        pipeline.set_state(gst::State::Null).unwrap();
        (s.get("width").unwrap(), s.get("height").unwrap())
    }

    #[test]
    fn nack_is_found_only_in_the_video_section() {
        let video = "m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=rtcp-fb:96 nack pli\r\n";
        assert!(!video_has_nack(video), "nack pli alone is not NACK");
        assert!(video_has_nack(&format!("{video}a=rtcp-fb:96 nack\r\n")));
        let audio = "m=audio 9 UDP/TLS/RTP/SAVPF 98\r\na=rtcp-fb:98 nack\r\n";
        assert!(!video_has_nack(&format!("{video}{audio}")));
        assert!(!video_has_nack(""));
    }

    #[test]
    fn odd_sizes_never_reach_the_encoder() {
        let (w, h) = size_after(&config(641, 479, None, true), 641, 479);
        assert_eq!((w % 2, h % 2), (0, 0), "got {w}x{h}");
    }

    #[test]
    fn an_odd_size_is_cut_not_scaled_unless_it_is_tiny() {
        // One odd column and row cut: nothing is resampled.
        assert_eq!(
            size_after(&config(641, 479, None, true), 641, 479),
            (640, 478)
        );
        // A 1-pixel side cannot lose a pixel; it is scaled to 2 instead.
        assert_eq!(size_after(&config(1, 479, None, true), 1, 479), (2, 478));
    }

    /// A 641-wide window resized to 800 during the cast: before 22 Dec 2026
    /// (round 3) the cut made for 641 stayed, so every frame was 799 wide and
    /// scaled back to an even size for the rest of the cast.
    #[test]
    fn a_resize_is_cut_again_not_scaled() {
        gst::init().unwrap();
        let caps = |w: i32, h: i32| {
            gst::Caps::builder("video/x-raw")
                .field("format", "BGRx")
                .field("width", w)
                .field("height", h)
                .field("framerate", gst::Fraction::new(30, 1))
                .build()
        };
        let src = gst_app::AppSrc::builder()
            .caps(&caps(641, 479))
            .format(gst::Format::Time)
            .build();
        let sink = gst_app::AppSink::builder().sync(false).build();
        let pipeline = gst::Pipeline::new();
        let chain = size_chain(&config(641, 479, None, true)).unwrap();
        let mut all: Vec<&gst::Element> = vec![src.upcast_ref()];
        all.extend(chain.iter());
        all.push(sink.upcast_ref());
        pipeline.add_many(all.iter().copied()).unwrap();
        gst::Element::link_many(all).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        // Every pixel different, so any scaling shows.
        let picture = |w: usize, h: usize, n: u64| {
            let bytes: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
            let mut buffer = gst::Buffer::from_mut_slice(bytes);
            buffer
                .get_mut()
                .unwrap()
                .set_pts(gst::ClockTime::from_mseconds(33 * n));
            buffer
        };
        src.push_buffer(picture(641, 479, 0)).unwrap();
        let first = sink.pull_sample().expect("first frame");
        src.set_caps(Some(&caps(800, 600)));
        let sent = picture(800, 600, 1);
        let bytes = sent.map_readable().unwrap().to_vec();
        src.push_buffer(sent).unwrap();
        let second = sink.pull_sample().expect("second frame");
        pipeline.set_state(gst::State::Null).unwrap();

        let size = |sample: &gst::Sample| {
            let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
            (
                s.get::<i32>("width").unwrap(),
                s.get::<i32>("height").unwrap(),
            )
        };
        assert_eq!(size(&first), (640, 478));
        assert_eq!(size(&second), (800, 600));
        let out = second.buffer().unwrap().map_readable().unwrap().to_vec();
        assert!(out == bytes, "the 800x600 picture was resampled");
    }

    #[test]
    fn a_known_tall_picture_is_scaled_to_the_limit() {
        assert_eq!(
            size_after(&config(1920, 1080, Some(720), true), 1920, 1080),
            (1280, 720)
        );
    }

    #[test]
    fn a_second_screen_asks_the_source_for_its_size() {
        gst::init().unwrap();
        let mut c = config(1920, 1080, None, false);
        c.virtual_size = Some((1280, 720));
        // videotestsrc, like a virtual monitor, makes whatever size it is asked for.
        let src = gst::ElementFactory::make("videotestsrc")
            .property("num-buffers", 2i32)
            .build()
            .unwrap();
        let filter = source_size_filter(&c).unwrap().expect("a size filter");
        let sink = gst_app::AppSink::builder().build();
        let pipeline = gst::Pipeline::new();
        let all: Vec<&gst::Element> = vec![&src, &filter, sink.upcast_ref()];
        pipeline.add_many(all.iter().copied()).unwrap();
        gst::Element::link_many(all).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sample = sink.pull_sample().expect("a frame");
        let s = sample.caps().unwrap().structure(0).unwrap().to_owned();
        pipeline.set_state(gst::State::Null).unwrap();
        assert_eq!(
            (
                s.get::<i32>("width").unwrap(),
                s.get::<i32>("height").unwrap()
            ),
            (1280, 720)
        );
        // An ordinary cast gets no filter.
        assert!(source_size_filter(&config(1920, 1080, None, true))
            .unwrap()
            .is_none());
    }

    /// The caps the source sees from the filter and the size chain behind it.
    fn asked_of_the_source(capture: &CaptureConfig) -> gst::Caps {
        gst::init().unwrap();
        let filter = source_size_filter(capture).unwrap().expect("a size filter");
        let chain = size_chain(capture).unwrap();
        let sink = gst::ElementFactory::make("fakesink").build().unwrap();
        let pipeline = gst::Pipeline::new();
        let mut all: Vec<&gst::Element> = vec![&filter];
        all.extend(chain.iter());
        all.push(&sink);
        pipeline.add_many(all.iter().copied()).unwrap();
        gst::Element::link_many(all).unwrap();
        filter.static_pad("sink").unwrap().query_caps(None)
    }

    /// GNOME makes a virtual monitor of the smallest size in our first choice,
    /// so that choice must be one real size. It was 2x2 on 25 Dec 2026.
    #[test]
    fn a_second_screen_with_no_size_picked_asks_for_a_real_size_first() {
        for max_height in [None, Some(720)] {
            let caps = asked_of_the_source(&config(1920, 1080, max_height, false));
            let first = caps.structure(0).unwrap();
            assert_eq!(first.get::<i32>("width"), Ok(1280), "{caps}");
            assert_eq!(first.get::<i32>("height"), Ok(720), "{caps}");
        }
    }

    /// A window whose size the portal did not give keeps its own size.
    #[test]
    fn a_source_with_its_own_unknown_size_is_still_accepted() {
        let caps = asked_of_the_source(&config(1920, 1080, None, false));
        let window = gst::Caps::builder("video/x-raw")
            .field("width", 1001i32)
            .field("height", 701i32)
            .build();
        assert!(caps.can_intersect(&window), "{caps}");
    }

    #[test]
    fn a_picked_second_screen_size_is_the_only_one_asked_for() {
        let mut c = config(1920, 1080, None, false);
        c.virtual_size = Some((2560, 1440));
        let caps = asked_of_the_source(&c);
        for s in caps.iter() {
            assert_eq!(s.get::<i32>("width"), Ok(2560), "{caps}");
            assert_eq!(s.get::<i32>("height"), Ok(1440), "{caps}");
        }
    }

    #[test]
    fn an_unknown_size_is_limited_in_height_without_a_guessed_crop() {
        // The "guess" (1920x1080) is wrong: the real picture is 1000x1000.
        let mut c = config(1920, 1080, Some(500), false);
        c.crop = crate::Crop {
            left: 400,
            top: 0,
            right: 0,
            bottom: 0,
        };
        assert_eq!(size_after(&c, 1000, 1000), (500, 500));
    }

    #[test]
    fn a_keyframe_can_be_forced() {
        gst::init().unwrap();
        if gst::ElementFactory::find("x264enc").is_none() {
            eprintln!("x264enc missing, skipping");
            return;
        }
        let pipeline = gst::parse::launch(
            "videotestsrc is-live=true ! video/x-raw,framerate=30/1 ! x264enc key-int-max=10000 tune=zerolatency ! appsink name=out sync=false",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let sink = pipeline
            .by_name("out")
            .unwrap()
            .downcast::<gst_app::AppSink>()
            .unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        // First frame is a keyframe; the next ones are not, with a GOP this long.
        for _ in 0..5 {
            sink.pull_sample().unwrap();
        }
        let enc = pipeline
            .iterate_elements()
            .into_iter()
            .flatten()
            .find(|e| e.factory().is_some_and(|f| f.name() == "x264enc"))
            .unwrap();
        force_keyframe(&enc.static_pad("src").unwrap());
        let mut saw_key = false;
        for _ in 0..10 {
            let sample = sink.pull_sample().unwrap();
            if !sample
                .buffer()
                .unwrap()
                .flags()
                .contains(gst::BufferFlags::DELTA_UNIT)
            {
                saw_key = true;
                break;
            }
        }
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(saw_key, "no keyframe after the request");
    }
}
