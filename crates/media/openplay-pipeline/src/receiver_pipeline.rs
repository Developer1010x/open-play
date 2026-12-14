use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gstreamer_video::prelude::VideoFrameExt;
use tracing::{debug, error, info, trace, warn};

use crate::bitrate::NetworkSample;
use crate::encoder::build_decoder_element;
use crate::stats::StreamCounters;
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
}

impl Default for AudioControlInner {
    fn default() -> Self {
        Self {
            volume_percent: AtomicU32::new(100),
            muted: AtomicBool::new(false),
            claimed: AtomicBool::new(false),
            element: Mutex::new(None),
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

        let counters = Arc::new(StreamCounters::default());
        let pad_counters = Arc::clone(&counters);
        let audio = AudioControl::default();
        let pad_audio = audio.clone();
        let pipeline_weak = pipeline.downgrade();
        webrtcbin.connect_pad_added(move |_webrtcbin, pad| {
            let Some(pipeline) = pipeline_weak.upgrade() else {
                return;
            };

            let media = Self::pad_media(pad);

            let linked = match media.as_deref() {
                Some("audio") => Self::link_audio_chain(&pipeline, pad, &pad_counters, &pad_audio),
                Some("video") | None => {
                    Self::link_video_chain(&pipeline, pad, on_frame.clone(), &pad_counters)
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

    /// Chain: webrtcbin → rtpopusdepay → opusdec → audioconvert →
    /// audioresample → volume → default audio output.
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
        let chain = [
            "queue",
            "rtpopusdepay",
            "opusdec",
            "audioconvert",
            "audioresample",
            "volume",
            "autoaudiosink",
        ]
        .map(|factory| {
            gst::ElementFactory::make(factory)
                .build()
                .map_err(|e| PipelineError::MissingElement(format!("{factory}: {e}")))
        })
        .into_iter()
        .collect::<std::result::Result<Vec<_>, _>>()?;

        pipeline
            .add_many(&chain)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to add audio chain: {e}")))?;
        gst::Element::link_many(&chain)
            .map_err(|e| PipelineError::Gstreamer(format!("Failed to link audio chain: {e}")))?;
        audio.attach(chain[5].clone());
        counters.watch_audio(
            &chain[1]
                .static_pad("src")
                .context("No src pad on rtpopusdepay")?,
        );
        for element in &chain {
            element
                .sync_state_with_parent()
                .map_err(|e| PipelineError::StateChange(format!("Failed to sync state: {e}")))?;
        }

        let sink = chain[0]
            .static_pad("sink")
            .context("No sink pad on queue")?;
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
    ) -> Result<()> {
        // Do not decode on the RTP receive thread of webrtcbin. A slow decode
        // there stalls RTCP and ICE keepalives also, not only video. This queue
        // must never be leaky: it is before the depayloader, so anything dropped
        // here is a part of a frame.
        let queue = gst::ElementFactory::make("queue")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("queue: {e}")))?;

        let depay = gst::ElementFactory::make("rtph264depay")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("rtph264depay: {e}")))?;

        let parse = gst::ElementFactory::make("h264parse")
            .build()
            .map_err(|e| PipelineError::MissingElement(format!("h264parse: {e}")))?;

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

        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    match Self::frame_from_sample(&sample) {
                        Some(frame) => {
                            trace!(width = frame.width, height = frame.height, "Decoded frame");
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
    fn frame_from_sample(sample: &gst::Sample) -> Option<VideoFrame> {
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

    pub fn start(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| PipelineError::StateChange(format!("Failed to start pipeline: {e}")))?;
        info!("Receiver pipeline started");
        Ok(())
    }

    pub fn stop(&self) -> Result<()> {
        self.pipeline
            .set_state(gst::State::Null)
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
        })
    })
}

impl Drop for ReceiverPipeline {
    fn drop(&mut self) {
        if let Err(e) = self.pipeline.set_state(gst::State::Null) {
            error!("Failed to stop pipeline on drop: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
