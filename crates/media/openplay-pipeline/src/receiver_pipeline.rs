//! OpenPlay receiver pipeline: `webrtcbin`, and a decode chain for each incoming stream.
//! Video: queue → rtph264depay → h264parse → (whole pictures only) → decoder → videoconvert → capsfilter(RGBA) → appsink.
//! Audio: rtpopusdepay → opusdec → tee, then playback and a tap for captions.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gstreamer_video::prelude::VideoFrameExt;
use gstreamer_webrtc as gst_webrtc;
use tracing::{debug, error, info, trace, warn};

use crate::bitrate::NetworkSample;
use crate::encoder::build_decoder_element;
use crate::frame_dump::FrameDump;
use crate::stats::StreamCounters;
use crate::webrtc::stop_pipeline;
use crate::whole_pictures::pass_whole_pictures_only;
use crate::PipelineError;

/// One decoded frame in tightly packed RGBA, ready for upload.
///
/// GStreamer pads each row to a stride which suits the hardware, and that is
/// mostly not `width * 4`. If we give the mapped buffer directly to a texture
/// uploader, the picture comes sheared diagonally. So we repack the rows here,
/// once, at the only place which knows the stride.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes in RGBA order, without row padding.
    pub rgba: Vec<u8>,
}

/// Called for each decoded frame, on a GStreamer streaming thread.
pub type FrameHandler = Arc<dyn Fn(VideoFrame) + Send + Sync>;

/// Jitter buffer of the receiver's `webrtcbin`. The default is 200 ms while the
/// sender uses 40 ms, which leaves audio and video far apart. 100 ms is a
/// middle value which still absorbs normal Wi-Fi jitter.
const RECEIVER_LATENCY_MS: u32 = 100;

/// Jitter buffer of the video alone: how long a lost packet may take to come
/// again. It costs nothing while no packet is lost, as packets in order leave
/// at once and the picture is shown without waiting for the clock. Only a gap
/// waits, for at most this long, and a round trip on Wi-Fi can reach 200 ms.
/// Audio keeps [`RECEIVER_LATENCY_MS`]: the video sink does not sync, so this
/// does not delay the sound.
const VIDEO_LATENCY_MS: u32 = 200;

/// Session bandwidth told to RTP on the receiving side, in bits per second.
/// RTCP gets 5 % of it, so reports (and the NACKs in them) may go out about
/// every 10 ms, some 80 kbps back to the sender. In `tests/picture.rs`, with
/// 3 % loss in bursts of 8 and a 120 ms round trip, 1 Mbps still froze the
/// picture for 0.9 s once; 2 Mbps for 0.2 s.
const FEEDBACK_BANDWIDTH: f64 = 2_000_000.0;

/// Receives mono 16 kHz `f32` samples of one cast's sound, on a GStreamer
/// streaming thread. It must return quickly: copy and hand over, nothing more.
pub type CaptionTap = Box<CaptionTapFn>;
type CaptionTapFn = dyn Fn(&[f32]) + Send + Sync;

/// Sample rate of the caption tap, in Hz.
pub const CAPTION_SAMPLE_RATE: u32 = 16_000;

/// Volume and mute of one receiver's sound.
///
/// The window changes it and the pipeline's `volume` element follows. It is
/// cheap to clone and every clone is the same control. Values set before the
/// audio pad exists are kept and applied when the element is made, so a video
/// cast with no audio is not affected.
#[derive(Clone, Default)]
pub struct AudioControl {
    inner: Arc<AudioControlInner>,
}

struct AudioControlInner {
    /// 0 to 100.
    volume_percent: AtomicU32,
    muted: AtomicBool,
    /// Set once an audio chain is being built, so there is only ever one.
    claimed: AtomicBool,
    element: Mutex<Option<gst::Element>>,
    /// Bytes which reached the playback branch (after the tee, before `volume`).
    played_bytes: AtomicU64,
    /// The caption tap, if any. Set means the valve is open.
    tap: Mutex<Option<Arc<CaptionTapFn>>>,
    /// The valve of the tap branch, once the audio chain exists.
    valve: Mutex<Option<gst::Element>>,
}

impl Default for AudioControlInner {
    fn default() -> Self {
        Self {
            volume_percent: AtomicU32::new(100),
            muted: AtomicBool::new(false),
            claimed: AtomicBool::new(false),
            element: Mutex::new(None),
            played_bytes: AtomicU64::new(0),
            tap: Mutex::new(None),
            valve: Mutex::new(None),
        }
    }
}

impl std::fmt::Debug for AudioControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioControl")
            .field("volume_percent", &self.volume_percent())
            .field("muted", &self.muted())
            .finish()
    }
}

impl AudioControl {
    /// Level from 0 to 100. Default is 100.
    pub fn volume_percent(&self) -> u32 {
        self.inner.volume_percent.load(Ordering::Relaxed)
    }

    /// Sets the level. A value above 100 is taken as 100.
    pub fn set_volume_percent(&self, percent: u32) {
        self.inner
            .volume_percent
            .store(percent.min(100), Ordering::Relaxed);
        self.apply();
    }

    pub fn muted(&self) -> bool {
        self.inner.muted.load(Ordering::Relaxed)
    }

    /// Mutes or unmutes. The level is kept, so unmuting gives back the same sound.
    pub fn set_muted(&self, muted: bool) {
        self.inner.muted.store(muted, Ordering::Relaxed);
        self.apply();
    }

    /// Sets or clears the caption tap. With a tap set the valve is open and
    /// the callback gets mono 16 kHz samples ([`CAPTION_SAMPLE_RATE`]) taken
    /// before `volume`, so mute and the slider do not change them. With `None`
    /// the valve is closed and no sample leaves GStreamer. Safe to call before
    /// the audio chain exists; the state is applied when it is built.
    ///
    /// The callback runs on a GStreamer streaming thread of the tap branch
    /// only. That branch is leaky, so a slow callback loses tap audio and never
    /// delays playback. A panic in the callback clears the tap and is logged
    /// without its content; the cast goes on.
    pub fn set_caption_tap(&self, tap: Option<CaptionTap>) {
        *self.inner.tap.lock().unwrap_or_else(|e| e.into_inner()) = tap.map(Arc::from);
        self.apply_tap();
    }

    /// Bytes of decoded sound which reached the playback branch so far.
    pub fn played_bytes(&self) -> u64 {
        self.inner.played_bytes.load(Ordering::Relaxed)
    }

    /// Whether the valve of the tap branch is open right now, read from the
    /// element itself. `false` while the audio chain does not exist.
    pub fn caption_tap_open(&self) -> bool {
        self.inner
            .valve
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|valve| !valve.property::<bool>("drop"))
    }

    fn apply_tap(&self) {
        let open = self
            .inner
            .tap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if let Some(valve) = self
            .inner
            .valve
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            valve.set_property("drop", !open);
        }
    }

    /// Hands one buffer of tap samples to the callback. Never blocks and never
    /// lets a panic of the callback reach GStreamer.
    fn deliver(&self, samples: &[f32]) {
        let tap = self
            .inner
            .tap
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(tap) = tap {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tap(samples)));
            if outcome.is_err() {
                warn!("The caption tap panicked and was switched off");
                *self.inner.tap.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.apply_tap();
            }
        }
    }

    /// Claims the one audio chain of this pipeline. Gives `true` the first
    /// time only. An offer with two audio sections would otherwise make two
    /// chains while this control governs just one of them, and the other would
    /// play at full volume whatever Mute says.
    fn claim(&self) -> bool {
        !self.inner.claimed.swap(true, Ordering::AcqRel)
    }

    /// Takes the `volume` element of the audio chain and gives it the stored values.
    fn attach(&self, element: gst::Element) {
        *self.inner.element.lock().unwrap_or_else(|e| e.into_inner()) = Some(element);
        self.apply();
    }

    fn apply(&self) {
        let guard = self.inner.element.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(element) = guard.as_ref() {
            element.set_property("volume", f64::from(self.volume_percent()) / 100.0);
            element.set_property("mute", self.muted());
        }
    }
}

/// Reads little-endian `f32` samples from raw bytes. A trailing partial sample
/// is ignored.
fn samples_from_le_bytes(bytes: &[u8]) -> Vec<f32> {
    let (samples, _partial_tail) = bytes.as_chunks::<4>();
    samples.iter().map(|c| f32::from_le_bytes(*c)).collect()
}

/// Receiver pipeline: WebRTC, decode, then appsink.
///
/// `appsink` gives RGBA output, so video display works on all platforms. The
/// application (egui etc.) gets frames through the handler given to
/// [`Self::with_frame_handler`] and draws them in its own way.
pub struct ReceiverPipeline {
    pipeline: gst::Pipeline,
    webrtcbin: gst::Element,
    counters: Arc<StreamCounters>,
    audio: AudioControl,
}

impl ReceiverPipeline {
    /// Creates a receiver pipeline which decodes and throws away every frame.
    ///
    /// Useful in tests, and to negotiate a session before there is a display.
    /// For real use, take [`Self::with_frame_handler`].
    pub fn new() -> Result<Self> {
        Self::with_frame_handler(Arc::new(|_| {}))
    }

    /// Creates a receiver pipeline which gives each decoded frame to `on_frame`.
    ///
    /// The handler is set on the appsink when the decode chain is built. That is
    /// the only time it can work, because the appsink does not exist till
    /// `webrtcbin` gives a pad. A caller asking for it earlier would get `None`
    /// and nothing would ever get drawn, without any error.
    ///
    /// `on_frame` runs on a GStreamer streaming thread, so it must not block.
    /// The appsink is set to drop and not queue, so a slow handler loses frames
    /// but latency does not increase.
    pub fn with_frame_handler(on_frame: FrameHandler) -> Result<Self> {
        Self::build(Some(on_frame))
    }

    /// Creates a receiver pipeline for a connection that may carry data
    /// channels only ("Quick Send" without a cast). A picture or sound pad
    /// is never linked to a decoder, a sink or a frame handler, so nothing is
    /// shown or played even if the sender's offer has such a section. The
    /// unlinked pad makes the stream fail, which ends the session.
    pub fn data_only() -> Result<Self> {
        Self::build(None)
    }

    fn build(on_frame: Option<FrameHandler>) -> Result<Self> {
        let pipeline = gst::Pipeline::with_name("openplay-receiver");

        let webrtcbin = gst::ElementFactory::make("webrtcbin")
            .name("recv")
            .property_from_str("bundle-policy", "max-bundle")
            .property("latency", RECEIVER_LATENCY_MS)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("webrtcbin: {e}")))?;

        pipeline
            .add(&webrtcbin)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add webrtcbin: {e}")))?;

        // Ask for lost packets again. The answer says so only if the offer did,
        // so an older sender is not affected.
        webrtcbin.connect("on-new-transceiver", false, |values| {
            if let Ok(transceiver) = values[1].get::<gst_webrtc::WebRTCRTPTransceiver>() {
                transceiver.set_property("do-nack", true);
            }
            None
        });

        let counters = Arc::new(StreamCounters::default());
        let pad_counters = Arc::clone(&counters);
        let audio = AudioControl::default();
        let pad_audio = audio.clone();
        let pipeline_weak = pipeline.downgrade();
        webrtcbin.connect_pad_added(move |webrtcbin, pad| {
            let Some(pipeline) = pipeline_weak.upgrade() else {
                return;
            };

            let Some(on_frame) = on_frame.as_ref() else {
                warn!("A media pad on a data-only connection: not linked");
                return;
            };
            allow_quick_feedback(webrtcbin);
            let media = Self::pad_media(pad);

            let linked = match media.as_deref() {
                Some("audio") => Self::link_audio_chain(&pipeline, pad, &pad_counters, &pad_audio),
                Some("video") | None => {
                    give_video_time_to_repair(webrtcbin, pad);
                    let spacing = keyframe_request_spacing(webrtcbin);
                    Self::link_video_chain(&pipeline, pad, on_frame.clone(), &pad_counters, spacing)
                }
                Some(other) => {
                    debug!(media = other, "Ignoring pad");
                    Ok(())
                }
            };
            if let Err(e) = linked {
                error!("Failed to link a decode chain: {e}");
            }
        });

        info!("Receiver pipeline created");

        Ok(Self {
            pipeline,
            webrtcbin,
            counters,
            audio,
        })
    }

    /// Totals of encoded media coming into this pipeline.
    pub fn counters(&self) -> Arc<StreamCounters> {
        Arc::clone(&self.counters)
    }

    /// Volume and mute of this pipeline's sound. It can be used before any
    /// audio pad exists: the values are applied when the pad appears.
    pub fn audio_control(&self) -> AudioControl {
        self.audio.clone()
    }

    /// Which media (`"audio"` or `"video"`) a new `webrtcbin` pad carries, or
    /// `None` if that cannot be told.
    ///
    /// Only `current_caps` can be trusted here. A query on a webrtcbin src pad
    /// gives the generic `application/x-rtp` template, which has no media
    /// field. So a pad without caps is asked of its transceiver, and when even
    /// that does not tell, the caller treats it as video and does not discard
    /// it, else the session connects but the screen stays black forever. Also
    /// match the `media` field, do not search the whole caps string: "video"
    /// can come inside the base64 of sprop-parameter-sets too.
    fn pad_media(pad: &gst::Pad) -> Option<String> {
        match pad
            .current_caps()
            .and_then(|c| c.structure(0).map(|s| s.to_owned()))
        {
            Some(structure) => {
                debug!(caps = %structure, "WebRTC pad added");
                structure.get::<String>("media").ok()
            }
            None => Self::transceiver_media(pad),
        }
    }

    fn transceiver_media(pad: &gst::Pad) -> Option<String> {
        use gstreamer_webrtc::{WebRTCKind, WebRTCRTPTransceiver};
        pad.find_property("transceiver")?;
        let transceiver = pad.property::<Option<WebRTCRTPTransceiver>>("transceiver")?;
        match transceiver.property::<WebRTCKind>("kind") {
            WebRTCKind::Audio => Some("audio".to_string()),
            WebRTCKind::Video => Some("video".to_string()),
            _ => None,
        }
    }

    /// Chain: webrtcbin → rtpopusdepay → opusdec → tee, then two branches.
    ///
    /// Playback: queue → audioconvert → audioresample → volume → default
    /// audio output. Tap: valve (closed) → queue (leaky) → audioconvert →
    /// audioresample → mono 16 kHz F32LE → appsink. The tap is before `volume`
    /// and has its own leaky queue, so a stalled tap cannot stall playback.
    fn link_audio_chain(
        pipeline: &gst::Pipeline,
        src_pad: &gst::Pad,
        counters: &Arc<StreamCounters>,
        audio: &AudioControl,
    ) -> Result<()> {
        if !audio.claim() {
            // Not linked: its data goes nowhere. Nothing of it is logged.
            warn!("Ignoring a second audio stream");
            return Ok(());
        }
        let make = |factory: &str| {
            gst::ElementFactory::make(factory)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("{factory}: {e}")))
        };
        let head = ["queue", "rtpopusdepay", "opusdec", "tee"]
            .map(make)
            .into_iter()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let playback = [
            "queue",
            "audioconvert",
            "audioresample",
            "volume",
            "autoaudiosink",
        ]
        .map(make)
        .into_iter()
        .collect::<std::result::Result<Vec<_>, _>>()?;

        let valve = make("valve")?;
        valve.set_property("drop", true);
        let tap_queue = make("queue")?;
        tap_queue.set_property_from_str("leaky", "downstream");
        tap_queue.set_property("max-size-buffers", 10u32);
        tap_queue.set_property("max-size-bytes", 0u32);
        tap_queue.set_property("max-size-time", 200_000_000u64);
        let tap_convert = make("audioconvert")?;
        let tap_resample = make("audioresample")?;
        let tap_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("audio/x-raw")
                    .field("format", "F32LE")
                    .field("channels", 1i32)
                    .field("rate", CAPTION_SAMPLE_RATE as i32)
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("capsfilter: {e}")))?;
        let tap_sink = gst_app::AppSink::builder()
            .name("caption_sink")
            .max_buffers(4)
            .drop(true)
            .sync(false)
            // With the valve closed this sink never gets a buffer. If it took
            // part in preroll, the pipeline would wait for it forever and
            // playback would stop after the first buffer.
            .async_(false)
            .build();
        let control = audio.clone();
        tap_sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let Some(buffer) = sample.buffer() {
                        if let Ok(map) = buffer.map_readable() {
                            control.deliver(&samples_from_le_bytes(map.as_slice()));
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        let tap_sink_element: gst::Element = tap_sink.upcast();
        let tap_branch = [
            valve.clone(),
            tap_queue,
            tap_convert,
            tap_resample,
            tap_caps,
            tap_sink_element,
        ];

        let all: Vec<&gst::Element> = head
            .iter()
            .chain(playback.iter())
            .chain(tap_branch.iter())
            .collect();
        pipeline
            .add_many(all.iter().copied())
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add audio chain: {e}")))?;
        gst::Element::link_many(&head)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link audio chain: {e}")))?;
        gst::Element::link_many(&playback)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link playback: {e}")))?;
        gst::Element::link_many(&tap_branch)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link caption tap: {e}")))?;
        let tee = &head[3];
        for branch_head in [&playback[0], &valve] {
            let tee_pad = tee
                .request_pad_simple("src_%u")
                .context("No request pad on tee")?;
            let sink = branch_head
                .static_pad("sink")
                .context("No sink pad on audio branch")?;
            tee_pad
                .link(&sink)
                .map_err(|e| PipelineError::Gstreamer(format!("Failed to link tee: {e}")))?;
        }

        audio.attach(playback[3].clone());
        *audio.inner.valve.lock().unwrap_or_else(|e| e.into_inner()) = Some(valve);
        audio.apply_tap();
        counters.watch_audio(
            &head[1]
                .static_pad("src")
                .context("No src pad on rtpopusdepay")?,
        );
        let played = Arc::clone(&audio.inner);
        playback[3]
            .static_pad("sink")
            .context("No sink pad on volume")?
            .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                if let Some(gst::PadProbeData::Buffer(buffer)) = &info.data {
                    played
                        .played_bytes
                        .fetch_add(buffer.size() as u64, Ordering::Relaxed);
                }
                gst::PadProbeReturn::Ok
            });
        for element in all {
            element
                .sync_state_with_parent()
                .map_err(|e| PipelineError::StateChange(format!("Failed to sync state: {e}")))?;
        }

        let sink = head[0].static_pad("sink").context("No sink pad on queue")?;
        src_pad
            .link(&sink)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link audio: {e}")))?;

        info!("Audio decoding chain linked");
        Ok(())
    }

    /// Links the video decode chain when webrtcbin shows a video pad.
    ///
    /// Chain: webrtcbin → rtph264depay → h264parse → decoder → videoconvert
    ///         → capsfilter(RGBA) → appsink
    ///
    /// The appsink gives RGBA frames, which egui draws on any platform.
    fn link_video_chain(
        pipeline: &gst::Pipeline,
        src_pad: &gst::Pad,
        on_frame: FrameHandler,
        counters: &Arc<StreamCounters>,
        keyframe_spacing: std::time::Duration,
    ) -> Result<()> {
        // Do not decode on the RTP receive thread of webrtcbin. A slow decode
        // there stalls RTCP and ICE keepalives also, not only video. This queue
        // must never be leaky: it is before the depayloader, so anything dropped
        // here is a part of a frame.
        let queue = gst::ElementFactory::make("queue")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;

        // When a packet is lost for good, ask the sender for a keyframe at once.
        // Without this the picture is broken or frozen until the next regular
        // one, and that one is many packets long and may be hit as well.
        let depay = gst::ElementFactory::make("rtph264depay")
            .property("request-keyframe", true)
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtph264depay: {e}")))?;
        space_keyframe_requests(&depay, keyframe_spacing)?;

        let parse = gst::ElementFactory::make("h264parse")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264parse: {e}")))?;
        // A decoder given a picture whose reference is lost paints green or
        // smears. The last good picture stays instead, until a whole keyframe.
        pass_whole_pictures_only(&depay, &parse)?;

        let decoder = build_decoder_element()?;

        let convert = gst::ElementFactory::make("videoconvert")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("videoconvert: {e}")))?;

        // Force RGBA, so egui can use it directly as a texture
        let rgba_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("format", "RGBA")
                    .build(),
            )
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rgba capsfilter: {e}")))?;

        // AppSink: frames are read from here and uploaded to an egui texture
        let appsink = gst_app::AppSink::builder()
            .name("video_sink")
            .max_buffers(2)
            .drop(true)
            // egui controls its own redraw timing. Waiting on the pipeline clock
            // in appsink will only add latency to a live cast.
            .sync(false)
            .build();

        let dump = FrameDump::from_env();
        // The size of the picture, said once and again when it changes.
        let size_said = Mutex::new((0u32, 0u32));
        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    match Self::frame_from_sample(&sample) {
                        Some(frame) => {
                            trace!(width = frame.width, height = frame.height, "Decoded frame");
                            let mut said = size_said.lock().unwrap_or_else(|e| e.into_inner());
                            if *said != (frame.width, frame.height) {
                                *said = (frame.width, frame.height);
                                info!(
                                    width = frame.width,
                                    height = frame.height,
                                    "Picture decoded"
                                );
                            }
                            drop(said);
                            if let Some(dump) = &dump {
                                dump.offer(&frame);
                            }
                            on_frame(frame);
                        }
                        None => {
                            // A sample we cannot describe is a bug, not a stream
                            // condition. Still, dropping one frame is much better
                            // than stopping the pipeline in the middle of a cast.
                            warn!("Dropped a frame that could not be read as RGBA");
                        }
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        pipeline
            .add_many([
                &queue,
                &depay,
                &parse,
                &decoder,
                &convert,
                &rgba_caps,
                appsink.upcast_ref(),
            ])
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add decode chain: {e}")))?;

        gst::Element::link_many([
            &queue,
            &depay,
            &parse,
            &decoder,
            &convert,
            &rgba_caps,
            appsink.upcast_ref(),
        ])
        .map_err(|e| PipelineError::Gstreamer(format!("Failed to link decode chain: {e}")))?;

        for elem in [
            &queue,
            &depay,
            &parse,
            &decoder,
            &convert,
            &rgba_caps,
            appsink.upcast_ref(),
        ] {
            elem.sync_state_with_parent()
                .map_err(|e| PipelineError::StateChange(format!("Failed to sync state: {e}")))?;
        }

        counters.watch_video(&parse.static_pad("src").context("No src pad on h264parse")?);

        let queue_sink = queue.static_pad("sink").context("No sink pad on queue")?;
        src_pad.link(&queue_sink).map_err(|e| {
            PipelineError::Gstreamer(format!("Failed to link to decode chain: {e}"))
        })?;

        info!("Video decoding chain linked (RGBA appsink)");
        Ok(())
    }

    /// Converts an appsink sample to a tightly packed RGBA frame.
    ///
    /// Returns `None` if the sample has no caps or no buffer, or the caps are
    /// not raw video. All of these mean the chain is wrongly configured, not that
    /// the stream has ended.
    pub(crate) fn frame_from_sample(sample: &gst::Sample) -> Option<VideoFrame> {
        let caps = sample.caps()?;
        let info = gst_video::VideoInfo::from_caps(caps).ok()?;
        let buffer = sample.buffer()?;
        let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info).ok()?;

        let width = frame.width();
        let height = frame.height();
        let stride = frame.plane_stride()[0] as usize;
        let data = frame.plane_data(0).ok()?;

        let row_bytes = width as usize * 4;
        let mut rgba = Vec::with_capacity(row_bytes * height as usize);

        if stride == row_bytes {
            // Already tightly packed. This is usual for x264/avdec output.
            rgba.extend_from_slice(&data[..row_bytes * height as usize]);
        } else {
            for row in 0..height as usize {
                let start = row * stride;
                rgba.extend_from_slice(data.get(start..start + row_bytes)?);
            }
        }

        Some(VideoFrame {
            width,
            height,
            rgba,
        })
    }

    pub fn pipeline(&self) -> &gst::Pipeline {
        &self.pipeline
    }

    /// The `webrtcbin` element, for the WebRTC session layer (`webrtc.rs`).
    pub fn webrtcbin(&self) -> &gst::Element {
        &self.webrtcbin
    }

    /// Asks `webrtcbin` for its stats and picks out the incoming video stream.
    ///
    /// The request goes out now and the reply comes on a GStreamer thread, so
    /// this returns a future which does not borrow `self`. It gives `None` if
    /// there is no video stream yet, or if no reply comes within a second.
    ///
    /// The fields are those of the `inbound-rtp` entry (`packets-received`,
    /// `packets-lost`, `jitter` in seconds), as GStreamer 1.28 reports them.
    pub fn network_sample(
        &self,
    ) -> impl std::future::Future<Output = Option<NetworkSample>> + Send + 'static {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let promise = gst::Promise::with_change_func(move |reply| {
            let sample = match reply {
                Ok(Some(stats)) => video_inbound_sample(stats),
                _ => None,
            };
            let _ = tx.send(sample);
        });
        self.webrtcbin
            .emit_by_name::<()>("get-stats", &[&None::<gst::Pad>, &promise]);
        async move {
            tokio::time::timeout(std::time::Duration::from_secs(1), rx)
                .await
                .ok()?
                .ok()?
        }
    }

    /// Sets a handler for errors and warnings on the GStreamer bus.
    ///
    /// All sender pipelines had this but the receiver did not. So a decode
    /// failure gave a black window with no explanation anywhere.
    pub fn setup_bus_watch<F>(&self, callback: F) -> Result<()>
    where
        F: Fn(&gst::Bus, &gst::Message) -> gst::BusSyncReply + Send + Sync + 'static,
    {
        let bus = self.pipeline.bus().context("Pipeline has no bus")?;
        bus.set_sync_handler(callback);
        debug!("Receiver bus watch set up");
        Ok(())
    }

    /// Video appsink, for reading RGBA frames.
    pub fn video_appsink(&self) -> Option<gst_app::AppSink> {
        self.pipeline
            .by_name("video_sink")
            .and_then(|e| e.downcast::<gst_app::AppSink>().ok())
    }

    /// Sets the pipeline to Playing.
    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Receiver pipeline started");
        Ok(())
    }

    /// Sets the pipeline to Null, which stops it.
    pub fn stop(&self) -> Result<()> {
        stop_pipeline(&self.pipeline, &self.webrtcbin)
            .map_err(|e| PipelineError::StateChange(format!("Failed to stop pipeline: {e}")))?;
        info!("Receiver pipeline stopped");
        Ok(())
    }
}

/// The `inbound-rtp` entry of kind `video` in a `get-stats` reply.
fn video_inbound_sample(stats: &gst::StructureRef) -> Option<NetworkSample> {
    stats.iter().find_map(|(_, value)| {
        let entry = value.get::<gst::Structure>().ok()?;
        if entry.name().as_str() != "inbound-rtp" || entry.get::<&str>("kind").ok()? != "video" {
            return None;
        }
        Some(NetworkSample {
            packets_received: entry.get::<u64>("packets-received").ok()?,
            packets_lost: entry.get::<i64>("packets-lost").ok()?,
            jitter_ms: entry.get::<f64>("jitter").ok()? * 1000.0,
            bytes_received: entry.get::<u64>("bytes-received").unwrap_or(0),
            at: std::time::Instant::now(),
        })
    })
}

/// Lets the receiver report losses as they happen.
///
/// RTP allows one early report per reporting interval, and that interval comes
/// from the bandwidth of the session. With nothing set, GStreamer assumes
/// 64 kbps and the interval is about a third of a second, so the second loss
/// within it is reported too late to be repaired.
fn allow_quick_feedback(webrtcbin: &gst::Element) {
    let Some(bin) = webrtcbin.downcast_ref::<gst::Bin>() else {
        return;
    };
    for session in bin
        .iterate_all_by_element_factory_name("rtpsession")
        .into_iter()
        .flatten()
    {
        session.set_property("bandwidth", FEEDBACK_BANDWIDTH);
    }
}

/// Least time between two keyframe requests to a sender that repairs losses
/// (it spaces keyframes itself too), and to one that does not. An older
/// sender answers every request with a keyframe, and without NACK every lost
/// packet is a request.
const KEYFRAME_REQUEST_SPACING: std::time::Duration = std::time::Duration::from_millis(300);
const KEYFRAME_REQUEST_SPACING_NO_NACK: std::time::Duration = std::time::Duration::from_secs(1);

/// The spacing for this session, from the answer `webrtcbin` has made.
fn keyframe_request_spacing(webrtcbin: &gst::Element) -> std::time::Duration {
    let nack = webrtcbin
        .property::<Option<gst_webrtc::WebRTCSessionDescription>>("local-description")
        .and_then(|d| d.sdp().as_text().ok())
        .is_some_and(|sdp| crate::sender_pipeline::video_has_nack(&sdp));
    if nack {
        KEYFRAME_REQUEST_SPACING
    } else {
        KEYFRAME_REQUEST_SPACING_NO_NACK
    }
}

/// Spaces keyframe requests from `depay` by at least `spacing`. A request
/// that comes sooner is held, and sent once the spacing has passed; more
/// requests meanwhile are covered by the one held. Dropping it instead would
/// leave a loss just after a keyframe broken until the next regular one.
fn space_keyframe_requests(depay: &gst::Element, spacing: std::time::Duration) -> Result<()> {
    let pad = depay
        .static_pad("sink")
        .context("No sink pad on rtph264depay")?;
    // When the last request went out, and whether one is held.
    let state = Arc::new(Mutex::new((None::<std::time::Instant>, false)));
    pad.add_probe(gst::PadProbeType::EVENT_UPSTREAM, move |pad, info| {
        let Some(gst::PadProbeData::Event(event)) = &info.data else {
            return gst::PadProbeReturn::Ok;
        };
        if !gst_video::ForceKeyUnitEvent::is(event) {
            return gst::PadProbeReturn::Ok;
        }
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let (last, held) = &mut *guard;
        let now = std::time::Instant::now();
        let wait = last.map_or(std::time::Duration::ZERO, |at| {
            spacing.saturating_sub(now.duration_since(at))
        });
        if wait.is_zero() {
            *last = Some(now);
            return gst::PadProbeReturn::Ok;
        }
        if *held {
            return gst::PadProbeReturn::Drop;
        }
        *held = true;
        drop(guard);
        let clock = gst::SystemClock::obtain();
        let due = clock.time().unwrap_or(gst::ClockTime::ZERO)
            + gst::ClockTime::from_nseconds(wait.as_nanos() as u64);
        let (pad, event) = (pad.downgrade(), event.clone());
        let held = Arc::clone(&state);
        let sent = clock.new_single_shot_id(due).wait_async(move |_, _, _| {
            held.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
            // Gone with the pipeline: nothing to repair.
            if let Some(pad) = pad.upgrade() {
                pad.push_event(event);
            }
        });
        if let Err(e) = sent {
            state.lock().unwrap_or_else(|e| e.into_inner()).1 = false;
            warn!("Could not hold a keyframe request: {e:?}");
        }
        gst::PadProbeReturn::Drop
    })
    .context("Could not watch keyframe requests")?;
    Ok(())
}

/// Sets [`VIDEO_LATENCY_MS`] on the jitter buffer of the stream that `pad`
/// carries. The two are matched by SSRC, the only thing their caps share.
fn give_video_time_to_repair(webrtcbin: &gst::Element, pad: &gst::Pad) {
    let ssrc =
        |caps: Option<gst::Caps>| caps.and_then(|caps| caps.structure(0)?.get::<u32>("ssrc").ok());
    let (Some(bin), Some(wanted)) = (
        webrtcbin.downcast_ref::<gst::Bin>(),
        ssrc(pad.current_caps()),
    ) else {
        debug!("No SSRC on the video pad; the jitter buffer keeps its latency");
        return;
    };
    for buffer in bin
        .iterate_all_by_element_factory_name("rtpjitterbuffer")
        .into_iter()
        .flatten()
    {
        let theirs = ssrc(buffer.static_pad("sink").and_then(|p| p.current_caps()));
        if theirs == Some(wanted) {
            buffer.set_property("latency", VIDEO_LATENCY_MS);
        }
    }
}

impl Drop for ReceiverPipeline {
    fn drop(&mut self) {
        if let Err(e) = stop_pipeline(&self.pipeline, &self.webrtcbin) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn samples_are_read_little_endian_and_a_partial_tail_is_ignored() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0.5f32.to_le_bytes());
        bytes.extend_from_slice(&(-1.0f32).to_le_bytes());
        bytes.extend_from_slice(&[1, 2, 3]);
        assert_eq!(super::samples_from_le_bytes(&bytes), vec![0.5, -1.0]);
        assert!(super::samples_from_le_bytes(&[]).is_empty());
    }

    #[test]
    fn tap_panic_is_contained_and_clears_the_tap() {
        let control = super::AudioControl::default();
        control.set_caption_tap(Some(Box::new(|_| panic!("boom"))));
        control.deliver(&[0.0; 4]);
        assert!(control.inner.tap.lock().unwrap().is_none());
        // And a tap which works gets the samples.
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let s = std::sync::Arc::clone(&seen);
        control.set_caption_tap(Some(Box::new(move |p| {
            s.fetch_add(p.len(), std::sync::atomic::Ordering::Relaxed);
        })));
        control.deliver(&[0.0; 4]);
        assert_eq!(seen.load(std::sync::atomic::Ordering::Relaxed), 4);
    }

    use super::*;

    /// Two losses 200 ms apart, the second soon after the keyframe asked for
    /// the first: both requests must reach the sender, the second once the
    /// spacing has passed. A third meanwhile rides with the second.
    #[test]
    fn a_keyframe_request_too_soon_is_held_not_dropped() {
        gst::init().unwrap();
        let depay = gst::ElementFactory::make("rtph264depay").build().unwrap();
        let spacing = std::time::Duration::from_millis(300);
        space_keyframe_requests(&depay, spacing).unwrap();
        // Stands in for the jitter buffer: records the requests it gets.
        let arrived = Arc::new(Mutex::new(Vec::<std::time::Instant>::new()));
        let upstream = {
            let arrived = Arc::clone(&arrived);
            gst::Pad::builder(gst::PadDirection::Src)
                .event_function(move |_, _, event| {
                    if gst_video::ForceKeyUnitEvent::is(&event) {
                        arrived.lock().unwrap().push(std::time::Instant::now());
                    }
                    true
                })
                .build()
        };
        upstream.set_active(true).unwrap();
        let sink = depay.static_pad("sink").unwrap();
        upstream.link(&sink).unwrap();
        depay.set_state(gst::State::Paused).unwrap();
        let request = || {
            sink.push_event(
                gst_video::UpstreamForceKeyUnitEvent::builder()
                    .all_headers(true)
                    .build(),
            );
        };

        let start = std::time::Instant::now();
        request();
        std::thread::sleep(std::time::Duration::from_millis(200));
        request();
        std::thread::sleep(std::time::Duration::from_millis(50));
        request();
        std::thread::sleep(std::time::Duration::from_millis(700));
        depay.set_state(gst::State::Null).unwrap();

        let arrived = arrived.lock().unwrap();
        let after: Vec<u128> = arrived
            .iter()
            .map(|at| at.duration_since(start).as_millis())
            .collect();
        assert_eq!(after.len(), 2, "requests arrived after {after:?} ms");
        assert!(after[0] < 50, "{after:?}");
        let gap = arrived[1].duration_since(arrived[0]);
        assert!(
            gap >= spacing && gap < spacing + std::time::Duration::from_millis(150),
            "second request {} ms after the first",
            gap.as_millis()
        );
    }

    /// A src pad that has been given `caps`, like a webrtcbin pad once negotiated.
    fn pad_with_caps(caps: Option<gst::Caps>) -> gst::Pad {
        let pad = gst::Pad::builder(gst::PadDirection::Src)
            .name("src_0")
            .build();
        pad.set_active(true).unwrap();
        if let Some(caps) = caps {
            // Sticky events are stored on the pad even with nothing linked.
            pad.push_event(gst::event::StreamStart::new("test"));
            pad.push_event(gst::event::Caps::new(&caps));
        }
        pad
    }

    fn rtp_caps(media: &str, encoding: &str, pt: i32, rate: i32) -> gst::Caps {
        gst::Caps::builder("application/x-rtp")
            .field("media", media)
            .field("encoding-name", encoding)
            .field("payload", pt)
            .field("clock-rate", rate)
            .build()
    }

    #[test]
    fn an_audio_pad_is_not_mistaken_for_video() {
        gst::init().unwrap();
        let pad = pad_with_caps(Some(rtp_caps("audio", "OPUS", 97, 48000)));
        assert_eq!(
            ReceiverPipeline::pad_media(&pad).as_deref(),
            Some("audio"),
            "an Opus pad must go to the audio chain, not the decoder chain"
        );
        let pad = pad_with_caps(Some(rtp_caps("video", "H264", 96, 90000)));
        assert_eq!(ReceiverPipeline::pad_media(&pad).as_deref(), Some("video"));
    }

    #[test]
    fn a_pad_with_no_caps_and_no_transceiver_stays_unknown_and_so_video() {
        // Documents the fallback: `None` goes to the video chain (see
        // `with_frame_handler`). Audio must therefore never reach this branch,
        // which the audio-only loopback test checks end to end.
        gst::init().unwrap();
        let pad = pad_with_caps(None);
        assert_eq!(ReceiverPipeline::pad_media(&pad), None);
    }

    #[test]
    fn a_second_audio_pad_gets_no_chain_so_mute_cannot_be_bypassed() {
        gst::init().unwrap();
        let pipeline = gst::Pipeline::new();
        let counters = Arc::new(StreamCounters::default());
        let audio = AudioControl::default();
        let caps = || Some(rtp_caps("audio", "OPUS", 97, 48000));
        for _ in 0..2 {
            let pad = pad_with_caps(caps());
            ReceiverPipeline::link_audio_chain(&pipeline, &pad, &counters, &audio).unwrap();
        }
        let volumes = pipeline
            .iterate_elements()
            .into_iter()
            .flatten()
            .filter(|e| e.factory().is_some_and(|f| f.name() == "volume"))
            .count();
        assert_eq!(volumes, 1, "only one audio chain may exist");
        audio.set_muted(true);
        let only = pipeline.by_name(&pipeline_volume_name(&pipeline)).unwrap();
        assert!(only.property::<bool>("mute"), "the control must govern it");
    }

    fn pipeline_volume_name(pipeline: &gst::Pipeline) -> String {
        pipeline
            .iterate_elements()
            .into_iter()
            .flatten()
            .find(|e| e.factory().is_some_and(|f| f.name() == "volume"))
            .unwrap()
            .name()
            .to_string()
    }

    #[test]
    fn volume_is_clamped_and_mute_keeps_the_level() {
        gst::init().unwrap();
        let control = AudioControl::default();
        assert_eq!((control.volume_percent(), control.muted()), (100, false));

        // Set before the element exists: kept, then applied on attach.
        control.set_volume_percent(40);
        control.set_muted(true);
        let element = gst::ElementFactory::make("volume").build().unwrap();
        control.attach(element.clone());
        assert!(
            (element.property::<f64>("volume") - 0.4).abs() < 1e-6,
            "volume is {}",
            element.property::<f64>("volume")
        );
        assert!(element.property::<bool>("mute"));

        // Unmuting gives back the same level.
        control.set_muted(false);
        assert!(!element.property::<bool>("mute"));
        assert_eq!(control.volume_percent(), 40);
        assert!((element.property::<f64>("volume") - 0.4).abs() < 1e-6);

        control.set_volume_percent(500);
        assert_eq!(control.volume_percent(), 100);
        assert!((element.property::<f64>("volume") - 1.0).abs() < 1e-6);

        // A clone is the same control.
        control.clone().set_volume_percent(0);
        assert_eq!(control.volume_percent(), 0);
    }
}
